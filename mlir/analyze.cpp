//===- analyze.cpp - What the values and globals of a story can be --------===//
//
// The analysis of docs/pcode.md. One run of one DataFlowSolver has
//
//   * the edges of the control flow, which DeadCodeAnalysis finds,
//   * for each value, what it can be,
//   * for each block, what each global can be where it starts, through calls
//     and returns,
//   * for each number of a property, what is written to it anywhere.
//
// All of them only grow. A value grows without an end only where arithmetic is
// in a cycle of the flow of values, so that is where bounds are widened.
//
//===----------------------------------------------------------------------===//

#include "any.h"
#include "basis.h"
#include "mlir/Analysis/DataFlow/ConstantPropagationAnalysis.h"
#include "mlir/Analysis/DataFlow/DeadCodeAnalysis.h"
#include "mlir/Dialect/Arith/IR/Arith.h"
#include "mlir/Dialect/ControlFlow/IR/ControlFlowOps.h"
#include "mlir/IR/Dominance.h"
#include "mlir/IR/Matchers.h"
#include "mlir/IR/Threading.h"
#include "mlir/Pass/Pass.h"
#include "objects.h"
#include "z.h"
#include "llvm/ADT/BitVector.h"
#include "llvm/ADT/PostOrderIterator.h"
#include "llvm/ADT/SCCIterator.h"
#include "llvm/ADT/StringSet.h"
#include "llvm/ADT/TypeSwitch.h"
#include <array>
#include <deque>
#include <map>
#include <numeric>
#include <set>

using namespace mlir;
using z::Any;

namespace {

/// Variables have numbers from 16 if they are global. The others are the top of
/// the stack and the locals of a routine that keeps them (S 4.2.2).
constexpr unsigned FirstGlobal = 16, VariableCount = 256, MostArguments = 7;
constexpr int PropertyCount = 64;
constexpr int GlobalBytes = 2 * (VariableCount - FirstGlobal);
constexpr int HeaderBytes = 64, ExtensionBytes = 14, MemoryBytes = 1 << 16;

//===----------------------------------------------------------------------===//
// Assumptions
//===----------------------------------------------------------------------===//

constexpr StringLiteral Legal = "LEGAL", Tables = "TABLES", Bounds = "BOUNDS",
                        Named = "NAMED", Referred = "REFERRED", Found = "FOUND",
                        Interrupt = "INTERRUPT";

//===----------------------------------------------------------------------===//
// Lattices
//===----------------------------------------------------------------------===//

/// What a variable can be at a point of a routine.
struct Cell {
  Any value = nullptr;
  /// What it can be if the routine has written it.
  Any written = nullptr;
  /// A value of the routine that it is equal to, and whether it can be as it
  /// was when the routine was called.
  llvm::PointerIntPair<Value, 1, bool> copy;

  bool operator==(const Cell &other) const {
    return value == other.value && written == other.written &&
           copy == other.copy;
  }
};

/// All variables at a point, and the values that go along with a call or a
/// return there.
struct Flow {
  bool live = false;
  std::array<Cell, VariableCount> variables;
  /// The arguments of a call, or the value of a return.
  std::array<Any, MostArguments> passed = {};
  /// The fewest arguments of a call.
  unsigned fewest = MostArguments;

  bool join(const Flow &other, z::Sets &sets) {
    Flow before = *this;
    if (!live) {
      *this = other;
      return other.live;
    }
    for (auto [mine, theirs] : llvm::zip_equal(variables, other.variables)) {
      if (mine == theirs)
        continue;
      mine.value = sets.join(mine.value, theirs.value);
      mine.written = sets.join(mine.written, theirs.written);
      bool kept = mine.copy.getInt() || theirs.copy.getInt();
      if (mine.copy.getPointer() != theirs.copy.getPointer())
        mine.copy.setPointer(Value());
      mine.copy.setInt(kept);
    }
    for (auto [mine, theirs] : llvm::zip_equal(passed, other.passed))
      mine = sets.join(mine, theirs);
    fewest = std::min(fewest, other.fewest);
    return variables != before.variables || passed != before.passed ||
           fewest != before.fewest;
  }

  void write(unsigned variable, Any value, Value copy = {}) {
    Cell &cell = variables[variable];
    cell.value = cell.written = value;
    cell.copy = {copy, false};
  }

  void mayWrite(unsigned variable, Any value, z::Sets &sets) {
    Cell &cell = variables[variable];
    cell.value = sets.join(cell.value, value);
    cell.written = sets.join(cell.written, value);
    cell.copy.setPointer(Value());
  }
};

class Analyzer;

/// A state that visits each reader once however often it changes before that.
class Tracked : public AnalysisState {
public:
  using AnalysisState::AnalysisState;
  void onUpdate(DataFlowSolver *solver) const override;
  llvm::SmallSetVector<ProgramPoint *, 2> readers;
  Analyzer *analyzer = nullptr;
};

class Known : public Tracked {
public:
  using Tracked::Tracked;
  void print(raw_ostream &os) const override { os << "known"; }
  Any any = nullptr;
};

class State : public Tracked {
public:
  using Tracked::Tracked;
  void print(raw_ostream &os) const override { os << "state"; }
  Flow flow;
};

/// All that is written to the properties with a number.
class Property : public GenericLatticeAnchorBase<Property, int> {
public:
  using Base::Base;
  void print(raw_ostream &os) const override {
    os << "property " << getValue();
  }
  Location getLoc() const override { llvm_unreachable("it has no place"); }
};

/// Addresses that an access goes to. `step` is the distance between them, and
/// each has `width` bytes.
struct Span {
  int low, high, step, width;
  int last() const { return high + width - 1; }
  using Key = std::tuple<int, int, int, int>;
  Key key() const { return {low, high, step, width}; }
};

/// All that is written to the cells of a span, as the width of the cells has
/// it.
class Table : public GenericLatticeAnchorBase<Table, Span::Key> {
public:
  using Base::Base;
  void print(raw_ostream &os) const override {
    os << "table " << std::get<0>(getValue());
  }
  Location getLoc() const override { llvm_unreachable("it has no place"); }
};

/// The cells of dynamic memory that reached code reads.
class Cells : public Tracked {
public:
  using Tracked::Tracked;
  void print(raw_ostream &os) const override { os << "cells"; }
  /// The addresses that the cells of a span are read through.
  llvm::MapVector<Span::Key, Any> spans;
  /// The bytes of all.
  llvm::BitVector bytes{MemoryBytes};
};

/// What holds of the whole program.
class Program : public Tracked {
public:
  using Tracked::Tracked;
  void print(raw_ostream &os) const override { os << "program"; }
  /// The routines whose address is in the file or in reached code.
  llvm::BitVector named;
  /// The globals that reached code reads by their numbers. The words of the
  /// others are memory like any other.
  llvm::BitVector variables{VariableCount};
  /// The properties that reached code reads by their numbers.
  llvm::BitVector properties{PropertyCount};
  /// Whether a fact rests on the layout of the object tables.
  bool shaped = false;
  /// Whether something can write to the layout of the object tables. Then
  /// nothing is known of properties.
  bool shapeless = false;
  /// Whether something can write to any table. Then nothing is known of what is
  /// in dynamic memory by its address.
  bool tableless = false;
  /// Whether what is printed can go to memory.
  bool printsToMemory = false;
  /// Whether code can run that the text does not have. Then nothing is known.
  bool lost = false;
};

//===----------------------------------------------------------------------===//
// Cycles of the flow of values
//===----------------------------------------------------------------------===//

/// The bounds that tests and operations set.
struct Limits {
  SmallVector<int, 0> numbers;
  SmallVector<Value, 0> values;
  bool empty() const { return numbers.empty() && values.empty(); }
};

/// Where a value goes to. The first `copies` get it as it is, and the others
/// are computed from it.
struct Node {
  SmallVector<Node *, 2> next;
  unsigned copies = 0;
  /// Where it goes by a call, a return or the number of a variable.
  SmallVector<Node *, 2> far;
  /// What tests compare the value with.
  Limits limits;
  /// The cycle that it is in, and the tests of that.
  Limits *cycle = nullptr;
};

} // namespace

template <> struct llvm::GraphTraits<Node *> {
  using NodeRef = Node *;
  using ChildIteratorType = SmallVectorImpl<Node *>::iterator;
  static NodeRef getEntryNode(Node *node) { return node; }
  static ChildIteratorType child_begin(Node *n) { return n->next.begin(); }
  static ChildIteratorType child_end(Node *n) { return n->next.end(); }
};

namespace {

/// The flow of values without regard to order, whose cycles have all values
/// that can grow without an end.
class Cycles {
public:
  Cycles(ModuleOp module,
         function_ref<std::optional<unsigned>(Operation *)> globalOf,
         function_ref<Any(Operation *)> resultOf);

  /// The tests of the cycle with the value, or null if it is in none.
  const Limits *limits(Value value) const {
    auto found = nodes.find(value.getAsOpaquePointer());
    return found == nodes.end() ? nullptr : found->second->cycle;
  }

private:
  Node *node(const void *key) {
    std::unique_ptr<Node> &made = nodes[key];
    if (!made)
      made = std::make_unique<Node>();
    return made.get();
  }
  Node *node(Value value) { return node(value.getAsOpaquePointer()); }
  void copy(Node *from, Node *to) {
    from->next.insert(from->next.begin() + from->copies++, to);
  }
  void find(Node *start, function_ref<bool(Node *)> isIn);

  llvm::DenseMap<const void *, std::unique_ptr<Node>> nodes;
  std::vector<std::unique_ptr<Limits>> made;
};

Cycles::Cycles(ModuleOp module,
               function_ref<std::optional<unsigned>(Operation *)> globalOf,
               function_ref<Any(Operation *)> resultOf) {
  std::array<char, VariableCount> variables;
  std::array<char, MostArguments> passed;
  std::array<char, PropertyCount> properties;
  char result, thrown, root, stored, read;
  // What is in the table at a constant address.
  std::map<uint64_t, char> tables;
  // What a routine returns.
  auto of = [&](func::FuncOp function) {
    return node(function.getAsOpaquePointer());
  };
  auto isNumber = [](Value value) { return value.getType().isInteger(16); };
  // The variables that a value can name.
  auto named = [&](Operation *op, Value number,
                   function_ref<void(Node *, bool)> act) {
    APInt constant;
    bool known = matchPattern(number, m_ConstantInt(&constant));
    unsigned only = known ? constant.getZExtValue() % VariableCount : 0;
    // Each routine has its own locals.
    auto *own = reinterpret_cast<char *>(
        op->getParentOfType<func::FuncOp>().getOperation());
    for (unsigned n = 0; n < VariableCount; ++n)
      if (!known || n == only)
        act(node(n < FirstGlobal ? own + n : &variables[n]), known);
  };
  // The properties that a value can name.
  auto property = [&](Value number, function_ref<void(Node *)> act) {
    APInt constant;
    if (matchPattern(number, m_ConstantInt(&constant)))
      return act(node(&properties[constant.getZExtValue() % PropertyCount]));
    for (char &place : properties)
      act(node(&place));
  };
  for (auto function : module.getOps<func::FuncOp>()) {
    if (function->hasAttr("z.address")) {
      for (auto [from, to] : llvm::zip(passed, function.getArguments()))
        node(&from)->far.push_back(node(to));
      of(function)->far.push_back(node(&result));
    }
    bool catches = false;
    function.walk([&](Operation *op) {
      catches |= isa<z::Catch>(op);
      APInt base;
      for (Value value : op->getResults())
        node(&root)->next.push_back(node(value));
      if (auto call = dyn_cast<func::CallOp>(op)) {
        auto callee = module.lookupSymbol<func::FuncOp>(call.getCallee());
        for (auto [from, to] :
             llvm::zip(call.getOperands(), callee.getArguments()))
          node(from)->far.push_back(node(to));
        of(callee)->far.push_back(node(call.getResult(0)));
      } else if (auto dispatch = dyn_cast<z::Dispatch>(op)) {
        for (auto [from, to] : llvm::zip(dispatch.getArguments(), passed))
          node(from)->far.push_back(node(&to));
        node(&result)->far.push_back(node(dispatch.getValue()));
      } else if (isa<func::ReturnOp>(op)) {
        copy(node(op->getOperand(0)), of(function));
      } else if (auto end = dyn_cast<z::Throw>(op)) {
        node(end.getValue())->far.push_back(node(&thrown));
      } else if (auto branch = dyn_cast<BranchOpInterface>(op)) {
        for (unsigned n = 0; n < op->getNumSuccessors(); ++n)
          for (auto [from, to] :
               llvm::zip(branch.getSuccessorOperands(n).getForwardedOperands(),
                         op->getSuccessor(n)->getArguments()))
            copy(node(from), node(to));
      } else if (auto get = dyn_cast<z::Getvar>(op)) {
        named(op, get.getVariable(), [&](Node *place, bool known) {
          known ? copy(place, node(get.getValue()))
                : place->far.push_back(node(get.getValue()));
        });
      } else if (auto set = dyn_cast<z::Setvar>(op)) {
        named(op, set.getVariable(), [&](Node *place, bool known) {
          known ? copy(node(set.getValue()), place)
                : node(set.getValue())->far.push_back(place);
        });
      } else if (auto global = globalOf(op)) {
        Node *place = node(&variables[*global]);
        if (op->getNumResults())
          copy(place, node(op->getResult(0)));
        else
          copy(node(isa<z::Set>(op) ? op->getOperand(0)
                                    : cast<z::Storew>(op).getValue()),
               place);
      } else if (auto get = dyn_cast<z::Prop>(op)) {
        property(get.getProperty(), [&](Node *place) {
          place->far.push_back(node(get.getValue()));
        });
      } else if (auto set = dyn_cast<z::Setprop>(op)) {
        property(set.getProperty(), [&](Node *place) {
          node(set.getValue())->far.push_back(place);
        });
      } else if (isa<z::Storeb, z::Storew>(op)) {
        node(op->getOperand(0))->far.push_back(node(&stored));
        if (matchPattern(op->getOperand(1), m_ConstantInt(&base)))
          copy(node(op->getOperand(0)), node(&tables[base.getZExtValue()]));
      } else if (isa<z::Loadb, z::Loadw>(op)) {
        node(&read)->far.push_back(node(op->getResult(0)));
        if (matchPattern(op->getOperand(0), m_ConstantInt(&base)))
          copy(node(&tables[base.getZExtValue()]), node(op->getResult(0)));
      } else if (auto test = dyn_cast<arith::CmpIOp>(op)) {
        for (int n : {0, 1}) {
          Limits &limits = node(op->getOperand(n))->limits;
          APInt bound;
          if (matchPattern(op->getOperand(1 - n), m_ConstantInt(&bound)))
            limits.numbers.push_back(bound.getSExtValue());
          else
            limits.values.push_back(op->getOperand(1 - n));
        }
      } else if (op->getNumOperands() && op->getNumResults() == 1 &&
                 isNumber(op->getResult(0)) &&
                 (isPure(op) || isa<z::RandomOp>(op))) {
        auto bound = [&](Operation *by) {
          if (Any any = resultOf(by);
              any->low > z::Least || any->high < z::Most)
            node(op->getResult(0))
                ->limits.numbers.append({any->low, any->high});
        };
        bound(op);
        for (Value from : op->getOperands()) {
          node(from)->next.push_back(node(op->getResult(0)));
          // An operand has the bounds of the operation that it is from.
          if (Operation *by = from.getDefiningOp();
              by && by->getNumResults() == 1 && isa<InferIntRangeInterface>(by))
            bound(by);
        }
      }
    });
    // A value that is thrown can be the result of any routine that catches.
    if (catches)
      node(&thrown)->far.push_back(of(function));
  }

  // An address that is no constant can be that of any global.
  for (char &variable : variables) {
    node(&stored)->far.push_back(node(&variable));
    node(&variable)->far.push_back(node(&read));
  }
  for (char &place : properties) {
    node(&stored)->far.push_back(node(&place));
    node(&place)->far.push_back(node(&read));
  }

  // Most values are in one cycle through the arguments of common routines and
  // through memory, with tests that say nothing of a counter. So the cycles
  // within routines and globals come first. Of the others only the tests count
  // that a value goes to as it is, without what brings all values together.
  find(node(&root), nullptr);
  for (auto &[key, node] : nodes)
    for (Node *to : node->far)
      node->next.insert(node->next.begin() + node->copies++, to);
  Node others;
  llvm::DenseSet<Node *> members;
  for (auto part = llvm::scc_begin(node(&root)); !part.isAtEnd(); ++part)
    for (Node *member : *part)
      if (part.hasCycle() && !member->cycle && members.insert(member).second)
        others.next.push_back(member);
  llvm::DenseMap<Node *, SmallVector<Node *, 2>> whole;
  for (auto &[key, node] : nodes)
    whole[node.get()] = node->next;
  llvm::DenseSet<const void *> hubs = {&result, &thrown, &stored, &read};
  for (char &argument : passed)
    hubs.insert(&argument);
  for (auto &[key, node] : nodes)
    node->next.truncate(hubs.contains(key) ? 0 : node->copies);
  find(&others, [&](Node *member) { return members.contains(member); });
  for (auto &[node, next] : whole)
    node->next = std::move(next);

  // A value that depends on the cycle grows with it, and is no bound of it.
  llvm::DenseMap<Limits *, SmallVector<Node *, 0>> together;
  for (auto &[key, node] : nodes)
    if (node->cycle && !node->cycle->values.empty())
      together[node->cycle].push_back(node.get());
  for (auto &[limits, work] : together) {
    llvm::DenseSet<Node *> reached(work.begin(), work.end());
    while (!work.empty())
      for (Node *to : work.pop_back_val()->next)
        if (reached.insert(to).second)
          work.push_back(to);
    llvm::erase_if(limits->values,
                   [&](Value value) { return reached.contains(node(value)); });
  }
}

/// Find the tests of the values that can be reached. They are for those that
/// are in a cycle, which `isIn` tells if the edges do not.
void Cycles::find(Node *start, function_ref<bool(Node *)> isIn) {
  llvm::DenseMap<Node *, Limits *> found;
  // The parts come after those that they lead to.
  for (auto part = llvm::scc_begin(start); !part.isAtEnd(); ++part) {
    llvm::SmallSetVector<const Limits *, 4> parts;
    for (Node *member : *part) {
      if (!member->limits.empty())
        parts.insert(&member->limits);
      size_t copies = std::min<size_t>(member->copies, member->next.size());
      for (Node *to : ArrayRef(member->next).take_front(copies))
        if (Limits *limits = found.lookup(to); limits && !limits->empty())
          parts.insert(limits);
    }
    Limits *all = made.emplace_back(std::make_unique<Limits>()).get();
    llvm::SmallSetVector<Value, 4> values;
    for (const Limits *limits : parts) {
      all->numbers.append(limits->numbers.begin(), limits->numbers.end());
      values.insert(limits->values.begin(), limits->values.end());
    }
    llvm::sort(all->numbers);
    all->numbers.erase(llvm::unique(all->numbers), all->numbers.end());
    all->values.append(values.begin(), values.end());
    for (Node *member : *part) {
      found[member] = all;
      if (isIn ? isIn(member) : part.hasCycle())
        member->cycle = all;
    }
  }
}

//===----------------------------------------------------------------------===//
// The analysis
//===----------------------------------------------------------------------===//

struct Options {
  llvm::StringSet<> assumed;
  llvm::DenseSet<unsigned> open;
  bool globals = false;
};

/// A test that is behind a block, and whether it holds.
using Test = std::pair<Value, bool>;

class Analyzer : public DataFlowAnalysis {
public:
  Analyzer(DataFlowSolver &solver, ModuleOp module, const Options &options);

  LogicalResult initialize(Operation *top) override;
  LogicalResult visit(ProgramPoint *point) override;

  void again(ProgramPoint *point, DataFlowSolver *solver) {
    if (waiting.insert({order.lookup(point), point}).second)
      solver->enqueue({programPoint, this});
  }

  /// Write what was found to the operations.
  void annotate();

private:
  // States and those who read them.
  template <typename StateT, typename AnchorT> StateT *get(AnchorT anchor) {
    StateT *state = getOrCreate<StateT>(anchor);
    state->analyzer = this;
    return state;
  }
  template <typename StateT, typename AnchorT>
  const StateT *read(AnchorT anchor) {
    StateT *state = get<StateT>(anchor);
    if (!writing)
      state->readers.insert(here);
    return state;
  }
  template <typename AnchorT> void join(AnchorT anchor, const Flow &flow) {
    State *state = get<State>(anchor);
    change(state, state->flow.join(flow, sets));
  }
  void change(AnalysisState *state, bool changed) {
    if (!writing)
      propagateIfChanged(state, changed ? ChangeResult::Change
                                        : ChangeResult::NoChange);
  }
  template <typename AnchorT> void give(AnchorT anchor, Any any) {
    Known *known = get<Known>(anchor);
    Any both = sets.join(known->any, any);
    bool changed = both != known->any;
    known->any = both;
    change(known, changed);
  }
  Program *program() { return get<Program>(programPoint); }
  ProgramPoint *exitOf(func::FuncOp function) {
    return getProgramPointAfter(&function.getBody().back());
  }

  // Values.
  Any anyOf(Type type) { return type.isInteger(1) ? sets.truth : sets.all; }
  Any at(Value value);
  Any limit(Any any, Value value, Value test, bool holds);
  Any compared(Any any, arith::CmpIPredicate how, Any other);
  ArrayRef<Test> testsOf(Block *block, Value value);
  Any compute(Operation *op, ArrayRef<Any> operands);
  Any numbersOf(Operation *op, ArrayRef<Any> operands);
  void widen(Operation *op, MutableArrayRef<Any> in);
  Any computeRange(Operation *op, ArrayRef<Any> operands);

  // Operations. They return whether the run goes on after them.
  bool step(Operation *op, Flow &now);
  /// Where dispatches enter that can go to the same routines, and where they
  /// return to.
  struct Gate {
    ProgramPoint *entry, *exit;
    /// The routines, or all that are referred to if it is open.
    llvm::BitVector targets;
    bool open = false;
  };
  Gate *gateTo(ArrayRef<unsigned> targets);
  Gate *makeGate(ProgramPoint *entry, ProgramPoint *exit);
  bool call(Operation *op, std::optional<unsigned> target, Gate *gate,
            ArrayRef<Value> arguments, unsigned given, bool nothing, Flow &now);
  void enter(unsigned function, const Flow &now, ArrayRef<Any> arguments);
  bool dispatch(Operation *op, Value address, ValueRange arguments, Flow &now);
  void branch(BranchOpInterface op, Flow &now);
  void system(z::Sys op, Flow &now);
  Any load(Operation *op, unsigned which, Any base, Any index, int width,
           const Flow &now);
  void store(Operation *op, unsigned which, Any base, Any index, int width,
             Any value, Flow &now);
  bool staysApart(Operation *op, Any base);
  bool isGlobal(int address);
  bool isWatched(int low, int high);
  void name(llvm::BitVector Program::*all, ArrayRef<int> numbers);
  void touch(const Span &span, Any value);
  // Tables.
  /// What a span of dynamic memory has in the file, and the properties that are
  /// in it. None if something writes there that no store tells.
  struct Content {
    Any file = nullptr;
    llvm::SmallSetVector<int, 1> properties;
    /// Whether there is more than properties.
    bool more = false;
  };
  const std::optional<Content> &contentOf(const Span &span);
  Any table(Operation *op, const Span &span, Any from);
  void write(const Span &span, Any value);
  void writeFrom(Operation *op, Any from);
  /// Whether to leave a write for later. An index that grows without an end is
  /// a range before that, a base can be near a watched place on its way, and
  /// what is written stays. So such writes wait until nothing else is left to
  /// visit.
  bool defer() {
    if (settled || writing)
      return false;
    late.insert(here);
    again(settling, &solver);
    return true;
  }
  /// The addresses that some of the numbers of a base come from. One that is
  /// such an address itself is that of its own table.
  Any origin(Any base, Any from) {
    if (base->low != base->high || !from || from == sets.anywhere)
      return from;
    bool own =
        from->contains(base->low) || llvm::any_of(from->few, [&](int address) {
          return address >= z::DataOf &&
                 objects->startingAt(address - z::DataOf, uint16_t(base->low));
        });
    return own ? sets.of(base->low)->from : from;
  }
  /// Part of an access, and the addresses that its cells are read through.
  struct Part {
    Span span;
    Any from;
  };
  struct Inside {
    SmallVector<Part> parts;
    /// Whether nothing is assumed for that.
    bool proven;
  };
  std::optional<Inside> inData(Operation *op, Any base, Any index, int width);
  bool isWatchedAt(int address);
  Any content(Operation *op, const Span &span, Any from);
  void loseTables() { set(&Program::tableless); }
  void fillBuffer(Operation *op, unsigned which, Any base, int part, Flow &now);
  /// Say of an operand which addresses it comes from. One that a system
  /// operation lacks has no place for that.
  void note(SmallVectorImpl<Attribute> &all, Operation *op, unsigned which,
            Any from) {
    if (!writing || which >= op->getNumOperands())
      return;
    all.resize(op->getNumOperands(), UnitAttr::get(module.getContext()));
    all[which] =
        from && from != sets.anywhere
            ? fact(from)
            : z::RangeAttr::get(module.getContext(), z::Least, z::Most, 1);
  }
  bool hasObjects(Operation *op);
  Any property(Operation *op, Any objects, Any numbers);
  void refer(const llvm::BitVector &targets);
  /// Write some bytes from an address on.
  void fill(Operation *op, unsigned which, Any base, int size, Flow &now) {
    if (size > 0)
      store(op, which, base, sets.range(0, size - 1, 1), 1, sets.all, now);
  }
  /// Other code can run, which sets the globals.
  void clobber(Flow &now) {
    for (unsigned global = FirstGlobal; global < VariableCount; ++global)
      now.write(global, sets.all);
  }
  /// Something writes anywhere.
  void forget(Flow &now) {
    clobber(now);
    set(&Program::shapeless);
    loseTables();
  }
  void set(bool Program::*what) {
    Program *all = program();
    change(all, !std::exchange(all->*what, true));
  }

  /// Whether the run may assume this of an operation. A fact that rests on it
  /// says so.
  bool assume(Operation *op, StringRef what);

  // Addresses.
  std::optional<Span> span(Any base, Any index, int width);
  Any inFile(const Span &span);
  Any initial(unsigned function, unsigned local);
  std::optional<unsigned> globalOf(Operation *op);
  Any resultOf(Operation *op);
  int byteAt(int address) const { return uint8_t(bytes[address]); }
  int wordAt(int address) const {
    return int16_t(byteAt(address) << 8 | byteAt(address + 1));
  }

  Attribute fact(Any any);

  DataFlowSolver &solver;
  ModuleOp module;
  const Options &options;
  z::Sets sets;
  std::optional<z::Objects> objects;
  DominanceInfo dominance;
  std::unique_ptr<Cycles> cycles;

  int version = 5, dynamicEnd = 0, staticEnd = 0, globals = 0;
  std::vector<char> bytes;
  SmallVector<func::FuncOp> functions;
  DenseMap<Operation *, unsigned> numbers;
  DenseMap<StringAttr, unsigned> names;
  DenseMap<int, unsigned> packed;
  /// All that a dispatch can go to.
  llvm::BitVector routines;
  SmallVector<unsigned> catching;

  /// The point that is visited, and all that wait for it.
  ProgramPoint *here = nullptr;
  std::set<std::pair<unsigned, ProgramPoint *>> waiting;
  /// Which point to visit first: callees before callers, and what a block goes
  /// to after it. So most of what a block takes has come when it is visited.
  DenseMap<ProgramPoint *, unsigned> order;
  /// The gates by their targets and by their two points. Those of the closed
  /// ones are in blocks without operations.
  std::deque<Gate> gates;
  std::map<std::vector<unsigned>, Gate *> gatesByTargets;
  DenseMap<ProgramPoint *, Gate *> gateAt;
  Region gateBlocks;
  Gate *openGate;
  /// What holds everywhere.
  ProgramPoint *programPoint;
  /// Where the blocks that write to ranges are visited for that.
  ProgramPoint *settling;
  llvm::SmallSetVector<ProgramPoint *, 0> late;
  bool settled = false;

  DenseMap<std::pair<Block *, Value>, SmallVector<Test, 1>> tests;
  DenseMap<Operation *, SmallVector<Any, 2>> widened;
  /// An operation by its name, its predicate and the type of its operands.
  using Kind = std::tuple<void *, int, Type>;
  DenseMap<std::tuple<Kind, int, Any, Any>, Any> computed;
  /// An operation of each kind, whose operands are arguments of the block.
  DenseMap<Kind, Operation *> models;
  Block scratch;
  DenseMap<Span::Key, Any> loaded;
  DenseMap<Span::Key, std::optional<Content>> contents;
  /// The bytes of globals that the text names by their numbers.
  llvm::BitVector named{MemoryBytes};
  /// The origins of the writes without a known end that went to all cells they
  /// can, until code reads another span.
  llvm::DenseSet<Any> spread;

  bool writing = false;
  llvm::SmallSetVector<StringRef, 8> used;
  SmallVector<Attribute> reasons;
  /// For `z.from` and `z.apart`.
  SmallVector<Attribute> origins, written;
};

void Tracked::onUpdate(DataFlowSolver *solver) const {
  AnalysisState::onUpdate(solver);
  for (ProgramPoint *point : readers)
    analyzer->again(point, solver);
}

Analyzer::Analyzer(DataFlowSolver &solver, ModuleOp module,
                   const Options &options)
    : DataFlowAnalysis(solver), solver(solver), module(module),
      options(options), dominance(module) {
  registerAnchorKind<Property>();
  registerAnchorKind<Table>();
  auto number = [&](StringRef name, int otherwise) {
    auto attr = module->getAttrOfType<IntegerAttr>(name);
    return attr ? int(attr.getInt()) : otherwise;
  };
  version = number("z.version", 5);
  if (auto all = module->getAttrOfType<DenseIntElementsAttr>("z.bytes"))
    for (APInt byte : all.getValues<APInt>())
      bytes.push_back(byte.getZExtValue());
  // Without a file nothing is known of memory.
  bytes.resize(std::max<size_t>(bytes.size(), 1 << 16));
  dynamicEnd = number("z.dynamic_end", 1 << 16);
  staticEnd = number("z.static_end", 1 << 16);
  globals = uint16_t(wordAt(0x0c));
  objects.emplace(bytes, version);
  module.walk([&](Operation *op) {
    int from = FirstGlobal, to = VariableCount;
    if (isa<z::Get, z::Set>(op)) {
      from = *globalOf(op);
      to = from + 1;
    } else if (!isa<z::Getvar, z::Setvar>(op)) {
      return;
    } else if (APInt number;
               matchPattern(op->getOperand(0), m_ConstantInt(&number))) {
      from = std::max<int>(number.getZExtValue() % VariableCount, FirstGlobal);
      to = number.getZExtValue() % VariableCount + 1;
    }
    for (int at = globals + 2 * (from - FirstGlobal);
         at < std::min<int>(globals + 2 * (to - FirstGlobal), MemoryBytes);
         ++at)
      named.set(at);
  });

  int scale = version == 3 ? 2 : version == 8 ? 8 : 4;
  int offset = version == 6 || version == 7 ? 8 * uint16_t(wordAt(0x28)) : 0;
  for (auto function : module.getOps<func::FuncOp>()) {
    unsigned number = functions.size();
    functions.push_back(function);
    numbers[function] = number;
    names[function.getNameAttr()] = number;
    if (auto address = function->getAttrOfType<IntegerAttr>("z.address")) {
      int from = address.getInt() - offset;
      if (from >= 0 && from % scale == 0 && from / scale <= UINT16_MAX)
        packed[int16_t(from / scale)] = number;
    }
    if (function.walk([](z::Catch) { return WalkResult::interrupt(); })
            .wasInterrupted())
      catching.push_back(number);
  }
  llvm::DenseSet<int> addresses;
  for (auto [address, routine] : packed)
    addresses.insert(address);
  for (int number = 1; *objects && number <= objects->numbers(); ++number)
    for (const z::Objects::Data &data : objects->data(number))
      addresses.insert(int16_t(data.address));
  sets.setAddresses(std::move(addresses));
}

LogicalResult Analyzer::initialize(Operation *top) {
  if (top != module || functions.empty())
    return module.emitError("the analysis needs a module with functions");
  cycles = std::make_unique<Cycles>(
      module, [&](Operation *op) { return globalOf(op); },
      [&](Operation *op) { return resultOf(op); });
  Block *body = module.getBody();
  programPoint = getProgramPointBefore(module);
  settling = getProgramPointAfter(module);

  routines.resize(functions.size());
  for (auto [number, routine] : packed)
    routines.set(routine);
  Program *all = program();
  all->named.resize(functions.size());
  // The words before all routines are data.
  int data = staticEnd;
  for (func::FuncOp function : functions)
    if (auto address = function->getAttrOfType<IntegerAttr>("z.address"))
      data = std::min(data, int(address.getInt()));
  for (int address = 0; address + 1 < data; ++address)
    if (auto found = packed.find(wordAt(address)); found != packed.end())
      all->named.set(found->second);

  for (func::FuncOp function : functions)
    for (Block &block : function.getBody()) {
      here = getProgramPointBefore(&block);
      read<State>(here);
    }

  // Each routine comes after those that it calls, but for recursion.
  llvm::BitVector seen(functions.size());
  std::function<void(unsigned)> sort = [&](unsigned number) {
    if (seen.test(number))
      return;
    seen.set(number);
    func::FuncOp function = functions[number];
    function.walk([&](func::CallOp call) {
      sort(names.lookup(call.getCalleeAttr().getAttr()));
    });
    for (Block *block :
         llvm::ReversePostOrderTraversal<Block *>(&function.getBody().front()))
      order[getProgramPointBefore(block)] = order.size();
  };
  for (unsigned number = 0; number < functions.size(); ++number)
    sort(number);
  order[settling] = UINT_MAX;
  openGate = makeGate(getProgramPointBefore(body), getProgramPointAfter(body));
  openGate->open = true;

  Flow start;
  start.live = true;
  for (unsigned global = FirstGlobal; global < VariableCount; ++global) {
    int address = (globals + 2 * (global - FirstGlobal)) & UINT16_MAX;
    // The interpreter writes to the header (S 11).
    bool known = address >= 64 && address + 1 < staticEnd;
    start.variables[global].value = known ? sets.of(wordAt(address)) : sets.all;
  }
  auto entry = module->getAttrOfType<FlatSymbolRefAttr>("z.entry");
  unsigned first = entry ? names.lookup(entry.getAttr()) : 0;
  SmallVector<Any> locals;
  for (unsigned n = 0; n < functions[first].getNumArguments(); ++n)
    locals.push_back(initial(first, n));
  enter(first, start, locals);
  return success();
}

/// The value of a local that no argument sets (S 5.2.1).
Any Analyzer::initial(unsigned function, unsigned local) {
  auto address = functions[function]->getAttrOfType<IntegerAttr>("z.address");
  if (version > 4 || !address)
    return sets.of(0);
  size_t at = address.getInt() + 1 + 2 * local;
  return at + 1 < bytes.size() ? sets.of(wordAt(at)) : sets.all;
}

/// The global that an operation on a constant address or number is about.
std::optional<unsigned> Analyzer::globalOf(Operation *op) {
  if (auto get = dyn_cast<z::Get>(op))
    return get.getVariable();
  if (auto set = dyn_cast<z::Set>(op))
    return set.getVariable();
  if (!isa<z::Loadw, z::Storew>(op))
    return std::nullopt;
  unsigned first = isa<z::Storew>(op);
  APInt base, index;
  if (!matchPattern(op->getOperand(first), m_ConstantInt(&base)) ||
      !matchPattern(op->getOperand(first + 1), m_ConstantInt(&index)))
    return std::nullopt;
  int from = uint16_t(base.getZExtValue() + 2 * index.getZExtValue()) - globals;
  if (from < 0 || from % 2 || from >= GlobalBytes)
    return std::nullopt;
  return FirstGlobal + from / 2;
}

/// What the result of arithmetic can be if only its constants are known.
Any Analyzer::resultOf(Operation *op) {
  SmallVector<Any, 2> in;
  for (Value operand : op->getOperands()) {
    APInt number;
    in.push_back(matchPattern(operand, m_ConstantInt(&number))
                     ? sets.of(number.getSExtValue())
                     : anyOf(operand.getType()));
  }
  return computeRange(op, in);
}

bool Analyzer::assume(Operation *op, StringRef what) {
  unsigned line = 0;
  if (auto place = dyn_cast<FileLineColLoc>(op->getLoc()))
    line = place.getLine();
  if (!options.assumed.contains(what) || options.open.contains(line))
    return false;
  if (writing) {
    used.insert(what);
    auto name = StringAttr::get(module.getContext(), what);
    if (!llvm::is_contained(reasons, name))
      reasons.push_back(name);
  }
  return true;
}

//===----------------------------------------------------------------------===//
// Values
//===----------------------------------------------------------------------===//

/// What a value can be in the block that is visited.
Any Analyzer::at(Value value) {
  Any any = read<Known>(value)->any;
  for (auto [test, holds] : testsOf(here->getBlock(), value))
    any = limit(any, value, test, holds);
  return any;
}

/// Whether a test says something of a value.
static bool concerns(Value test, Value value) {
  Operation *op = test.getDefiningOp();
  if (test == value)
    return true;
  if (!test.getType().isInteger(1) ||
      !isa_and_present<arith::CmpIOp, arith::OrIOp, arith::AndIOp>(op))
    return false;
  return llvm::any_of(op->getOperands(),
                      [&](Value operand) { return concerns(operand, value); });
}

/// The tests of a value on the edges that all paths to a block take.
ArrayRef<Test> Analyzer::testsOf(Block *block, Value value) {
  auto found = tests.find({block, value});
  if (found != tests.end())
    return found->second;
  SmallVector<Test, 1> made;
  if (block != value.getParentBlock() && !block->isEntryBlock()) {
    auto *node = dominance.getNode(block);
    if (node && node->getIDom())
      made = SmallVector<Test, 1>(testsOf(node->getIDom()->getBlock(), value));
    Block *before = block->getSinglePredecessor();
    auto fork = before ? dyn_cast<cf::CondBranchOp>(before->getTerminator())
                       : cf::CondBranchOp();
    if (fork && fork.getTrueDest() != fork.getFalseDest() &&
        concerns(fork.getCondition(), value))
      made.push_back({fork.getCondition(), fork.getTrueDest() == block});
  }
  return tests[{block, value}] = std::move(made);
}

/// The test of the second operand that a test of the first one is.
static arith::CmpIPredicate swapped(arith::CmpIPredicate how) {
  using Is = arith::CmpIPredicate;
  switch (how) {
  case Is::slt:
    return Is::sgt;
  case Is::sle:
    return Is::sge;
  case Is::sgt:
    return Is::slt;
  case Is::sge:
    return Is::sle;
  case Is::ult:
    return Is::ugt;
  case Is::ule:
    return Is::uge;
  case Is::ugt:
    return Is::ult;
  case Is::uge:
    return Is::ule;
  default:
    return how;
  }
}

Any Analyzer::compared(Any any, arith::CmpIPredicate how, Any other) {
  using Is = arith::CmpIPredicate;
  if (!any || !other)
    return nullptr;
  switch (how) {
  case Is::eq:
    return sets.meet(any, other);
  case Is::ne:
    return other->low == other->high ? sets.without(any, other->low) : any;
  case Is::slt:
    return sets.clamp(any, z::Least, other->high - 1);
  case Is::sle:
    return sets.clamp(any, z::Least, other->high);
  case Is::sgt:
    return sets.clamp(any, other->low + 1, z::Most);
  case Is::sge:
    return sets.clamp(any, other->low, z::Most);
  default:
    return any;
  }
}

/// What is left of a value if a test holds or not.
Any Analyzer::limit(Any any, Value value, Value test, bool holds) {
  if (test == value)
    return any ? sets.meet(any, sets.of(holds)) : nullptr;
  Operation *op = test.getDefiningOp();
  if (auto compare = dyn_cast_if_present<arith::CmpIOp>(op)) {
    auto how = compare.getPredicate();
    if (!holds)
      how = arith::invertPredicate(how);
    Value lhs = compare.getLhs(), rhs = compare.getRhs();
    if (lhs == value)
      any = compared(any, how, read<Known>(rhs)->any);
    if (rhs == value)
      any = compared(any, swapped(how), read<Known>(lhs)->any);
    return any;
  }
  if (!isa_and_present<arith::OrIOp, arith::AndIOp>(op) ||
      !test.getType().isInteger(1))
    return any;
  Value lhs = op->getOperand(0), rhs = op->getOperand(1);
  if (isa<arith::OrIOp>(op) == holds)
    return sets.join(limit(any, value, lhs, holds),
                     limit(any, value, rhs, holds));
  return limit(limit(any, value, lhs, holds), value, rhs, holds);
}

/// Take the operands of arithmetic in a cycle to the next bound that a test or
/// an operation of the cycle sets, or else to the end of all numbers, where
/// they have grown.
void Analyzer::widen(Operation *op, MutableArrayRef<Any> in) {
  auto &before = widened[op];
  before.resize(in.size());
  SmallVector<int> limits;
  auto bound = [&](int number) {
    for (int near : {-1, 0, 1})
      limits.push_back(std::clamp(number + near, z::Least, z::Most));
  };
  for (unsigned n = 0; n < in.size(); ++n) {
    if (before[n] && sets.join(before[n], in[n]) != before[n] &&
        limits.empty()) {
      const Limits *tests = cycles->limits(op->getResult(0));
      llvm::for_each(tests->numbers, bound);
      for (Value value : tests->values)
        if (Any any = get<Known>(value)->any)
          bound(any->low), bound(any->high);
      llvm::sort(limits);
    }
    // A sum moves a bound of an operand only the way that the other one goes.
    // So it is only there that a cycle can move it for ever.
    bool down = true, up = true;
    if (isa<arith::AddIOp>(op)) {
      down = in[1 - n]->low < 0;
      up = in[1 - n]->high > 0;
    } else if (isa<arith::SubIOp>(op) && n == 0) {
      down = in[1]->high > 0;
      up = in[1]->low < 0;
    }
    before[n] = sets.widen(before[n], in[n], limits, down, up);
  }
  llvm::copy(before, in.begin());
}

/// The result of arithmetic, which is computed from the addresses that are
/// added to or masked. All else gives counts and offsets.
Any Analyzer::compute(Operation *op, ArrayRef<Any> operands) {
  Any made = numbersOf(op, operands), from = nullptr;
  if (!made)
    return made;
  if (isa<arith::AddIOp, arith::AndIOp, arith::OrIOp>(op))
    from = sets.joinFrom(operands[0]->from, operands[1]->from);
  else if (isa<arith::SubIOp>(op))
    from = operands[0]->from;
  return sets.with(made, from);
}

/// The numbers of a result. In a cycle its operands are widened.
Any Analyzer::numbersOf(Operation *op, ArrayRef<Any> operands) {
  SmallVector<Any, 2> in(operands);
  if (llvm::is_contained(in, nullptr))
    return nullptr;
  if (cycles->limits(op->getResult(0)))
    widen(op, in);
  if (in.size() != 2)
    return computeRange(op, in);
  int how = 0;
  if (auto compare = dyn_cast<arith::CmpIOp>(op))
    how = int(compare.getPredicate());
  Type type = op->getOperand(0).getType();
  auto kind = std::make_tuple(op->getName().getAsOpaquePointer(), how, type);
  bool same = op->getOperand(0) == op->getOperand(1);
  Any &made = computed[{kind, int(same), in[0], in[1]}];
  if (made)
    return made;
  // Folding looks at where operands come from too. Those of the model come from
  // nowhere, so what it gives holds for all operations of the kind.
  Operation *&model = models[kind];
  if (!model) {
    model = op->clone();
    for (OpOperand &operand : model->getOpOperands())
      operand.set(scratch.addArgument(type, op->getLoc()));
    scratch.push_back(model);
  }
  // Numbers one by one if there are few.
  SmallVector<int> numbers;
  bool whole = !in[0]->few.empty() && !in[1]->few.empty();
  for (int a : whole ? in[0]->few : ArrayRef<int>())
    for (int b : in[1]->few) {
      if (same && a != b)
        continue;
      SmallVector<OpFoldResult, 1> folded;
      Attribute constants[] = {IntegerAttr::get(type, a),
                               IntegerAttr::get(type, b)};
      IntegerAttr number;
      if (whole && succeeded(model->fold(constants, folded)) &&
          folded.size() == 1) {
        if (auto operand = dyn_cast<Value>(folded[0])) {
          for (int n : {0, 1})
            if (operand == model->getOperand(n))
              number = cast<IntegerAttr>(constants[n]);
        } else {
          number = dyn_cast<IntegerAttr>(cast<Attribute>(folded[0]));
        }
      }
      if (number)
        numbers.push_back(number.getType().isInteger(1)
                              ? number.getValue().getZExtValue()
                              : number.getValue().getSExtValue());
      else
        whole = false;
    }
  return made = whole ? sets.of(numbers) : computeRange(op, in);
}

Any Analyzer::computeRange(Operation *op, ArrayRef<Any> in) {
  // Sums and multiples keep a stride if they do not wrap.
  auto exact = [&](int64_t low, int64_t high, int stride) {
    return low < z::Least || high > z::Most ? sets.all
                                            : sets.range(low, high, stride);
  };
  if (isa<arith::AddIOp>(op))
    return exact(in[0]->low + in[1]->low, in[0]->high + in[1]->high,
                 std::gcd(in[0]->stride, in[1]->stride));
  if (isa<arith::SubIOp>(op))
    return exact(in[0]->low - in[1]->high, in[0]->high - in[1]->low,
                 std::gcd(in[0]->stride, in[1]->stride));
  if (isa<arith::MulIOp>(op))
    for (int n : {0, 1})
      if (in[n]->low == in[n]->high) {
        int64_t by = in[n]->low, a = by * in[1 - n]->low,
                b = by * in[1 - n]->high;
        return exact(std::min(a, b), std::max(a, b),
                     std::abs(by) * in[1 - n]->stride);
      }
  auto infer = dyn_cast<InferIntRangeInterface>(op);
  Any made = anyOf(op->getResult(0).getType());
  if (!infer)
    return made;
  SmallVector<ConstantIntRanges> ranges;
  for (auto [any, operand] : llvm::zip_equal(in, op->getOperands())) {
    unsigned width = operand.getType().getIntOrFloatBitWidth();
    APInt low(width, any->low, true, true), high(width, any->high, true, true);
    ranges.push_back(width == 1 ? ConstantIntRanges::fromUnsigned(low, high)
                                : ConstantIntRanges::fromSigned(low, high));
  }
  infer.inferResultRanges(
      ranges, [&](Value value, const ConstantIntRanges &range) {
        if (value != op->getResult(0))
          return;
        made = value.getType().isInteger(1)
                   ? sets.range(range.umin().getZExtValue(),
                                range.umax().getZExtValue(), 1)
                   : sets.range(range.smin().getSExtValue(),
                                range.smax().getSExtValue(), 1);
      });
  return made;
}

//===----------------------------------------------------------------------===//
// Addresses
//===----------------------------------------------------------------------===//

/// The addresses of an access that does not wrap.
std::optional<Span> Analyzer::span(Any base, Any index, int width) {
  if ((base->low < 0) != (base->high < 0))
    return std::nullopt;
  int wrap = base->low < 0 ? 1 << 16 : 0;
  Span made{base->low + wrap + width * index->low,
            base->high + wrap + width * index->high,
            std::gcd(base->stride, width * index->stride), width};
  if (made.low < 0 || made.last() > UINT16_MAX)
    return std::nullopt;
  return made;
}

/// What the file has at addresses that nothing can write.
Any Analyzer::inFile(const Span &span) {
  Any &made = loaded[{span.low, span.high, span.step, span.width}];
  if (made)
    return made;
  SmallVector<int> numbers;
  for (int at = span.low; at <= span.high; at += std::max(span.step, 1))
    numbers.push_back(span.width == 2 ? wordAt(at) : byteAt(at));
  return made = sets.of(numbers);
}

/// All pairs of numbers, where a set that has more than a few stays whole.
template <typename Do> static void each(z::Sets &sets, Any a, Any b, Do &&act) {
  auto parts = [&](Any any) {
    SmallVector<Any> made;
    for (int number : any->few)
      made.push_back(sets.of(number));
    return any->few.empty() ? SmallVector<Any>{any} : made;
  };
  SmallVector<Any> second = parts(b);
  for (Any m : parts(a))
    for (Any n : second)
      act(m, n);
}

/// The parts of an access through the address of a property that are in its
/// data, where all of it is assumed to be. None if the base can be another
/// address.
std::optional<Analyzer::Inside> Analyzer::inData(Operation *op, Any base,
                                                 Any index, int width) {
  Any from = base->from;
  if (!from || from == sets.anywhere || from->low < z::DataOf ||
      !hasObjects(op))
    return std::nullopt;
  SmallVector<Part> parts;
  bool inside = true;
  // The cells of some data that the access can go to. Without a span they are
  // `step` apart from the address `at`.
  auto add = [&](const z::Objects::Data &data, const std::optional<Span> &where,
                 int at, int step, Any from) {
    int low = data.address, high = data.address + data.size - width;
    if (where)
      at = where->low, step = std::max(where->step, 1);
    low += ((at - low) % step + step) % step;
    if (where) {
      low += std::max(0, at - low);
      high = std::min(high, where->high);
    }
    if (low > high)
      return;
    high -= (high - low) % step;
    parts.push_back({{low, high, low == high ? 0 : step, width}, from});
  };
  auto each = [&](Any base, int at, int step, const z::Objects::Data *only) {
    SmallVector<Any> indices;
    for (int number : index->few)
      indices.push_back(sets.of(number));
    if (indices.empty())
      indices.push_back(index);
    for (Any index : indices) {
      auto where = span(base, index, width);
      inside &= only && where && where->low >= only->address &&
                where->last() < only->address + only->size;
      if (only)
        add(*only, where, at, step, sets.of(base->low)->from);
      else
        for (int address : from->few)
          for (auto &data : objects->data(address - z::DataOf))
            add(data, where, at, step, from);
    }
  };
  // An index that wraps keeps the powers of 2 of its stride.
  int step = std::gcd(width * std::max(index->stride, 1), 1 << 16);
  bool others = base->all().empty();
  for (int number : base->all()) {
    int at = uint16_t(number);
    const z::Objects::Data *data = nullptr;
    for (int address : from->few)
      if (!data)
        data = objects->startingAt(address - z::DataOf, at);
    if (data)
      each(sets.of(number), at, step, data);
    else if (!base->few.empty())
      each(sets.of(number), at, step, nullptr);
    else
      others = true;
  }
  if (others)
    each(base, 0, 1, nullptr);
  if (!inside && !assume(op, Bounds))
    return std::nullopt;
  return Inside{parts, inside};
}

/// What an access to some addresses gives, or null if that is not known.
Any Analyzer::content(Operation *op, const Span &span, Any from) {
  if (span.low >= dynamicEnd && span.last() < staticEnd)
    return inFile(span);
  return span.low >= HeaderBytes && span.last() < dynamicEnd
             ? table(op, span, from)
             : nullptr;
}

Any Analyzer::load(Operation *op, unsigned which, Any base, Any index,
                   int width, const Flow &now) {
  Any other = width == 2 ? sets.all : sets.range(0, UINT8_MAX, 1);
  Any made = nullptr, from = base->from;
  bool rests = false;
  if (auto inside = inData(op, base, index, width)) {
    for (const Part &part : inside->parts) {
      Any found = content(op, part.span, part.from);
      made = sets.join(made, found ? found : other);
    }
    // No run gets here if there is nothing that it can read.
    if (!made || fact(made) != fact(other))
      note(origins, op, which, from);
    return made;
  }
  each(sets, base, index, [&](Any base, Any index) {
    Any table = origin(base, from);
    // A number wraps, and a range that does can go anywhere.
    if (base->low == base->high && index->low == index->high) {
      int address = uint16_t(base->low + width * index->low);
      int from = address - globals;
      if (width == 2 && from % 2 == 0 && isGlobal(address)) {
        made = sets.join(made, now.variables[FirstGlobal + from / 2].value);
        return;
      }
      base = sets.of(int16_t(address));
      index = sets.of(0);
    }
    auto where = span(base, index, width);
    Any found = where ? content(op, *where, table) : nullptr;
    rests |= found && where->low < dynamicEnd;
    made = sets.join(made, found ? found : other);
  });
  if (rests && fact(made) != fact(other))
    note(origins, op, which, from);
  return made;
}

void Analyzer::store(Operation *op, unsigned which, Any base, Any index,
                     int width, Any value, Flow &now) {
  auto change = [&](const Span &span, Any value) {
    int end = globals + GlobalBytes - 1;
    for (int at = std::max(span.low, globals); at <= std::min(span.last(), end);
         ++at)
      now.mayWrite(FirstGlobal + (at - globals) / 2, sets.all, sets);
    touch(span, value);
  };
  Any from = base->from;
  auto one = [](Any any) { return any->low == any->high; };
  // The global that is written, if it is one word.
  auto word = [&](Any base, Any index) -> std::optional<unsigned> {
    int from = uint16_t(base->low + 2 * index->low) - globals;
    if (width != 2 || from < 0 || from % 2 || from >= GlobalBytes)
      return std::nullopt;
    return FirstGlobal + from / 2;
  };
  auto address = [&](Any base, Any index) {
    int at = uint16_t(base->low + width * index->low);
    return Span{at, at, 0, width};
  };
  if (one(base) && one(index))
    if (auto global = word(base, index)) {
      write(address(base, index), value);
      return now.write(*global, value);
    }
  if (auto inside = inData(op, base, index, width)) {
    if (!inside->proven)
      note(written, op, which, from);
    if (llvm::any_of(inside->parts,
                     [](const Part &part) { return part.span.step; }) &&
        defer())
      return;
    for (const Part &part : inside->parts) {
      write(part.span, value);
      if (!isWatched(part.span.low, part.span.last()))
        continue;
      if (defer())
        return;
      change(part.span, value);
    }
    return;
  }
  each(sets, base, index, [&](Any base, Any index) {
    bool single = one(base) && one(index);
    auto where = single ? address(base, index) : span(base, index, width);
    if (where) {
      if (!single && defer())
        return;
      write(*where, value);
      auto global = single ? word(base, index) : std::nullopt;
      if ((!global && !isWatched(where->low, where->last())) || defer())
        return;
      if (global)
        return now.mayWrite(*global, value, sets);
      if (single || !staysApart(op, base))
        change(*where, value);
      return;
    }
    Any own = origin(base, from);
    bool known = own && own != sets.anywhere;
    if (known ? !assume(op, Bounds) : !staysApart(op, base)) {
      if (defer())
        return;
      Span all{0, UINT16_MAX, 1, 1};
      write(all, sets.all);
      return change(all, sets.all);
    }
    note(written, op, which, from);
    writeFrom(op, own);
    // The watched places that the base comes from are its own.
    if (known)
      for (int address : own->few) {
        if (!isWatchedAt(address))
          continue;
        if (defer())
          return;
        if (address >= z::DataOf)
          for (auto &data : objects->data(address - z::DataOf))
            change({data.address, data.address, 0, 1}, sets.all);
        else
          change({uint16_t(address), uint16_t(address), 0, 1}, sets.all);
      }
  });
}

/// Whether a write through a base that can go far is assumed not to reach a
/// place that code names. It is not if the base is the address of one.
bool Analyzer::staysApart(Operation *op, Any base) {
  auto one = [&](int address) { return isWatchedAt(address); };
  auto table = span(base, sets.of(0), 1);
  if (table && !isWatched(table->low, table->high))
    return assume(op, Bounds);
  if (base->from && base->from != sets.anywhere)
    return llvm::none_of(base->from->few, one) && assume(op, Bounds);
  bool within = table.has_value();
  for (int at = table ? table->low : 0; within && at <= table->high; ++at)
    within = isWatched(at, at);
  return !within && assume(op, Named);
}

/// Whether reached code reads the global at an address by its number.
bool Analyzer::isGlobal(int address) {
  int from = address - globals;
  return from >= 0 && from < GlobalBytes &&
         read<Program>(programPoint)->variables.test(FirstGlobal + from / 2);
}

/// Whether some of these bytes are those of a global or a property that reached
/// code reads by its number, or of the layout of the objects if a fact rests on
/// it.
bool Analyzer::isWatched(int low, int high) {
  for (int at = std::max(low, globals);
       at <= std::min(high, globals + GlobalBytes - 1); ++at)
    if (isGlobal(at))
      return true;
  const Program *all = read<Program>(programPoint);
  return all->shaped &&
         (objects->isShape(low, high) ||
          llvm::any_of(objects->within(low, high),
                       [&](const z::Objects::Cell &cell) {
                         return all->properties.test(cell.number);
                       }));
}

/// The same of an address that a base comes from.
bool Analyzer::isWatchedAt(int address) {
  if (address < z::DataOf)
    return isWatched(uint16_t(address), uint16_t(address));
  const Program *all = read<Program>(programPoint);
  return all->shaped && all->properties.test(address - z::DataOf);
}

/// Reached code reads these variables or properties.
void Analyzer::name(llvm::BitVector Program::*all, ArrayRef<int> numbers) {
  Program *program = this->program();
  llvm::BitVector &named = program->*all;
  bool changed = false;
  for (int number : numbers) {
    changed |= !named.test(uint8_t(number));
    named.set(uint8_t(number));
  }
  change(program, changed);
}

//===----------------------------------------------------------------------===//
// Properties
//===----------------------------------------------------------------------===//

/// Write to some of the bytes of a span, which can be those of properties.
void Analyzer::touch(const Span &span, Any value) {
  if (!*objects)
    return;
  if (objects->isShape(span.low, span.last()))
    set(&Program::shapeless);
  auto starts = [&](int at) {
    return at >= span.low && at <= span.high &&
           (at - span.low) % std::max(span.step, 1) == 0;
  };
  for (const z::Objects::Cell &cell : objects->within(span.low, span.last())) {
    bool exact = starts(cell.address), other = span.width != cell.size;
    for (int at = cell.address - span.width + 1;
         at < cell.address + cell.size && !other; ++at)
      other = at != cell.address && starts(at);
    if (exact || other)
      give(getLatticeAnchor<Property>(cell.number),
           sets.low(other ? sets.all : value, cell.size));
  }
}

/// Whether the object tables are laid out as they are in the file.
bool Analyzer::hasObjects(Operation *op) {
  if (!*objects || read<Program>(programPoint)->shapeless ||
      !assume(op, Tables))
    return false;
  set(&Program::shaped);
  return true;
}

/// What an operation can read from properties of objects.
Any Analyzer::property(Operation *op, Any objects, Any numbers) {
  auto exists = [&](int number) {
    return number > 0 && number <= this->objects->numbers();
  };
  if (numbers->few.empty() || !llvm::all_of(numbers->few, exists) ||
      !hasObjects(op))
    return sets.all;
  name(&Program::properties, numbers->few);
  Any made = nullptr;
  for (int number : numbers->few) {
    made = sets.join(made, this->objects->value(sets, objects, number));
    made =
        sets.join(made, read<Known>(getLatticeAnchor<Property>(number))->any);
  }
  // No object has such a number, which breaks a rule.
  return made ? made : sets.all;
}

//===----------------------------------------------------------------------===//
// Tables
//===----------------------------------------------------------------------===//

const std::optional<Analyzer::Content> &Analyzer::contentOf(const Span &span) {
  auto [found, isNew] = contents.try_emplace(span.key());
  if (!isNew)
    return found->second;
  int extension = version < 5 ? 0 : uint16_t(wordAt(0x36));
  Content made;
  SmallVector<int> numbers;
  for (int at = span.low; at <= span.high; at += std::max(span.step, 1)) {
    int last = at + span.width - 1;
    // The interpreter writes to the extension of the header (S 11.1.7).
    if (named.find_first_in(at, last + 1) >= 0 ||
        (extension && last >= extension && at < extension + ExtensionBytes) ||
        (*objects && objects->isEntry(at, last)))
      return found->second;
    ArrayRef<z::Objects::Cell> cells;
    if (*objects)
      cells = objects->within(at, last);
    if (!cells.empty() &&
        (cells[0].address != at || cells[0].size != span.width))
      return found->second;
    if (cells.empty())
      made.more = true;
    else
      made.properties.insert(cells[0].number);
    numbers.push_back(span.width == 2 ? wordAt(at) : byteAt(at));
  }
  made.file = sets.of(numbers);
  return found->second = std::move(made);
}

/// What code can read from the cells of a span, or null if that is not known.
/// `from` is where their addresses come from.
Any Analyzer::table(Operation *op, const Span &span, Any from) {
  const std::optional<Content> &content = contentOf(span);
  if (!content || read<Program>(programPoint)->tableless ||
      (!content->properties.empty() && !hasObjects(op)))
    return nullptr;
  Any made = content->file;
  name(&Program::properties, content->properties.getArrayRef());
  for (int number : content->properties)
    made = sets.join(
        made, sets.low(read<Known>(getLatticeAnchor<Property>(number))->any,
                       span.width));
  if (!content->more)
    return made;
  Cells *tables = get<Cells>(programPoint);
  auto [place, isNew] = tables->spans.insert({span.key(), nullptr});
  Any owners = sets.joinFrom(place->second, from ? from : sets.anywhere);
  bool changed = isNew || owners != place->second;
  place->second = owners;
  if (isNew)
    for (int at = span.low; at <= span.high; at += std::max(span.step, 1))
      tables->bytes.set(at, at + span.width);
  if (changed)
    spread.clear();
  change(tables, changed);
  return sets.join(made, read<Known>(getLatticeAnchor<Table>(span.key()))->any);
}

/// Write to some cells of a span.
void Analyzer::write(const Span &span, Any value) {
  const Cells *tables = read<Cells>(programPoint);
  if (tables->bytes.find_first_in(span.low, span.last() + 1) < 0)
    return;
  for (auto &[key, owners] : tables->spans) {
    auto [low, high, step, width] = key;
    int apart = std::gcd(step, span.step);
    Any made = nullptr;
    // How far after a written cell one that is read can start.
    for (int by = 1 - width; by < span.width; ++by) {
      int between = low - span.low - by;
      if (low > span.high + by || high < span.low + by ||
          (apart ? between % apart : between))
        continue;
      bool same = by == 0 && width == span.width;
      bool isLow = width == 1 && by == span.width - 1;
      made = sets.join(made, sets.low(same || isLow ? value : sets.all, width));
    }
    if (made)
      give(getLatticeAnchor<Table>(key), made);
  }
}

/// Write to any cell that is read through an address that a base comes from.
/// All others are assumed to be apart.
void Analyzer::writeFrom(Operation *op, Any from) {
  bool known = from && from != sets.anywhere;
  if (!assume(op, known ? Bounds : Named))
    return write({0, UINT16_MAX, 1, 1}, sets.all);
  if (!known)
    return;
  const Cells *tables = read<Cells>(programPoint);
  // The data of a property and an address in it are the same table.
  auto isIn = [&](int address, int data) {
    return data >= z::DataOf && address < z::DataOf &&
           objects->isIn(data - z::DataOf, uint16_t(address));
  };
  auto shares = [&](Any owners) {
    return owners == sets.anywhere || llvm::any_of(owners->few, [&](int a) {
             return llvm::any_of(from->few, [&](int b) {
               return a == b || isIn(a, b) || isIn(b, a);
             });
           });
  };
  // What is written stays, so once is enough for the same cells.
  if (!spread.insert(from).second)
    return;
  llvm::BitVector bytes(MemoryBytes);
  for (auto &[key, owners] : tables->spans) {
    auto [low, high, step, width] = key;
    for (int at = low; at <= high && shares(owners); at += std::max(step, 1))
      bytes.set(at, at + width);
  }
  for (auto &[key, owners] : tables->spans) {
    auto [low, high, step, width] = key;
    bool hit = false;
    for (int at = low; at <= high && !hit; at += std::max(step, 1))
      hit = bytes.find_first_in(at, at + width) >= 0;
    if (hit)
      give(getLatticeAnchor<Table>(key), sets.low(sets.all, width));
  }
}

/// Write to a buffer, whose first byte says how many parts it has room for. If
/// that is not known, it is assumed that the buffer has the room.
void Analyzer::fillBuffer(Operation *op, unsigned which, Any base, int part,
                          Flow &now) {
  Any any = sets.range(0, UINT8_MAX, 1);
  Any count = load(op, which, base, sets.of(0), 1, now);
  if (!count)
    return;
  bool open = sets.with(count, nullptr) == any && staysApart(op, base);
  store(op, which, base,
        open ? sets.all : sets.range(1, 1 + part * count->high, 1), 1, sets.all,
        now);
}

//===----------------------------------------------------------------------===//
// Calls
//===----------------------------------------------------------------------===//

void Analyzer::enter(unsigned function, const Flow &now,
                     ArrayRef<Any> arguments) {
  Block *block = &functions[function].getBody().front();
  Flow flow;
  flow.live = true;
  for (auto [number, cell] : llvm::enumerate(flow.variables)) {
    // Nothing reads a local before the routine sets it.
    cell.value = number < FirstGlobal ? sets.all : now.variables[number].value;
    cell.copy.setInt(true);
  }
  for (auto [parameter, any] : llvm::zip(block->getArguments(), arguments))
    give(parameter, any);
  join(getProgramPointBefore(block), flow);
  auto *reached =
      getOrCreate<dataflow::Executable>(getProgramPointBefore(block));
  if (!writing)
    propagateIfChanged(reached, reached->setToLive());
}

Analyzer::Gate *Analyzer::makeGate(ProgramPoint *entry, ProgramPoint *exit) {
  Gate *gate = &gates.emplace_back(Gate{entry, exit, {}});
  for (ProgramPoint *point : {entry, exit}) {
    order[point] = order.size();
    gateAt[point] = gate;
    get<State>(entry)->readers.insert(point);
  }
  return gate;
}

/// The gate of all dispatches to these routines.
Analyzer::Gate *Analyzer::gateTo(ArrayRef<unsigned> targets) {
  Gate *&gate = gatesByTargets[targets.vec()];
  if (gate)
    return gate;
  gate = makeGate(getProgramPointBefore(&gateBlocks.emplaceBlock()),
                  getProgramPointBefore(&gateBlocks.emplaceBlock()));
  gate->targets.resize(functions.size());
  for (unsigned target : targets)
    gate->targets.set(target);
  return gate;
}

/// Call a routine or those of a gate. `nothing` says that the address can be 0,
/// which does nothing and gives 0.
bool Analyzer::call(Operation *op, std::optional<unsigned> target, Gate *gate,
                    ArrayRef<Value> arguments, unsigned given, bool nothing,
                    Flow &now) {
  Flow after;
  Any result = nullptr;
  auto comeBack = [&](const Flow &from) {
    if (!from.live)
      return;
    Flow back = now;
    for (auto [number, mine] : llvm::enumerate(back.variables)) {
      const Cell &theirs = from.variables[number];
      if (number < FirstGlobal || !theirs.written)
        continue;
      bool kept = theirs.copy.getInt();
      for (Any *any : {&mine.value, &mine.written})
        *any = kept ? sets.join(*any, theirs.written) : theirs.written;
      mine.copy = {Value(), mine.copy.getInt() && kept};
    }
    after.join(back, sets);
    result = sets.join(result, from.passed[0]);
  };
  if (nothing) {
    after.join(now, sets);
    result = sets.of(0);
  }
  SmallVector<Any> values;
  for (Value value : arguments)
    values.push_back(at(value));
  if (target) {
    unsigned most = functions[*target].getNumArguments();
    values.truncate(std::min<size_t>(values.size(), most));
    while (values.size() < most)
      values.push_back(initial(*target, values.size()));
    enter(*target, now, values);
    comeBack(read<State>(exitOf(functions[*target]))->flow);
  }
  if (gate) {
    Flow entry = now;
    for (Cell &cell : entry.variables)
      cell.written = nullptr, cell.copy = {};
    llvm::copy(values, entry.passed.begin());
    entry.fewest = given;
    join(gate->entry, entry);
    comeBack(read<State>(gate->exit)->flow);
  }
  if (!after.live)
    return false;
  now = after;
  if (op->getNumResults())
    give(op->getResult(0), result);
  return true;
}

bool Analyzer::dispatch(Operation *op, Value address, ValueRange arguments,
                        Flow &now) {
  Any any = at(address);
  SmallVector<unsigned> targets;
  bool open = any->all().empty(), lost = false;
  for (int number : any->all()) {
    if (auto found = packed.find(number); found != packed.end())
      targets.push_back(found->second);
    else
      lost |= number != 0;
  }
  if (open && !assume(op, Referred)) {
    refer(routines);
    lost = true;
  }
  if (lost && !assume(op, Found))
    set(&Program::lost);
  llvm::sort(targets);
  if (auto call = dyn_cast<z::Dispatch>(op); call && writing) {
    SmallVector<Attribute> all;
    for (unsigned target : targets)
      all.push_back(FlatSymbolRefAttr::get(functions[target].getNameAttr()));
    call.setTargetsAttr(ArrayAttr::get(op->getContext(), all));
    call.setComplete(!open);
  }
  std::optional<unsigned> only;
  if (targets.size() == 1)
    only = targets[0];
  Gate *gate = open ? openGate : targets.size() > 1 ? gateTo(targets) : nullptr;
  return call(op, only, gate, llvm::to_vector(arguments), arguments.size(),
              any->contains(0), now);
}

/// An open dispatch can go to these routines.
void Analyzer::refer(const llvm::BitVector &targets) {
  Program *all = program();
  bool changed = targets.test(all->named);
  all->named |= targets;
  change(all, changed);
}

//===----------------------------------------------------------------------===//
// Operations
//===----------------------------------------------------------------------===//

void Analyzer::branch(BranchOpInterface op, Flow &now) {
  Block *block = op->getBlock();
  // DeadCodeAnalysis wants to know which operands are constant.
  for (Value operand : op->getOperands()) {
    using Constant = dataflow::Lattice<dataflow::ConstantValue>;
    Any any = at(operand);
    Attribute number;
    if (any && any->low == any->high)
      number = IntegerAttr::get(operand.getType(), any->low);
    auto *constant = getOrCreate<Constant>(operand);
    if (!writing)
      propagateIfChanged(constant, constant->join(dataflow::ConstantValue(
                                       number, op->getDialect())));
  }
  auto fork = dyn_cast<cf::CondBranchOp>(op.getOperation());
  for (unsigned n = 0; n < op->getNumSuccessors(); ++n) {
    Block *to = op->getSuccessor(n);
    auto *edge = getLatticeAnchor<dataflow::CFGEdge>(block, to);
    if (!getOrCreateFor<dataflow::Executable>(here, edge)->isLive())
      continue;
    Value test;
    if (fork && fork.getTrueDest() != fork.getFalseDest())
      test = fork.getCondition();
    auto after = [&](Any any, Value value) {
      return test && concerns(test, value) ? limit(any, value, test, n == 0)
                                           : any;
    };
    Flow next = now;
    bool possible = true;
    for (Cell &cell : next.variables) {
      Value copy = cell.copy.getPointer();
      if (!copy)
        continue;
      cell.value = after(cell.value, copy);
      cell.written = after(cell.written, copy);
      possible &= cell.value != nullptr;
    }
    SmallVector<Any> given;
    for (Value operand : op.getSuccessorOperands(n).getForwardedOperands())
      given.push_back(after(at(operand), operand));
    if (!possible || llvm::is_contained(given, nullptr))
      continue;
    for (auto [parameter, any] : llvm::zip_equal(to->getArguments(), given))
      give(parameter, any);
    join(getProgramPointBefore(to), next);
  }
}

/// What an instruction of the interpreter does to memory and to the flow.
void Analyzer::system(z::Sys op, Flow &now) {
  ValueRange values = op.getValues();
  auto operand = [&](size_t n) {
    return n < values.size() ? at(values[n]) : sets.of(0);
  };
  StringRef name = op.getName();
  // The interpreter calls these routines when it likes.
  bool line = name == "put_wind_prop" && operand(1)->contains(8);
  if (line || (name == "sound_effect" && values.size() > 3)) {
    Value routine = values[line ? 2 : 3];
    Any address = at(routine);
    if (address->low || address->high) {
      if (!assume(op, Interrupt))
        set(&Program::lost);
      Flow then = now;
      clobber(then);
      dispatch(op, routine, {}, then);
    }
  }
  if (!op.getWrites())
    return;
  // Which operand has the address, and how many bytes it is of.
  if (name == "output_stream") {
    // All that is printed from here on goes to a table of any length.
    bool toMemory = false;
    if (operand(0)->contains(3))
      each(sets, operand(1), sets.of(0),
           [&](Any base, Any) { toMemory |= !staysApart(op, base); });
    if (toMemory) {
      set(&Program::printsToMemory);
      loseTables();
    } else if (operand(0)->contains(3)) {
      note(written, op, 1, operand(1)->from);
      each(sets, operand(1), sets.of(0), [&](Any base, Any) {
        writeFrom(op, origin(base, operand(1)->from));
      });
    }
  } else if (name == "restore" || name == "save") {
    // The state that is restored is that of a run at `save`. To restore a part
    // of memory is to write to it. Its size has no sign.
    if (values.size() > 1 && name == "restore")
      store(op, 0, operand(0),
            operand(1)->low < 0 ? sets.all : sets.range(0, operand(1)->high, 1),
            1, sets.all, now);
  } else if (name == "tokenise") {
    fillBuffer(op, 1, operand(1), 4, now);
  } else if (name == "encode_text") {
    fill(op, 3, operand(3), 6, now);
  } else if (name == "get_cursor") {
    fill(op, 0, operand(0), 4, now);
  } else if (name == "picture_data") {
    fill(op, 1, operand(1), 4, now);
  } else if (name == "read_mouse") {
    fill(op, 0, operand(0), 8, now);
  } else if (name != "save_undo" && name != "restore_undo") {
    forget(now);
  }
}

bool Analyzer::step(Operation *op, Flow &now) {
  // Each use of a value that cannot be is in code that cannot run.
  SmallVector<Any, 4> in;
  for (Value operand : op->getOperands())
    in.push_back(at(operand));
  if (llvm::is_contained(in, nullptr))
    return false;
  auto other = [&] {
    for (Value value : op->getResults()) {
      Any any = anyOf(value.getType());
      if (auto infer = dyn_cast<InferIntRangeInterface>(op))
        any = op->getNumResults() == 1 ? compute(op, in) : any;
      give(value, any);
    }
  };
  return TypeSwitch<Operation *, bool>(op)
      .Case([&](arith::ConstantOp op) {
        auto number = cast<IntegerAttr>(op.getValue());
        bool isTruth = number.getType().isInteger(1);
        int value = isTruth ? number.getValue().getZExtValue()
                            : number.getValue().getSExtValue();
        give(op.getResult(), sets.of(value));
        // Reached code names the routine.
        auto found = isTruth ? packed.end() : packed.find(value);
        if (found != packed.end()) {
          llvm::BitVector routine(functions.size());
          refer(routine.set(found->second));
        }
        return true;
      })
      .Case([&](z::Get op) {
        Cell &cell = now.variables[op.getVariable()];
        name(&Program::variables, int(op.getVariable()));
        give(op.getValue(), cell.value);
        cell.copy.setPointer(op.getValue());
        return true;
      })
      .Case([&](z::Set op) {
        now.write(op.getVariable(), in[0], op.getValue());
        return true;
      })
      .Case([&](z::Getvar op) {
        name(&Program::variables, in[0]->few);
        Any made = in[0]->few.empty() ? sets.all : nullptr;
        for (int number : in[0]->few) {
          unsigned n = uint8_t(number);
          made = sets.join(made, n ? now.variables[n].value : sets.all);
        }
        give(op.getValue(), made);
        return true;
      })
      .Case([&](z::Setvar op) {
        ArrayRef<int> few = in[0]->few;
        if (few.size() == 1) {
          now.write(uint8_t(few[0]), in[1], op.getValue());
          return true;
        }
        llvm::BitVector can(VariableCount);
        for (int number : few)
          can.set(uint8_t(number));
        for (unsigned n = 0; n < VariableCount && few.empty(); ++n)
          can[n] = in[0]->low < 0 || in[0]->high >= int(VariableCount) ||
                   in[0]->contains(n);
        // A number that can be that of any global says nothing.
        if (can.find_first_unset_in(FirstGlobal, VariableCount) < 0 &&
            assume(op, Named))
          can.reset(FirstGlobal, VariableCount);
        for (unsigned n : can.set_bits())
          now.mayWrite(n, in[1], sets);
        return true;
      })
      .Case<z::Loadb, z::Loadw>([&](auto op) {
        give(op.getValue(),
             load(op, 0, in[0], in[1], isa<z::Loadw>(op) ? 2 : 1, now));
        return true;
      })
      .Case<z::Storeb, z::Storew>([&](auto op) {
        store(op, 1, in[1], in[2], isa<z::Storew>(op) ? 2 : 1, in[0], now);
        return true;
      })
      .Case([&](z::Copy op) {
        int size = std::max(std::abs(in[2]->low), std::abs(in[2]->high));
        // Without a size it has no known end.
        bool open = sets.with(in[2], nullptr) == sets.anywhere;
        auto write = [&](unsigned which, Any to) {
          if (open)
            store(op, which, to, sets.all, 1, sets.all, now);
          else
            fill(op, which, to, size, now);
        };
        if (in[1]->contains(0))
          write(0, in[0]);
        if (Any to = sets.without(in[1], 0))
          write(1, to);
        return true;
      })
      .Case([&](z::Line op) {
        // A letter has a byte and a word has four (S 15 read).
        fillBuffer(op, 0, in[0], 1, now);
        if (Any words = sets.without(in[1], 0))
          fillBuffer(op, 1, words, 4, now);
        give(op.getKey(), sets.range(0, UINT8_MAX, 1));
        give(op.getLate(), sets.truth);
        return true;
      })
      .Case([&](z::Key op) {
        give(op.getKey(), sets.range(0, UINT8_MAX, 1));
        give(op.getLate(), sets.truth);
        return true;
      })
      .Case([&](z::Print op) {
        if (read<Program>(programPoint)->printsToMemory)
          forget(now);
        return true;
      })
      .Case([&](z::Sys op) {
        system(op, now);
        other();
        return true;
      })
      .Case([&](z::Prop op) {
        give(op.getValue(), property(op, in[0], in[1]));
        return true;
      })
      .Case([&](z::Propaddr op) {
        Any made = nullptr;
        if (!in[1]->few.empty() && hasObjects(op))
          for (int number : in[1]->few)
            made = sets.join(made, objects->address(sets, in[0], number));
        give(op.getValue(), made ? made : sets.all);
        return true;
      })
      .Case<z::Setattr, z::Insert, z::Remove, z::Setprop>([&](Operation *op) {
        // What it writes to depends on the tables of the file.
        if (!*objects ||
            (isa<z::Setprop>(op) && !read<Cells>(programPoint)->spans.empty() &&
             !hasObjects(op)))
          loseTables();
        if (!assume(op, Tables))
          forget(now);
        else if (isa<z::Setprop>(op))
          for (int number = 1; number <= objects->numbers(); ++number)
            if (in[1]->contains(number))
              give(getLatticeAnchor<Property>(number),
                   objects->written(sets, in[0], number, in[2]));
        return true;
      })
      .Case([&](func::CallOp op) {
        return call(op, names.lookup(op.getCalleeAttr().getAttr()), nullptr,
                    llvm::to_vector(op.getOperands()), 0, false, now);
      })
      .Case([&](z::Dispatch op) {
        return dispatch(op, op.getAddress(), op.getArguments(), now);
      })
      .Case([&](func::ReturnOp op) {
        for (Cell &cell : now.variables)
          cell.copy.setPointer(Value());
        now.passed[0] = in[0];
        join(exitOf(op->getParentOfType<func::FuncOp>()), now);
        return false;
      })
      .Case([&](z::Throw op) {
        // All that any routine wrote since the one that caught was called.
        for (Cell &cell : now.variables) {
          cell.written = cell.value;
          cell.copy = {};
        }
        now.passed[0] = in[0];
        for (unsigned function : catching)
          join(exitOf(functions[function]), now);
        return false;
      })
      .Case([&](z::Jump op) {
        // The text does not say what comes after it.
        if (!assume(op, Found))
          set(&Program::lost);
        return false;
      })
      .Case([&](z::Stop) { return false; })
      .Case([&](BranchOpInterface op) {
        branch(op, now);
        return false;
      })
      .Default([&](Operation *op) {
        if (!isMemoryEffectFree(op) &&
            !isa<z::Pop, z::Push, z::RandomOp, z::Arguments, z::Catch, z::Scan,
                 z::Attr, z::Parent, z::Sibling, z::Child, z::Propnext,
                 z::Proplen>(op))
          forget(now);
        other();
        return true;
      });
}

LogicalResult Analyzer::visit(ProgramPoint *point) {
  // Then nothing is known, whatever else is found.
  if (program()->lost)
    return success();
  // The solver has a turn for each point that waits. Edges that come to be live
  // give it a point.
  if (!settled && point != programPoint) {
    again(point, &solver);
    return success();
  }
  if (!settled)
    point = waiting.extract(waiting.begin()).value().second;
  here = point;
  if (point == settling) {
    settled = true;
    for (ProgramPoint *block : late.takeVector())
      (void)visit(block);
    settled = false;
    return success();
  }
  if (Gate *gate = gateAt.lookup(point)) {
    const Flow &flow = read<State>(gate->entry)->flow;
    if (!flow.live)
      return success();
    const llvm::BitVector &targets =
        gate->open ? read<Program>(programPoint)->named : gate->targets;
    for (unsigned function : targets.set_bits()) {
      if (point == gate->exit) {
        join(point, read<State>(exitOf(functions[function]))->flow);
        continue;
      }
      SmallVector<Any> arguments;
      for (unsigned n = 0; n < functions[function].getNumArguments(); ++n) {
        Any any = flow.passed[n];
        if (n >= flow.fewest)
          any = sets.join(any, initial(function, n));
        arguments.push_back(any);
      }
      enter(function, flow, arguments);
    }
    return success();
  }
  Block *block = point->getBlock();
  Flow now = read<State>(point)->flow;
  if (now.live)
    for (Operation &op : *block)
      if (!step(&op, now))
        break;
  return success();
}

//===----------------------------------------------------------------------===//
// Facts
//===----------------------------------------------------------------------===//

Attribute Analyzer::fact(Any any) {
  MLIRContext *context = module.getContext();
  if (!any || (any->few.empty() && any->low == z::Least &&
               any->high == z::Most && any->stride == 1))
    return UnitAttr::get(context);
  if (!any->all().empty())
    return z::NumbersAttr::get(context, SmallVector<int32_t>(any->all()));
  return z::RangeAttr::get(context, any->low, any->high, any->stride);
}

void Analyzer::annotate() {
  writing = true;
  Builder builder(module.getContext());
  if (program()->lost) {
    module->setAttr("z.assumes", builder.getArrayAttr({}));
    return;
  }
  used.insert(Legal);
  for (func::FuncOp function : functions)
    for (Block &block : function.getBody()) {
      here = getProgramPointBefore(&block);
      Flow now = get<State>(here)->flow;
      bool live = now.live;
      if (live && options.globals) {
        SmallVector<Attribute> all;
        const llvm::BitVector &named = program()->variables;
        for (unsigned n = FirstGlobal; n < VariableCount; ++n)
          all.push_back(fact(named.test(n) ? now.variables[n].value : nullptr));
        block.front().setAttr("z.globals", builder.getArrayAttr(all));
      }
      for (Operation &op : block) {
        SmallVector<Any> in;
        for (Value operand : op.getOperands())
          in.push_back(live ? at(operand) : nullptr);
        if (!live || llvm::is_contained(in, nullptr)) {
          op.setAttr("z.never", builder.getUnitAttr());
          break;
        }
        reasons.clear();
        origins.clear();
        written.clear();
        live = step(&op, now);
        auto write = [&](StringRef name, ArrayRef<Any> all) {
          SmallVector<Attribute> facts;
          for (Any any : all)
            facts.push_back(fact(any));
          if (!llvm::all_of(facts, llvm::IsaPred<UnitAttr>))
            op.setAttr(name, builder.getArrayAttr(facts));
        };
        if (!isa<arith::ConstantOp>(op)) {
          write("z.in", in);
          SmallVector<Any> out;
          for (Value value : op.getResults())
            out.push_back(get<Known>(value)->any);
          write("z.out", out);
        }
        if (!reasons.empty())
          op.setAttr("z.assumes", builder.getArrayAttr(reasons));
        if (!origins.empty())
          op.setAttr("z.from", builder.getArrayAttr(origins));
        if (!written.empty())
          op.setAttr("z.apart", builder.getArrayAttr(written));
        if (isa<BranchOpInterface>(op))
          break;
      }
    }
  SmallVector<Attribute> all;
  for (StringRef what : used)
    all.push_back(builder.getStringAttr(what));
  module->setAttr("z.assumes", builder.getArrayAttr(all));
}

//===----------------------------------------------------------------------===//
// The pass
//===----------------------------------------------------------------------===//

struct Analyze : PassWrapper<Analyze, OperationPass<ModuleOp>> {
  MLIR_DEFINE_EXPLICIT_INTERNAL_INLINE_TYPE_ID(Analyze)

  Analyze() = default;
  Analyze(const Analyze &other) : PassWrapper(other) {}

  StringRef getArgument() const final { return "z-analyze"; }
  StringRef getDescription() const final {
    return "Find what the values and globals of a story can be";
  }

  /// Write the facts to a module.
  static LogicalResult analyze(ModuleOp module, const Options &options) {
    DataFlowSolver solver;
    solver.load<dataflow::DeadCodeAnalysis>();
    auto *analyzer = solver.load<Analyzer>(module, options);
    if (failed(solver.initializeAndRun(module)))
      return failure();
    analyzer->annotate();
    return success();
  }

  /// Analyze copies without each of the assumptions that were used, and without
  /// all but `FOUND`. They have nothing in common but the context.
  LogicalResult findNeeds(ModuleOp module, ModuleOp plain,
                          const Options &options) {
    struct Copy {
      int8_t bit;
      StringRef name;
      OwningOpRef<ModuleOp> module;
      Options options;
    };
    auto name = [&](StringRef what) {
      return StringAttr::get(&getContext(), what);
    };
    auto usedIn = [](ModuleOp module) {
      return module->getAttrOfType<ArrayAttr>("z.assumes");
    };
    ArrayAttr used = usedIn(module);
    // Then nothing is known.
    if (used.empty())
      return success();
    std::vector<Copy> copies;
    copies.push_back({z::Proven, "ALL", plain.clone(), options});
    llvm::StringSet<> least;
    if (options.assumed.contains(Found))
      least.insert(Found);
    copies.back().options.assumed = least;
    for (auto [place, what] : llvm::enumerate(z::Assumptions)) {
      if (!llvm::is_contained(used, name(what)))
        continue;
      Options others = options;
      others.assumed.erase(what);
      copies.push_back({int8_t(1 << place), what, plain.clone(), others});
    }
    if (failed(failableParallelForEach(&getContext(), copies, [](Copy &copy) {
          return analyze(*copy.module, copy.options);
        })))
      return failure();
    SmallVector<z::Without> runs;
    SmallVector<NamedAttribute> all;
    for (Copy &copy : copies) {
      runs.push_back({copy.bit, *copy.module});
      all.emplace_back(copy.name, usedIn(*copy.module));
    }
    z::writeNeeds(
        module, runs,
        llvm::is_contained(usedIn(*copies.front().module), name(Found)));
    module->setAttr("z.without", DictionaryAttr::get(&getContext(), all));
    return success();
  }

  void runOnOperation() override {
    Options options;
    for (const std::string &name : assumed)
      options.assumed.insert(name);
    options.open.insert(open.begin(), open.end());
    options.globals = globals;
    ModuleOp module = getOperation();
    OwningOpRef<ModuleOp> plain = basis ? module.clone() : ModuleOp();
    if (failed(analyze(module, options)) ||
        (basis && failed(findNeeds(module, *plain, options))))
      signalPassFailure();
  }

  ListOption<std::string> assumed{
      *this, "assume", llvm::cl::desc("The assumptions that facts may rest on"),
      llvm::cl::list_init<std::string>({Tables.str(), Bounds.str(), Named.str(),
                                        Referred.str(), Found.str(),
                                        Interrupt.str()})};
  ListOption<unsigned> open{
      *this, "open",
      llvm::cl::desc("The instructions of which nothing is assumed")};
  Option<bool> globals{*this, "globals",
                       llvm::cl::desc("Write the globals at each block"),
                       llvm::cl::init(false)};
  Option<bool> basis{*this, "basis",
                     llvm::cl::desc("Write which assumptions each fact needs"),
                     llvm::cl::init(false)};
};

} // namespace

void z::registerAnalysis() { PassRegistration<Analyze>(); }
