//===- analyze.cpp - What the values and globals of a story can be --------===//
//
// The analysis of docs/pcode.md. One run of it has
//
//   * the blocks that a run of the story can come to,
//   * for each value, what it can be,
//   * for each version of a global, what it can be, through calls and returns,
//   * for each number of a property, what is written to it anywhere.
//
// All of them only grow. A value grows without an end only where arithmetic is
// in a cycle of the flow of values, so that is where bounds are widened.
//
//===----------------------------------------------------------------------===//

#include "access.h"
#include "any.h"
#include "basis.h"
#include "ends.h"
#include "equal.h"
#include "facts.h"
#include "loops.h"
#include "mlir/Dialect/Arith/IR/Arith.h"
#include "mlir/Dialect/ControlFlow/IR/ControlFlowOps.h"
#include "mlir/IR/Dominance.h"
#include "mlir/IR/Matchers.h"
#include "mlir/IR/Threading.h"
#include "mlir/Interfaces/MemorySlotInterfaces.h"
#include "mlir/Pass/Pass.h"
#include "mlir/Pass/PassManager.h"
#include "mlir/Transforms/Passes.h"
#include "objects.h"
#include "roles.h"
#include "solution.h"
#include "tokens.h"
#include "z.h"
#include "llvm/ADT/BitVector.h"
#include "llvm/ADT/PostOrderIterator.h"
#include "llvm/ADT/SCCIterator.h"
#include "llvm/ADT/ScopeExit.h"
#include "llvm/ADT/StringSet.h"
#include "llvm/ADT/TypeSwitch.h"
#include "llvm/Support/MathExtras.h"
#include "llvm/Support/SaveAndRestore.h"
#include <array>
#include <bitset>
#include <deque>
#include <malloc.h>
#include <map>
#include <numeric>
#include <set>

using namespace mlir;
using z::Any;
using z::Solution;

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
                        Interrupt = "INTERRUPT", Next = "NEXT";

//===----------------------------------------------------------------------===//
// Lattices
//===----------------------------------------------------------------------===//

using Variables = std::bitset<VariableCount>;

/// What a variable can be from one place that sets it to the next. Those of a
/// routine are the SSA form of the variables: its entry, each operation that
/// writes one and each block where some come together have their own.
struct Version {
  uint8_t variable;
  /// Whether it can be as it was when the routine was called.
  bool kept = false;
  /// Whether it waits to be passed on, and whether an operation reads it.
  bool waits = false, isRead = false;
  Any value = nullptr;
  /// What it can be if the routine has written it.
  Any written = nullptr;
  /// The version that a value of the routine is equal to and that this one is
  /// too, but for tests. Null if nothing has come yet, and `other` if there is
  /// none.
  Version *same = nullptr;
  /// Where it goes to.
  SmallVector<const struct Edge *, 0> next;

  Version(unsigned variable) : variable(variable) {}
};
using Versions = std::array<Version *, VariableCount>;

/// Variables that something without a version for them wrote anything to.
struct Loose {
  /// Since the version that holds was made, and since the routine was called.
  Variables held, written;
};

/// A way from one version to another. Those of an operation come from the ones
/// before it, and go to none if it does not make one.
struct Edge {
  enum Kind : uint8_t {
    /// It stays the same, but for the test of a branch.
    Along,
    /// A routine is called with it.
    Into,
    /// It is as `callee`, the version at the end of a routine, leaves it.
    Back,
    /// It is what any routine wrote since the one that caught was called.
    Thrown
  };
  Kind kind;
  /// Which successor of a branch it goes to.
  uint8_t successor;
  Version *from, *to;
  Version *callee = nullptr;
  /// The branch, if its condition can say something of the version.
  Operation *fork = nullptr;
};

/// A state, and the places that are visited again when it changes.
struct Tracked {
  llvm::SmallSetVector<unsigned, 2> readers;
};

/// What a value, the result of a routine or a cell can be.
struct Known : Tracked {
  Any any = nullptr;
  /// What the runs of a loop give for an argument of its header, if they tell
  /// it. It is less than what comes over the edges.
  std::optional<Any> run;
  Any value() const { return run.value_or(any); }
};

using z::Span;

/// The cells of dynamic memory that reached code reads.
struct Cells : Tracked {
  /// The addresses that the cells of a span are read through.
  llvm::MapVector<Span::Key, Any> spans;
  /// The bytes of all.
  llvm::BitVector bytes{MemoryBytes};
  /// All that is written to the cells of a span, as their width has it.
  std::map<Span::Key, Known> written;
};

/// What holds of the whole program.
struct Program : Tracked {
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
  /// The bounds of the constants and operations that it is a copy of.
  std::shared_ptr<std::set<int>> sources = {};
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

  /// The bounds of what an operand is a copy of.
  const std::set<int> &sources(Value value) const {
    return *nodes.find(value.getAsOpaquePointer())->second->sources;
  }

private:
  void findSources();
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
    for (auto [use, def] : z::frameCopies(function.getBody()))
      copy(node(def), node(use));
    bool catches = false;
    function.walk([&](Operation *op) {
      catches |= isa<z::Catch>(op);
      APInt base;
      if (op->getNumResults() == 1 && isNumber(op->getResult(0)) &&
          (isPure(op) || isa<InferIntRangeInterface>(op)))
        if (Any any = resultOf(op); any->low > z::Least || any->high < z::Most)
          node(op->getResult(0))->sources =
              std::make_shared<std::set<int>>(std::set{any->low, any->high});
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
  findSources();
  for (auto &[node, next] : whole)
    node->next = std::move(next);

  // A value that depends on the cycle grows with it, and is no bound of it. A
  // cycle depends on what flows to it and on the values that bound it.
  llvm::DenseMap<Limits *, SmallVector<Node *, 0>> together;
  for (auto &[key, node] : nodes)
    if (node->cycle && !node->cycle->values.empty())
      together[node->cycle].push_back(node.get());
  for (auto &[limits, members] : together)
    for (Value value : limits->values)
      node(value)->next.append(members.begin(), members.end());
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

/// Pass the bounds of constants and operations on to all copies.
void Cycles::findSources() {
  Node all;
  for (auto &[key, node] : nodes)
    all.next.push_back(node.get());
  std::vector<std::vector<Node *>> parts;
  for (auto part = llvm::scc_begin(&all); !part.isAtEnd(); ++part)
    parts.push_back(*part);
  // The parts come after those that they lead to.
  for (const std::vector<Node *> &part : llvm::reverse(parts)) {
    auto whole = std::make_shared<std::set<int>>();
    for (Node *member : part)
      if (member->sources)
        whole->insert(member->sources->begin(), member->sources->end());
    for (Node *member : part) {
      member->sources = whole;
      if (member != &all)
        for (Node *to : member->next) {
          if (!to->sources)
            to->sources = std::make_shared<std::set<int>>();
          if (to->sources != whole)
            to->sources->insert(whole->begin(), whole->end());
        }
    }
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
  bool reverse = false;
};

using z::Test;

/// The property that a value was read from, if it is one.
static z::Prop propertyOf(Value value) {
  return value.getDefiningOp<z::Prop>();
}

/// A test, the tests that it is made of, all that they compare, and the objects
/// whose properties they compare.
static llvm::SmallSetVector<Value, 8> partsOf(Value test,
                                              const z::Equals &equals) {
  llvm::SmallSetVector<Value, 8> parts;
  parts.insert(test);
  for (size_t n = 0; n < parts.size(); ++n)
    if (Operation *op = parts[n].getDefiningOp();
        parts[n].getType().isInteger(1) &&
        isa_and_present<arith::CmpIOp, arith::OrIOp, arith::AndIOp>(op))
      for (Value part : op->getOperands()) {
        parts.insert(part);
        if (z::Prop get = propertyOf(part))
          parts.insert(get.getObject());
        if (auto address = equals.first(part).getDefiningOp<z::Propaddr>()) {
          parts.insert(address.getObject());
          parts.insert(address.getProperty());
        }
      }
  return parts;
}

/// The variables that operations were found to write some value to where the
/// text does not say it.
using Strays = llvm::DenseMap<Operation *, Variables>;

/// A routine or a gate: where it is entered and left, and the versions of the
/// variables there. It has none of those that it does not touch, and at the
/// end none of those that it does not write.
struct Callee {
  /// The place where it is entered. A gate is left at the next one.
  unsigned enters;
  Known result = {};
  /// Arguments of calls where the parameter at this index can be nonzero.
  std::map<unsigned, std::vector<Known>> guarded;
  Versions entry = {}, exit = {};
  /// The globals without a version at the entry that are loose at a call, and
  /// those without one at the end that are written like that.
  Variables looseIn, looseOut;
};
/// Where dispatches enter that can go to the same routines, and where they
/// return to.
struct Gate : Callee {
  /// The routines, or all that are referred to if it is open.
  llvm::BitVector targets;
  bool open = false;
  /// What the arguments can be, and the fewest that are given.
  std::array<Any, MostArguments> passed = {};
  unsigned fewest = MostArguments;
};
/// All that a visit can change but for what follows from the text or the
/// operands alone. So a run can go on more than once from where it is: its
/// parts stay where they are when a copy is put back.
struct State {
  explicit State(const Strays &strays) : strays(strays) {}

  /// Where writes were found that the text does not say.
  Strays strays;
  /// All that is known, but for versions and the results of routines.
  std::vector<Known> values;
  DenseMap<Operation *, Known> incomingSlots;
  std::array<Known, PropertyCount> properties;
  llvm::DenseMap<int, Any> propertyWrites;
  /// Projections of nonzero property lookups in the scope of each lookup.
  std::map<Operation *, std::array<Known, 2>> present;
  Cells cells;
  Program program;
  /// All places that wait for a visit.
  llvm::BitVector waiting;
  /// The blocks that write to ranges, which are visited for that when nothing
  /// else is left.
  llvm::SmallSetVector<unsigned, 0> late;
  /// Possible aliases of globals wait for the effects on table cells.
  llvm::SmallSetVector<unsigned, 0> aliases;
  llvm::DenseSet<Block *> reached;
  /// What was passed on for the first time.
  llvm::DenseSet<std::tuple<const void *, const void *, int>> ways;
  std::deque<Version> versions;
  /// Unversioned reads need the union of every write to the variable.
  DenseMap<unsigned, llvm::SmallSetVector<Any, 2>> deferred;
  std::deque<Edge> edges;
  DenseMap<const Version *, SmallVector<Value, 1>> results;
  DenseMap<const Version *, llvm::SmallSetVector<unsigned, 1>> readers;
  std::vector<Callee> callees;
  std::vector<std::pair<Operation *, Callee *>> callers;
  std::deque<Gate> gates;
  std::map<std::vector<unsigned>, Gate *> gatesByTargets;
  /// What is loose where each block starts.
  std::vector<Loose> looseAt;
  DenseMap<Operation *, SmallVector<Any, 2>> widened;
  /// For each root of a loop the arguments that its runs do not tell.
  DenseMap<Block *, SmallVector<llvm::BitVector, 1>> opens;
  /// The origins of the writes without a known end that went to all cells they
  /// can, until code reads another span.
  llvm::DenseSet<Any> spread;

  /// What the operations on tables go to, as far as it is found.
  llvm::MapVector<Operation *, z::Access> accesses;

  /// Whether the same is known. What waits for it and what was passed on can
  /// differ.
  bool knows(const State &other) const;
};

/// The parts of the solve that depend on SSA and control flow alone.
struct Structure {
  Structure(ModuleOp module, AnalysisManager &manager)
      : dominance(manager.getAnalysis<DominanceInfo>()) {
    equals.memory.summarize(module, dominance);
    for (auto function : module.getOps<func::FuncOp>()) {
      equals.add(function.getBody(), dominance);
      for (Block &block : function.getBody())
        if (z::Loop loop(&block, dominance); loop)
          loops.try_emplace(&block, std::move(loop));
    }
  }

  DominanceInfo &dominance;
  z::Equals equals;
  DenseMap<Block *, z::Loop> loops;
};

class Analyzer : State {
public:
  /// Those of `strays` have versions from the start, and others are added.
  /// `limits` has the ends of tables from a completed run.
  Analyzer(ModuleOp module, const Options &options, const Strays &strays,
           const z::Ends *limits, const Structure &structure);

  /// Find all that holds.
  LogicalResult solve();
  /// Go on from a completed run with these assumptions alone, which are some of
  /// those that it had. All that it came to is visited again, so what it found
  /// stays only where it holds without the others too.
  void goOn(const llvm::StringSet<> &assumed);
  /// Whether one more visit of all that the run came to finds nothing new, with
  /// each effect as if it were the first time.
  bool isClosed();
  const State &state() const { return *this; }
  unsigned visits = 0;
  void restore(const State &state) { State::operator=(state); }

  /// Whether something can run that the text does not have.
  bool isLost() const { return program.lost; }
  /// Tell what was found of each operation, with the ends of tables. `act`
  /// returns whether it has to see the rest of a block that no run goes on in.
  void tell(const z::Ends &tables,
            function_ref<bool(Operation &, const z::Facts &)> act);
  /// Preserve final facts for dependent analyses.
  void startup(Solution &solution);
  void collect(const z::Ends &tables, Solution &solution);
  /// The assumptions of what was told.
  ArrayAttr assumptions();
  const Strays &found() const { return strays; }
  /// Where the tables end that reached code goes to.
  z::Ends ends();
  /// The dispatches that a run comes to whose routines are not known, or are.
  SmallVector<Operation *> dispatches(bool open);

private:
  LogicalResult initialize();
  /// Visit all that waits, and what that changes.
  void run();
  void visitAll(function_ref<void(unsigned)> act);
  /// Visit a block, or where a gate is entered or left.
  void visit(unsigned place);
  void again(unsigned place) { waiting.set(place); }

  // States and those who read them.
  Known &stateOf(Value value) { return values[index.lookup(value)]; }
  template <typename StateT> const StateT &read(StateT &state) {
    if (!writing)
      state.readers.insert(here);
    return state;
  }
  void change(const Tracked &state, bool changed) {
    if (!writing && changed)
      llvm::for_each(state.readers, [&](unsigned place) { again(place); });
  }
  void give(Known &known, Any any) {
    Any both = sets.join(known.any, any);
    bool changed = both != known.any;
    known.any = both;
    change(known, changed);
  }
  void give(Value value, Any any) { give(stateOf(value), any); }

  // Values.
  Any anyOf(Type type) { return type.isInteger(1) ? sets.truth : sets.all; }
  Any at(Value value) { return tested(read(stateOf(value)).value(), value); }
  Any tested(Any any, Value value);
  Any limit(Any any, Value value, Value test, bool holds);
  Any compared(Any any, arith::CmpIPredicate how, Any other);
  void writeProperty(const z::Objects::Cell &cell, Any value);
  Any withProperty(Any any, z::Prop get, arith::CmpIPredicate how, Any other);
  /// The first of the values that are equal to this one.
  Value first(Value value) const { return equals.first(value); }
  /// Whether a test says something of a value.
  bool isAbout(Value test, Value value) const {
    return llvm::any_of(partsOf(test, equals), [&](Value part) {
      return first(part) == first(value);
    });
  }
  ArrayRef<Test> testsOf(Block *block, Value value);
  Any compute(Operation *op, ArrayRef<Any> operands, bool grows = true);
  Any numbersOf(Operation *op, ArrayRef<Any> operands, bool grows);
  void widen(Operation *op, MutableArrayRef<Any> in);
  Any computeRange(Operation *op, ArrayRef<Any> operands);
  void runLoop(Block *block);

  // Operations. They return whether the run goes on after them.
  bool step(Operation *op);
  bool act(Operation *op);
  Gate *gateTo(ArrayRef<unsigned> targets);
  Gate *makeGate();
  using Cases = SmallVector<std::pair<unsigned, Any>>;
  Cases byRecord(Value address, Value argument, ArrayRef<unsigned> targets);
  bool call(Operation *op, std::optional<unsigned> target, Gate *gate,
            ArrayRef<Value> arguments, unsigned given, bool nothing,
            ArrayRef<std::pair<unsigned, Any>> cases = {});
  void enter(unsigned function, ArrayRef<Any> arguments,
             Operation *caller = nullptr);
  bool dispatch(Operation *op, Value address, ValueRange arguments);
  void branch(BranchOpInterface op);
  void reach(Block *block);

  // Versions.
  void findEffects();
  std::pair<Variables, Variables> effectsOf(Operation *op);
  void makeVersions(func::FuncOp function);
  void walkVersions(unsigned function,
                    function_ref<void(Block *, Versions &)> act);
  Version *make(unsigned variable) { return &versions.emplace_back(variable); }
  void join(Version *version, Any value, Any written, bool kept,
            Version *same = nullptr);
  void flow(const Edge &edge);
  void loosen(Version *version) { join(version, sets.all, sets.all, false); }
  template <typename RangeT> Variables loosen(RangeT &&edges, Variables which);
  /// Add to the globals that are loose somewhere.
  bool grow(Variables &all, const Variables &more) {
    return !writing && std::exchange(all, all | more) != (all | more);
  }
  void connect(const Edge &edge) { follow(edges.emplace_back(edge)); }
  void follow(const Edge &edge);
  void settle();
  void pass(Operation &op, Versions &now);
  void eachStart(unsigned function,
                 function_ref<void(Block &, const Versions &)> act);
  void finish();
  Any limited(Any any, const Version *version, Value test, bool holds);

  /// Whether this is the first time that an operation leads somewhere.
  bool isFirst(const void *from, const void *to, bool back = false) {
    return !writing && ways.insert({from, to, int(back)}).second;
  }
  Any look(Version *version) {
    if (!writing) {
      readers[version].insert(here);
      version->isRead = true;
    }
    return version->value;
  }
  /// What an operation reads from a variable. If the text does not say that it
  /// does, that is all that the variable ever is.
  Any valueOf(Operation *op, unsigned variable) {
    for (const Edge &link : links[op])
      if (link.from->variable == variable)
        return loose.held[variable]
                   ? sets.all
                   : sets.join(look(link.from), look(stray[variable]));
    Version *all = ever[variable];
    if (auto it = deferred.find(variable); it != deferred.end()) {
      SmallVector<Any> values(it->second.begin(), it->second.end());
      while (values.size() > 1) {
        size_t n = 0;
        for (size_t i = 0; i < values.size(); i += 2)
          values[n++] = i + 1 < values.size()
                            ? sets.join(values[i], values[i + 1])
                            : values[i];
        values.resize(n);
      }
      if (writing)
        return sets.join(all->value, values.front());
      join(all, values.front(), values.front(), false);
      deferred.erase(it);
    }
    return look(all);
  }
  /// Write to a variable, for sure or not. If the operation has no version for
  /// that, the variable is loose if it can be anything. Else all that read it
  /// can read the value.
  void assign(Operation *op, unsigned variable, Any value, bool sure = false) {
    blockGlobal(variable);
    Version *to = nullptr;
    for (const Edge &link : links[op])
      if (link.to && link.to->variable == variable)
        to = link.to;
    if (!to && value == sets.all) {
      loose.held.set(variable);
      loose.written.set(variable);
      return join(ever[variable], value, value, false);
    }
    if (!to && !writing)
      strays[op].set(variable);
    if (to && sure)
      replaced = to;
    join(to ? to : stray[variable], value, value, false);
    if (!writing && !ever[variable]->isRead)
      deferred[variable].insert(value);
    else
      join(ever[variable], value, value, false);
  }
  void system(z::Sys op);
  Any scan(z::Scan op, Any key, Any table, Any count, Any form);
  Any load(Operation *op, unsigned which, Any base, Any index, int width);
  /// Write a value to some cells. One that is written for sure has nothing else
  /// after that, unless the operation may not write.
  void store(Operation *op, unsigned which, Any base, Any index, int width,
             Any value, bool sure = true);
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
  bool hasCells(const Span &span) const;
  Any table(Operation *op, const Span &span, Any from);
  void write(const Span &span, Any value,
             const llvm::BitVector *allowed = nullptr);
  void writeFrom(Operation *op, Any from,
                 ArrayRef<std::pair<Span, Any>> fields = {});
  /// Whether to leave a write for later. An index that grows without an end is
  /// a range before that, a base can be near a watched place on its way, and
  /// what is written stays. So such writes wait until nothing else is left to
  /// visit.
  bool defer() {
    if (settled || writing)
      return false;
    late.insert(here);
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
  std::optional<Inside> inTables(Operation *op, Any base, Any index, int width);
  bool isWatchedAt(int address);
  Any content(Operation *op, const Span &span, Any from);
  void loseTables() { set(&Program::tableless); }
  z::Dictionaries dictionaries;
  int fillText(Operation *op, Any base);
  void fillTokens(Operation *op, Any base, Any dictionary, bool keep,
                  int letters);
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
  bool areKnown(Operation *op, Any numbers);
  Any property(Operation *op, Any objects, Any numbers);
  Any update(z::Setprop store, Any value);
  Any fixedWords(Any base, int index, int width);
  DenseMap<Operation *, unsigned> guards;
  void refer(const llvm::BitVector &targets);
  /// Write some bytes from an address on.
  void fill(Operation *op, unsigned which, Any base, int size) {
    if (size > 0)
      store(op, which, base, sets.range(0, size - 1, 1), 1, sets.all);
  }
  /// Other code can run, which sets the globals.
  void clobber(Operation *op) {
    for (unsigned global = FirstGlobal; global < VariableCount; ++global)
      assign(op, global, sets.all);
  }
  /// Something writes anywhere.
  void forget(Operation *op) {
    unknownMemory(true);
    clobber(op);
    set(&Program::shapeless);
    loseTables();
  }
  void set(bool Program::*what) {
    change(program, !std::exchange(program.*what, true));
  }

  /// Whether the run may assume this of an operation. A fact that rests on it
  /// says so.
  bool assume(Operation *op, StringRef what);
  bool mayAssume(Operation *op, StringRef what) const;
  bool isOpen(Operation *op) const;
  bool stays(Operation *op, Any from, z::EndKind why);
  bool excludesFlags(Operation *op, Any base);
  Any legal(Any operand, int scale, int low, int high, int last);
  Any afterStores(Operation *op, Value value, Any any);
  void project(Operation *op, Any &base, Any &index, ArrayRef<z::End> tables);
  Any afterLoads(Operation *op, Value value, Any any);
  ArrayRef<z::End> endsOf(const z::Ends *ends, Operation *op, Any base);

  // Addresses.
  std::optional<Span> span(Any base, Any index, int width);
  Any inFile(const Span &span);
  /// Whether nothing can write there.
  bool isFixed(const Span &span) const {
    return span.low >= dynamicEnd && span.last() < staticEnd;
  }
  Any initial(unsigned function, unsigned local);
  std::optional<unsigned> globalOf(Operation *op);
  Any resultOf(Operation *op);
  int byteAt(int address) const { return uint8_t(bytes[address]); }
  int wordAt(int address) const {
    return int16_t(byteAt(address) << 8 | byteAt(address + 1));
  }

  Attribute fact(Any any);

  ModuleOp module;
  Options options;
  const z::Ends *limits;
  z::Sets sets;
  std::optional<z::Objects> objects;
  DominanceInfo &dominance;
  std::unique_ptr<Cycles> cycles;
  /// A store uses the field values at its dominating load. The partition
  /// can grow even when the union of all the fields stays the same.
  struct Partition : Tracked {
    SmallVector<std::pair<Any, Any>, 0> parts;
  };
  DenseMap<Operation *, Operation *> copies;
  Any forwarded(const z::MemoryFlow::Sources &sources) {
    Any made = nullptr;
    if (sources.pullIndex)
      made = sets.meet(sets.of({z::Least, 0}),
                       read(stateOf(sources.pullIndex)).value());
    for (Value source : sources.values)
      made = sets.join(made,
                       sets.low(read(stateOf(source)).value(), sources.width));
    return made;
  }
  DenseMap<Operation *, Partition> fields;
  const z::Equals &equals;
  const DenseMap<Block *, z::Loop> &loops;

  int version = 5, dynamicEnd = 0, staticEnd = 0, globals = 0;
  /// Where the globals end that the text names by constant numbers.
  int lastGlobal = 0;
  std::vector<char> bytes;
  SmallVector<func::FuncOp> functions;
  DenseMap<Operation *, unsigned> numbers;
  DenseMap<StringAttr, unsigned> names;
  DenseMap<int, unsigned> packed;
  /// All that a dispatch can go to.
  llvm::BitVector routines;
  SmallVector<unsigned> catching;

  /// The number of each value among them.
  DenseMap<Value, unsigned> index;

  /// The blocks in the order of visits: callees before callers, and what a
  /// block goes to after it. So most of what a block takes has come when it is
  /// visited. Each has its number as its place, and those of the gates follow.
  std::vector<Block *> blocks;
  DenseMap<Block *, unsigned> order;
  /// The place that is visited.
  unsigned here = 0;
  std::deque<Version *> grown;
  DenseMap<Operation *, SmallVector<Edge, 0>> links;
  /// What each routine touches and writes with all that it can call, and the
  /// same of all that a dispatch can go to.
  std::vector<std::pair<Variables, Variables>> effects;
  std::pair<Variables, Variables> dispatched;
  /// The versions that are equal to a value of the routine.
  DenseMap<Value, SmallVector<Version *, 1>> equal;
  /// What is loose at the visited operation.
  Loose loose;
  /// What is written where the text does not say that it is, and all that a
  /// variable ever is.
  Versions stray, ever;
  Version other{0};
  /// The version that the visited operation surely gives a new value.
  const Version *replaced = nullptr;
  std::array<Any, VariableCount> atStart = {};
  /// The versions of blocks where some come together.
  DenseMap<Block *, SmallVector<Version *, 0>> merges;
  Gate *openGate;
  bool settled = false;
  bool resolvingAliases = false;
  bool solving = false;
  llvm::MapVector<Operation *, unsigned> pending;

  DenseMap<std::pair<Block *, Value>, SmallVector<Test, 1>> tests;
  /// An operation by its name, its predicate and the type of its operands.
  using Kind = std::tuple<void *, int, Type>;
  DenseMap<std::tuple<Kind, int, Any, Any>, Any> computed;
  /// The objects of a set whose property with a number passes a comparison, for
  /// what is written to it.
  DenseMap<std::tuple<Any, int, int, Any, Any>, Any> passing;
  /// An operation of each kind, whose operands are arguments of the block.
  DenseMap<Kind, Operation *> models;
  Block scratch;
  DenseMap<Span::Key, Any> loaded;
  DenseMap<Span::Key, std::optional<Content>> contents;
  /// The bytes of globals that the text names by their numbers.
  llvm::BitVector named{MemoryBytes};
  bool writing = false;
  z::Accesses *record = nullptr;
  void observe(Operation *op, const Span &where) {
    if (!record)
      return;
    if (where.width == 2 && isa<z::Loadw, z::Prop, z::Get>(op))
      record->words.emplace_back(op, where);
    else
      where.mark(record->blocked);
  }
  void blockGlobal(unsigned variable) {
    if (record && variable >= FirstGlobal) {
      unsigned at = globals + 2 * (variable - FirstGlobal);
      if (at + 2 <= MemoryBytes)
        record->blocked.set(at, at + 2);
    }
  }
  void unknownMemory(bool write) {
    if (record)
      record->blocked.set(0, write ? dynamicEnd : MemoryBytes);
  }
  DenseMap<Any, Attribute> facts;
  llvm::SmallSetVector<StringRef, 8> used;
  /// What is told of an operation.
  z::Facts told;
  SmallVector<Attribute> reasons;
  /// For `z.from`, `z.apart` and `z.ends`.
  SmallVector<Attribute> origins, written, within;
};

Analyzer::Analyzer(ModuleOp module, const Options &options,
                   const Strays &strays, const z::Ends *limits,
                   const Structure &structure)
    : State(strays), module(module), options(options), limits(limits),
      dominance(structure.dominance), equals(structure.equals),
      loops(structure.loops) {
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
  lastGlobal = globals = uint16_t(wordAt(0x0c));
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
    if (to - from == 1)
      lastGlobal = std::max(lastGlobal, globals + 2 * (to - int(FirstGlobal)));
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
  if (limits)
    for (int root : limits->records)
      addresses.insert(int16_t(root));
  sets.setAddresses(std::move(addresses));
}

LogicalResult Analyzer::solve() {
  if (failed(initialize()))
    return failure();
  run();
  return success();
}

void Analyzer::run() {
  llvm::SaveAndRestore active(solving, true);
  // In sweeps, so that a visit takes in what all that waited before it found.
  auto start = [&] { return options.reverse ? int(waiting.size()) : -1; };
  int place = start();
  while (!isLost()) {
    place =
        options.reverse ? waiting.find_prev(place) : waiting.find_next(place);
    if (place >= 0) {
      waiting.reset(place);
      visit(place);
      continue;
    }
    place = start();
    if (waiting.any())
      continue;
    // Widen from a common snapshot after acyclic propagation has settled.
    if (!pending.empty()) {
      SmallVector<std::pair<Value, Any>> next;
      for (auto [op, block] : pending) {
        here = block;
        SmallVector<Any, 2> in;
        for (Value operand : op->getOperands())
          in.push_back(afterLoads(op, operand, at(operand)));
        next.emplace_back(op->getResult(0), compute(op, in));
      }
      pending.clear();
      for (auto [value, any] : next)
        give(value, any);
      if (waiting.any())
        continue;
    }
    if (late.empty() && aliases.empty())
      break;
    llvm::SaveAndRestore all(settled, true);
    llvm::SaveAndRestore last(resolvingAliases, late.empty());
    auto writes = (resolvingAliases ? aliases : late).takeVector();
    llvm::sort(writes);
    llvm::for_each(writes, [&](unsigned place) { visit(place); });
  }
}

/// Go to the blocks that a run comes to and the gates that it enters.
void Analyzer::visitAll(function_ref<void(unsigned)> act) {
  for (unsigned place = 0; place < blocks.size(); ++place)
    if (reached.contains(blocks[place]))
      act(place);
  for (size_t n = 0; n < gates.size(); ++n)
    if (Gate &gate = gates[n]; ways.contains({&gate, nullptr, 0}))
      act(gate.enters), act(gate.enters + 1);
}

void Analyzer::goOn(const llvm::StringSet<> &assumed) {
  options.assumed = assumed;
  writing = false;
  used.clear();
  visitAll([&](unsigned place) { again(place); });
  run();
}

bool Analyzer::isClosed() {
  if (isLost())
    return true;
  State before = state();
  SmallVector<unsigned> places;
  visitAll([&](unsigned place) { places.push_back(place); });
  ways.clear();
  llvm::SaveAndRestore all(settled, true);
  for (unsigned place : places) {
    spread.clear();
    visit(place);
  }
  bool closed = knows(before);
  restore(before);
  return closed;
}

bool State::knows(const State &other) const {
  auto same = [](const Known &a, const Known &b) {
    return a.any == b.any && a.run == b.run;
  };
  auto sameWritten = [&](const auto &a, const auto &b) {
    return a.first == b.first && same(a.second, b.second);
  };
  auto sameVersion = [](const Version &a, const Version &b) {
    return a.value == b.value && a.written == b.written && a.kept == b.kept &&
           a.same == b.same;
  };
  auto sameLoose = [](const Loose &a, const Loose &b) {
    return a.held == b.held && a.written == b.written;
  };
  auto sameEnd = [&](const Callee &a, const Callee &b) {
    for (auto &[guard, arguments] : a.guarded)
      if (!llvm::equal(arguments, b.guarded.at(guard), same))
        return false;
    return same(a.result, b.result) && a.looseIn == b.looseIn &&
           a.looseOut == b.looseOut;
  };
  auto sameGate = [&](const Gate &a, const Gate &b) {
    return sameEnd(a, b) && a.passed == b.passed && a.fewest == b.fewest;
  };
  auto flags = [](const Program &all) {
    return std::tie(all.named, all.variables, all.properties, all.shaped,
                    all.shapeless, all.tableless, all.printsToMemory, all.lost);
  };
  return llvm::equal(values, other.values, same) &&
         incomingSlots.size() == other.incomingSlots.size() &&
         llvm::all_of(incomingSlots,
                      [&](const auto &slot) {
                        auto it = other.incomingSlots.find(slot.first);
                        return it != other.incomingSlots.end() &&
                               same(slot.second, it->second);
                      }) &&
         llvm::equal(properties, other.properties, same) &&
         propertyWrites == other.propertyWrites &&
         llvm::equal(present, other.present,
                     [&](const auto &a, const auto &b) {
                       return a.first == b.first &&
                              llvm::equal(a.second, b.second, same);
                     }) &&
         llvm::equal(cells.spans, other.cells.spans) &&
         llvm::equal(cells.written, other.cells.written, sameWritten) &&
         flags(program) == flags(other.program) && strays == other.strays &&
         llvm::equal(versions, other.versions, sameVersion) &&
         reached == other.reached &&
         llvm::equal(callees, other.callees, sameEnd) &&
         llvm::equal(gates, other.gates, sameGate) &&
         llvm::equal(looseAt, other.looseAt, sameLoose);
}

LogicalResult Analyzer::initialize() {
  if (functions.empty())
    return module.emitError("the analysis needs a module with functions");
  cycles = std::make_unique<Cycles>(
      module, [&](Operation *op) { return globalOf(op); },
      [&](Operation *op) { return resultOf(op); });

  routines.resize(functions.size());
  for (auto [number, routine] : packed)
    routines.set(routine);
  program.named.resize(functions.size());
  // The words before all routines are data, but for those that have a part of
  // something else of an object.
  int data = staticEnd;
  for (func::FuncOp function : functions)
    if (auto address = function->getAttrOfType<IntegerAttr>("z.address"))
      data = std::min(data, int(address.getInt()));
  for (int address = 0; address + 1 < data; ++address)
    if (auto found = packed.find(wordAt(address));
        found != packed.end() &&
        !(*objects && objects->isOther(address, address + 1)))
      program.named.set(found->second);

  auto add = [&](Value value) { index.try_emplace(value, index.size()); };
  for (func::FuncOp function : functions)
    function.walk([&](Block *block) {
      llvm::for_each(block->getArguments(), add);
      for (Operation &op : *block) {
        llvm::for_each(op.getResults(), add);
        if (!isa<z::Storeb, z::Storew>(op))
          continue;
        Operation *source = first(op.getOperand(0)).getDefiningOp();
        if (source && dominance.properlyDominates(source, &op) &&
            (isa<z::Storeb>(op) ? isa<z::Loadb>(source)
                                : isa<z::Loadw>(source)) &&
            first(source->getOperand(1)) == first(op.getOperand(2))) {
          copies[&op] = source;
          fields.try_emplace(source);
        }
      }
    });
  values.resize(index.size());
  for (const auto &[block, loop] : loops)
    opens[block].assign(loop.roots().size(),
                        llvm::BitVector(block->getNumArguments()));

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
    for (Block *block : llvm::ReversePostOrderTraversal<Block *>(
             &function.getBody().front())) {
      order[block] = blocks.size();
      blocks.push_back(block);
    }
  };
  for (unsigned number = 0; number < functions.size(); ++number)
    sort(number);
  waiting.resize(blocks.size());
  looseAt.resize(blocks.size());
  findEffects();
  module.walk([&](z::Setprop store) {
    if (BlockArgument arg = z::guardOf(store, bytes)) {
      auto fn = store->getParentOfType<func::FuncOp>();
      guards[store] = arg.getArgNumber();
      callees[numbers[fn]].guarded[arg.getArgNumber()].resize(
          fn.getNumArguments());
    }
  });
  openGate = makeGate();
  openGate->open = true;
  for (func::FuncOp function : functions)
    makeVersions(function);

  auto entry = module->getAttrOfType<FlatSymbolRefAttr>("z.entry");
  unsigned first = entry ? names.lookup(entry.getAttr()) : 0;
  for (unsigned global = FirstGlobal; global < VariableCount; ++global) {
    int address = (globals + 2 * (global - FirstGlobal)) & UINT16_MAX;
    // The interpreter writes to the header (S 11).
    bool known = address >= 64 && address + 1 < staticEnd;
    Any value = known ? sets.of(wordAt(address)) : sets.all;
    join(ever[global], value, nullptr, true);
    if (Version *version = callees[first].entry[global])
      join(version, value, nullptr, true);
    atStart[global] = value;
  }
  SmallVector<Any> locals;
  for (unsigned n = 0; n < functions[first].getNumArguments(); ++n)
    locals.push_back(initial(first, n));
  enter(first, locals);
  settle();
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
  if (APInt number; matchPattern(op, m_ConstantInt(&number)))
    return sets.of(number.getSExtValue());
  SmallVector<Any, 2> in;
  for (Value operand : op->getOperands()) {
    APInt number;
    in.push_back(matchPattern(operand, m_ConstantInt(&number))
                     ? sets.of(number.getSExtValue())
                     : anyOf(operand.getType()));
  }
  return computeRange(op, in);
}

bool Analyzer::isOpen(Operation *op) const {
  auto place = dyn_cast<FileLineColLoc>(op->getLoc());
  return options.open.contains(place ? place.getLine() : 0);
}

bool Analyzer::mayAssume(Operation *op, StringRef what) const {
  return options.assumed.contains(what) && !isOpen(op);
}

bool Analyzer::assume(Operation *op, StringRef what) {
  if (!mayAssume(op, what))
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

/// What the tests that hold in the visited block leave of a value.
Any Analyzer::tested(Any any, Value value) {
  for (auto [test, holds] : testsOf(blocks[here], value))
    any = limit(any, value, test, holds);
  return any;
}

/// The tests of a value, or of one that is equal to it, on the edges that all
/// paths to a block take.
ArrayRef<Test> Analyzer::testsOf(Block *block, Value value) {
  value = first(value);
  if (value.getDefiningOp<arith::ConstantOp>())
    return {};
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
        isAbout(fork.getCondition(), value))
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

/// The objects whose property can pass a test.
Any Analyzer::withProperty(Any any, z::Prop get, arith::CmpIPredicate how,
                           Any other) {
  Any numbers = read(stateOf(get.getProperty())).value();
  if (!any || !other || !numbers)
    return nullptr;
  if (!areKnown(get, numbers))
    return any;
  Any made = nullptr;
  for (int number : numbers->few) {
    Any written = read(properties[number]).any;
    Any &pass = passing[{any, number, int(how), other, written}];
    if (!pass)
      pass = objects->where(sets, any, number, written, [&](Any can) {
        return compared(can, how, other) != nullptr;
      });
    made = sets.join(made, pass);
  }
  return made;
}

/// What is left of a value if a test holds or not.
Any Analyzer::limit(Any any, Value value, Value test, bool holds) {
  if (first(test) == first(value))
    return any ? sets.meet(any, sets.of(holds)) : nullptr;
  Operation *op = test.getDefiningOp();
  if (auto compare = dyn_cast_if_present<arith::CmpIOp>(op)) {
    auto how = compare.getPredicate();
    if (!holds)
      how = arith::invertPredicate(how);
    Value lhs = compare.getLhs(), rhs = compare.getRhs();
    for (auto [part, how, by] :
         {std::tuple(lhs, how, rhs), std::tuple(rhs, swapped(how), lhs)}) {
      Any other = read(stateOf(by)).value();
      if (first(part) == first(value))
        any = compared(any, how, other);
      if (z::Prop get = propertyOf(part);
          get && first(get.getObject()) == first(value))
        any = withProperty(any, get, how, other);
      if (auto address = first(part).getDefiningOp<z::Propaddr>();
          address && any && other && !compared(sets.of(0), how, other) &&
          *objects && !read(program).shapeless && mayAssume(address, Tables)) {
        for (unsigned i : {0u, 1u})
          if (first(value) == first(address->getOperand(i)))
            any = sets.meet(any, read(present[address][i]).any);
      }
    }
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
  SmallVector<int> tests;
  auto bound = [&](int number) {
    for (int near : {-1, 0, 1})
      tests.push_back(std::clamp(number + near, z::Least, z::Most));
  };
  for (unsigned n = 0; n < in.size(); ++n) {
    if (before[n] && sets.join(before[n], in[n]) != before[n] &&
        tests.empty()) {
      const Limits *all = cycles->limits(op->getResult(0));
      llvm::for_each(all->numbers, bound);
      for (Value value : all->values)
        if (Any any = stateOf(value).value())
          bound(any->low), bound(any->high);
    }
    SmallVector<int> limits(tests);
    const std::set<int> &sources = cycles->sources(op->getOperand(n));
    limits.append(sources.begin(), sources.end());
    llvm::sort(limits);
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
    // A loop summary already bounds the recurrence across all iterations.
    if (stateOf(op->getOperand(n)).run)
      before[n] = in[n];
    else
      before[n] = sets.widen(before[n], in[n], limits, down, up);
  }
  // The tests that hold here still do after that.
  for (unsigned n = 0; n < in.size(); ++n)
    in[n] = tested(before[n], op->getOperand(n));
}

/// The result of arithmetic, which is computed from the addresses that are
/// added to or masked. All else gives counts and offsets.
Any Analyzer::compute(Operation *op, ArrayRef<Any> operands, bool grows) {
  Any made = numbersOf(op, operands, grows), from = nullptr;
  if (!made)
    return made;
  if (isa<arith::AddIOp, arith::AndIOp, arith::OrIOp>(op))
    from = sets.joinFrom(operands[0]->from, operands[1]->from);
  else if (isa<arith::SubIOp>(op))
    from = operands[0]->from;
  return sets.with(made, from);
}

/// The numbers of a result. Operands that grow in a cycle are widened, but not
/// those of one turn.
Any Analyzer::numbersOf(Operation *op, ArrayRef<Any> operands, bool grows) {
  SmallVector<Any, 2> in(operands);
  if (llvm::is_contained(in, nullptr))
    return nullptr;
  if (grows && cycles->limits(op->getResult(0)))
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
  // Wrapping subtracts a multiple of 2^16 from every result.
  auto exact = [&](int64_t low, int64_t high, int stride) {
    if (low >= z::Least && high <= z::Most)
      return sets.range(low, high, stride);
    int step = std::gcd(stride, MemoryBytes);
    return sets.range(z::Least + uint16_t(low - z::Least) % step, z::Most,
                      step);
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
// Loops
//===----------------------------------------------------------------------===//

/// Run the loop that starts with a block, if there is one. An argument that the
/// runs tell is that, and any other is what comes over the edges.
void Analyzer::runLoop(Block *block) {
  auto found = loops.find(block);
  if (found == loops.end())
    return;
  const z::Loop &loop = found->second;
  // Only memory that cannot change is read for one of the runs.
  auto compute = [&](Operation *op, ArrayRef<Any> in) -> Any {
    if (!isa<z::Loadb, z::Loadw>(op))
      return this->compute(op, in, false);
    int width = isa<z::Loadw>(op) ? 2 : 1;
    int at = uint16_t(in[0]->low + width * in[1]->low);
    Span span{at, at, 0, width};
    bool one = in[0]->low == in[0]->high && in[1]->low == in[1]->high;
    return one && isFixed(span) ? inFile(span) : nullptr;
  };
  auto known = [&](Value value) { return read(stateOf(value)).value(); };
  SmallVector<std::optional<Any>> told(block->getNumArguments());
  for (auto [root, open] : llvm::zip(loop.roots(), opens[block])) {
    if (open.all())
      continue;
    auto tuples = loop.run(root, sets, {known, compute}, open);
    for (auto [n, any] : llvm::enumerate(told)) {
      if (any || open.test(n))
        continue;
      for (const z::Loop::Tuple &tuple : tuples)
        if (int at = uint16_t(tuple[n]->low); isFixed({at, at, 0, 1}))
          sets.addAddress(tuple[n]->low);
      any = nullptr;
      for (const z::Loop::Tuple &tuple : tuples)
        any = sets.join(*any, tuple[n]);
    }
  }
  if (auto records = loop.records(sets, {known, compute});
      records && !told[records->first])
    told[records->first] = records->second;
  loop.countdown(sets, {known, compute}, told);
  if (limits)
    loop.cursors(
        sets, {known, compute},
        [&](Operation *op, Any base) { return excludesFlags(op, base); }, told);
  for (auto [argument, any] : llvm::zip(block->getArguments(), told)) {
    Known &state = stateOf(argument);
    Any before = state.value(), run = state.run.value_or(nullptr);
    if (any)
      state.run = sets.join(run, *any);
    else
      state.any = sets.join(state.any, run), state.run.reset();
    change(state, state.value() != before);
  }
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

/// All pairs of numbers, where a set whose numbers are not known stays whole.
template <typename Do> static void each(z::Sets &sets, Any a, Any b, Do &&act) {
  auto parts = [&](Any any) {
    SmallVector<Any> made;
    for (int number : any->all())
      made.push_back(sets.of(number));
    return made.empty() ? SmallVector<Any>{any} : made;
  };
  SmallVector<Any> second = parts(b);
  for (Any m : parts(a))
    for (Any n : second)
      act(m, n);
}

/// Whether an operation is assumed to stay in a table with such an end, or in
/// the data of a property.
bool Analyzer::stays(Operation *op, Any from, z::EndKind why) {
  return (why != z::EndKind::Format || assume(op, Tables)) &&
         assume(op, from->low >= z::DataOf ? Bounds : Next);
}

/// The table that has an address, or null.
static const z::End *tableOf(ArrayRef<z::End> tables, int address) {
  auto *found = llvm::find_if(tables, [&](const z::End &table) {
    return table.start <= address && address < table.end;
  });
  return found == tables.end() ? nullptr : found;
}

/// The tables with an end that an access goes to. The run that found them can
/// have known less of where the base comes from. If it comes from another
/// address too, they do not say where the access stays.
ArrayRef<z::End> Analyzer::endsOf(const z::Ends *ends, Operation *op,
                                  Any base) {
  Any from = base->from;
  if (!ends || !from || from == sets.anywhere || z::canBeHeader(base))
    return {};
  ArrayRef<z::End> tables = ends->of(op);
  bool all = llvm::all_of(from->few, [&](int address) {
    return address >= z::DataOf || tableOf(tables, uint16_t(address));
  });
  return all ? tables : ArrayRef<z::End>();
}

/// Project 0 <= (scale * operand + displacement) mod 65536 <= last.
/// Each multiple of the address space lifts one copy of the legal interval.
Any Analyzer::legal(Any operand, int scale, int low, int high, int last) {
  if (!operand->all().empty() || last < 0 || last >= MemoryBytes - 1)
    return operand;
  Any allowed = nullptr;
  int start =
      llvm::divideCeilSigned(scale * operand->low + low - last, MemoryBytes);
  int end = llvm::divideFloorSigned(scale * operand->high + high, MemoryBytes);
  for (int wrap = start; wrap <= end; ++wrap) {
    int by = wrap * MemoryBytes;
    int first = llvm::divideCeilSigned(by - high, scale);
    int limit = llvm::divideFloorSigned(by + last - low, scale);
    allowed = sets.join(allowed, sets.clamp(operand, first, limit));
  }
  return allowed ? allowed : operand;
}

/// Invert the guarded effective address in the 16-bit address ring. Word
/// indices differing by half the address space have the same image.
void Analyzer::project(Operation *op, Any &base, Any &index,
                       ArrayRef<z::End> tables) {
  int width = isa<z::Loadw, z::Storew>(op) ? 2 : 1;
  int last = (isa<z::Storeb, z::Storew>(op) ? dynamicEnd : staticEnd) - width;
  bool findBase = base->all().empty();
  if (tables.empty() || findBase == index->all().empty() ||
      !llvm::all_of(tables, [&](const auto &end) {
        return stays(op, base->from, end.why);
      })) {
    base = legal(base, 1, width * index->low, width * index->high, last);
    index = legal(index, width, base->low, base->high, last);
    return;
  }
  llvm::BitVector allowed(MemoryBytes);
  if (findBase) {
    // A computed base may lie outside every table. Only its displaced
    // address has to fit, including the last byte of a word.
    for (int number : index->all()) {
      int offset = uint16_t(width * number);
      for (auto &table : tables) {
        for (int by : {-offset, MemoryBytes - offset}) {
          int first = std::max(0, table.start + by);
          int limit =
              std::min(MemoryBytes, std::min(table.end - width, last) + by + 1);
          if (first < limit)
            allowed.set(first, limit);
        }
      }
    }
  } else
    for (int number : base->all()) {
      int start = uint16_t(number);
      const auto *own = tableOf(tables, start);
      for (auto &table : own ? ArrayRef<z::End>(*own) : tables) {
        for (int wrap = 0; wrap <= width; ++wrap) {
          int by = wrap * MemoryBytes - start;
          int first = std::max(0, table.start + by + width - 1) / width;
          int limit = std::min(
              MemoryBytes, (std::min(table.end, last + width) + by) / width);
          if (first < limit)
            allowed.set(first, limit);
        }
      }
    }
  if (allowed.all())
    return;
  Any &operand = findBase ? base : index;
  SmallVector<int> values;
  for (unsigned n : allowed.set_bits())
    if (operand->contains(int16_t(n)))
      values.push_back(int16_t(n));
  // An empty projection signals a possible violation to the checker.
  if (!values.empty())
    operand = sets.of(values, operand->from, !findBase);
}

/// A dominating store bounds later uses of its base. Apply this to solved
/// operands so that a writable interval cannot become a table origin.
Any Analyzer::afterStores(Operation *op, Value value, Any any) {
  if (any && any->all().empty())
    equals.memory.writesThrough(value, equals, [&](z::MemoryFlow::Write write) {
      if (!dominance.properlyDominates(write.op, op))
        return;
      Any index = write.index ? stateOf(write.index).value() : sets.of(0);
      if (index)
        any = legal(any, 1, write.offset + write.width * index->low,
                    write.offset + write.width * index->high,
                    dynamicEnd - write.width);
    });
  return any;
}

/// A dereference also constrains subsequent uses of the same SSA value.
Any Analyzer::afterLoads(Operation *op, Value value, Any any) {
  if (any && any->payload && limits)
    for (Operation *user : value.getUsers())
      if (user->getOperand(0) == value && excludesFlags(user, any) &&
          dominance.properlyDominates(user, op))
        return sets.addressesOnly(any);
  return any;
}

/// A constant displacement from either boolean must miss every candidate table.
bool Analyzer::excludesFlags(Operation *op, Any base) {
  APInt index;
  if (!base->payload || !base->from || base->from->high >= z::DataOf ||
      !isa<z::Loadb, z::Loadw>(op) || !mayAssume(op, Next) ||
      !matchPattern(op->getOperand(1), m_ConstantInt(&index)))
    return false;
  int width = isa<z::Loadw>(op) ? 2 : 1;
  int by = width * index.getSExtValue();
  auto tables = endsOf(limits, op, base);
  return !tables.empty() && llvm::all_of(tables, [&](const z::End &end) {
    auto misses = [&](int at) {
      int address = uint16_t(at);
      return address < end.start || address + width > end.end;
    };
    return misses(by) && misses(by + 1) &&
           (end.why != z::EndKind::Format || mayAssume(op, Tables));
  });
}

/// The parts of an access that are in the tables that its base comes from,
/// where all of it is assumed to be. None if one of these has no known end.
std::optional<Analyzer::Inside> Analyzer::inTables(Operation *op, Any base,
                                                   Any index, int width) {
  Any from = base->from;
  if (!from || from == sets.anywhere)
    return std::nullopt;
  ArrayRef<z::End> ends = endsOf(limits, op, base);
  if ((from->low < z::DataOf && ends.empty()) ||
      (from->high >= z::DataOf && !hasObjects(op)))
    return std::nullopt;
  SmallVector<Part> parts;
  llvm::SmallSetVector<z::EndKind, 2> left;
  // The cells of some data that the access can go to. Without a span they are
  // `step` apart from the address `at`.
  auto add = [&](int start, int end, z::EndKind why,
                 const std::optional<Span> &where, int at, int step, Any from) {
    if (!where || where->low < start || where->last() >= end)
      left.insert(why);
    int low = start, high = end - width;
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
  auto addData = [&](const z::Objects::Data &data,
                     const std::optional<Span> &where, int at, int step,
                     Any from) {
    add(data.address, data.address + data.size, z::EndKind::Format, where, at,
        step, from);
  };
  auto addTable = [&](const z::End &table, const std::optional<Span> &where,
                      int at, int step, Any from) {
    add(table.start, table.end, table.why, where, at, step, from);
  };
  bool known = true;
  // The parts through one number of the base, or through any.
  auto each = [&](Any base, int at, int step) {
    SmallVector<Any> indices;
    for (int number : index->few)
      indices.push_back(sets.of(number));
    if (indices.empty())
      indices.push_back(index);
    const z::Objects::Data *data = nullptr;
    const z::End *table = nullptr;
    if (base->low == base->high) {
      for (int address : from->few)
        if (address >= z::DataOf && !data)
          data = objects->startingAt(address - z::DataOf, at);
      table = data ? nullptr : tableOf(ends, at);
    }
    for (Any index : indices) {
      auto where = span(base, index, width);
      int residue = uint16_t(at + width * index->low);
      if (data)
        addData(*data, where, residue, step, sets.of(base->low)->from);
      else if (table)
        addTable(*table, where, residue, step, origin(base, from));
      for (int address : data || table ? ArrayRef<int>() : from->few) {
        const z::End *one = tableOf(ends, uint16_t(address));
        if (address >= z::DataOf)
          for (auto &data : objects->data(address - z::DataOf))
            addData(data, where, residue, step, from);
        else if (one)
          addTable(*one, where, residue, step, from);
        else
          known = false;
      }
    }
  };
  // An index that wraps keeps the powers of 2 of its stride.
  int step = std::gcd(width * std::max(index->stride, 1), 1 << 16);
  bool others = base->all().empty();
  for (int number : base->all()) {
    if (base->few.empty() && !tableOf(ends, uint16_t(number)) &&
        llvm::none_of(from->few, [&](int address) {
          return address >= z::DataOf &&
                 objects->startingAt(address - z::DataOf, uint16_t(number));
        }))
      others = true;
    else
      each(sets.of(number), uint16_t(number), step);
  }
  if (others) {
    Any cursor = base;
    if (excludesFlags(op, base)) {
      cursor = sets.addressesOnly(base);
      for (const auto &end : ends)
        left.insert(end.why);
    }
    int align = std::gcd(cursor->stride, index->stride ? step : MemoryBytes);
    each(cursor, cursor->low, std::max(align, 1));
  }
  // If nothing is left, a base that can be 0 is no address of a table then.
  if (!known || (parts.empty() && base->contains(0)) ||
      !llvm::all_of(left, [&](z::EndKind why) { return stays(op, from, why); }))
    return std::nullopt;
  return Inside{parts, left.empty()};
}

/// Whether all of an access is to cells that a store can write.
bool Analyzer::hasCells(const Span &span) const {
  return !isFixed(span) && span.low >= HeaderBytes && span.last() < dynamicEnd;
}

/// What an access to some addresses gives, or null if that is not known.
Any Analyzer::content(Operation *op, const Span &span, Any from) {
  if (isFixed(span))
    return inFile(span);
  // The version byte is fixed. Flags in the adjacent byte are not.
  if (span.low == 0 && span.high == 0 && byteAt(0) == version &&
      dynamicEnd == uint16_t(wordAt(14)) && dynamicEnd >= HeaderBytes)
    return span.width == 1 ? sets.of(version)
                           : sets.range(version << 8, (version << 8) + 255, 1);
  return hasCells(span) ? table(op, span, from) : nullptr;
}

Any Analyzer::fixedWords(Any base, int index, int width) {
  SmallVector<int> words;
  for (int start : base->all()) {
    int at = uint16_t(start + width * index);
    if (!isFixed({at, at, 0, width}))
      return nullptr;
    words.push_back(width == 2 ? wordAt(at) : byteAt(at));
  }
  return sets.listed(words);
}

/// An address can grow from a singleton while work is pending.
static bool variableAddress(Operation *op, unsigned which, Any base,
                            Any index) {
  if (!isa<z::Loadb, z::Loadw, z::Storeb, z::Storew>(op))
    return base->low != base->high || index->low != index->high;
  return !op->getOperand(which).getDefiningOp<arith::ConstantOp>() ||
         !op->getOperand(which + 1).getDefiningOp<arith::ConstantOp>();
}

Any Analyzer::load(Operation *op, unsigned which, Any base, Any index,
                   int width) {
  if (auto it = incomingSlots.find(op); it != incomingSlots.end()) {
    Any value = read(it->second).any;
    if (value && value != sets.all)
      return value;
  }
  if (const auto *sources = equals.memory.sources(op))
    return forwarded(*sources);
  if (isa<z::Loadw, z::Loadb>(op) && base->low == base->high)
    if (Operation *previous = equals.memory.previous(op)) {
      Any to = at(previous->getOperand(1));
      if (to && to->low == base->low && to->high == base->high)
        return sets.low(at(previous->getOperand(0)), width);
    }
  Any other = width == 2 ? sets.all : sets.range(0, UINT8_MAX, 1);
  Any made = nullptr, from = base->from;
  bool rests = false, waits = false;
  bool variable = variableAddress(op, which, base, index);
  // Splitting a finite set into singletons still registers each owner.
  auto deferRead = [&](const Span &span, Any owner) {
    if ((!variable && !span.step) || !hasCells(span))
      return false;
    Any old = cells.spans.lookup(span.key());
    return (!old || sets.joinFrom(old, owner ? owner : sets.anywhere) != old) &&
           defer();
  };
  if (!base->many.empty() && index->low == index->high)
    if (Any exact = fixedWords(base, index->low, width)) {
      if (record)
        for (int start : base->all()) {
          int at = uint16_t(start + width * index->low);
          observe(op, {at, at, 0, width});
        }
      return exact;
    }
  if (auto inside = inTables(op, base, index, width)) {
    if (llvm::any_of(inside->parts, [&](const Part &part) {
          return deferRead(part.span, part.from);
        }))
      return nullptr;
    for (const Part &part : inside->parts) {
      observe(op, part.span);
      Any found = content(op, part.span, part.from);
      made = sets.join(made, found ? found : other);
    }
    // No run gets here if there is nothing that it can read.
    if (!made || fact(made) != fact(other))
      note(origins, op, which, from);
    return made;
  }
  // A null base alone has no table. Other incoming addresses may supply one.
  if (variable && base->contains(0) && limits && !limits->of(op).empty() &&
      defer())
    return nullptr;
  each(sets, base, index, [&](Any base, Any index) {
    Any table = origin(base, from);
    // A number wraps, and a range that does can go anywhere.
    if (base->low == base->high && index->low == index->high) {
      int address = uint16_t(base->low + width * index->low);
      int from = address - globals;
      if (width == 2 && from % 2 == 0 && isGlobal(address)) {
        observe(op, {address, address, 0, 2});
        made = sets.join(made, valueOf(op, FirstGlobal + from / 2));
        return;
      }
      base = sets.of(int16_t(address));
      index = sets.of(0);
    }
    auto where = span(base, index, width);
    if (where && deferRead(*where, table)) {
      waits = true;
      return;
    }
    if (where)
      observe(op, *where);
    else
      unknownMemory(false);
    Any found = where ? content(op, *where, table) : nullptr;
    rests |= found && where->low < dynamicEnd;
    made = sets.join(made, found ? found : other);
  });
  if (waits)
    return nullptr;
  if (rests && fact(made) != fact(other))
    note(origins, op, which, from);
  return made;
}

void Analyzer::store(Operation *op, unsigned which, Any base, Any index,
                     int width, Any value, bool sure) {
  auto change = [&](const Span &span, Any value) {
    int end = globals + GlobalBytes - 1;
    if (solving && !resolvingAliases && span.low <= end &&
        span.last() >= globals && variableAddress(op, which, base, index)) {
      aliases.insert(here);
      return;
    }
    for (int at = std::max(span.low, globals); at <= std::min(span.last(), end);
         ++at)
      assign(op, FirstGlobal + (at - globals) / 2, sets.all);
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
  // Memory does not go on at 0 within a word, so that the run stops there.
  auto stops = [&](Any base, Any index) {
    return one(base) && one(index) && address(base, index).last() > UINT16_MAX;
  };
  if (stops(base, index))
    return;
  if (one(base) && one(index))
    if (auto global = word(base, index)) {
      write(address(base, index), value);
      return assign(op, *global, value, sure);
    }
  // A wrapping store with a structural boundary can use its table directly.
  // A format boundary alone does not separate unrelated dynamic tables.
  bool limited =
      from && (from->low >= z::DataOf || span(base, index, width).has_value() ||
               llvm::any_of(endsOf(limits, op, base), [](const z::End &end) {
                 return end.why != z::EndKind::Format;
               }));
  if (variableAddress(op, which, base, index) && defer())
    return;
  if (auto inside = limited ? inTables(op, base, index, width) : std::nullopt) {
    if (!inside->proven && from->low >= z::DataOf)
      note(written, op, which, from);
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
    if (stops(base, index))
      return;
    bool single = one(base) && one(index);
    auto where = single ? address(base, index) : span(base, index, width);
    if (where) {
      write(*where, value);
      auto global = single ? word(base, index) : std::nullopt;
      if ((!global && !isWatched(where->low, where->last())) || defer())
        return;
      if (global)
        return assign(op, *global, value);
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
    if (defer())
      return;
    note(written, op, which, from);
    // A wrapping index retains its alignment modulo the address space.
    if (known && one(base) && width == 2 && index->stride) {
      int step = std::gcd(width * index->stride, MemoryBytes);
      int low = uint16_t(base->low + width * index->low) % step;
      int high = low + (MemoryBytes - width - low) / step * step;
      writeFrom(op, own, {{{low, high, step, width}, value}});
    } else {
      writeFrom(op, own);
    }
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
         read(program).variables.test(FirstGlobal + from / 2);
}

/// Whether some of these bytes are those of a global or a property that reached
/// code reads by its number, or of the layout of the objects if a fact rests on
/// it.
bool Analyzer::isWatched(int low, int high) {
  for (int at = std::max(low, globals);
       at <= std::min(high, globals + GlobalBytes - 1); ++at)
    if (isGlobal(at))
      return true;
  const Program &all = read(program);
  return all.shaped && (objects->isShape(low, high) ||
                        llvm::any_of(objects->within(low, high),
                                     [&](const z::Objects::Cell &cell) {
                                       return all.properties.test(cell.number);
                                     }));
}

/// The same of an address that a base comes from.
bool Analyzer::isWatchedAt(int address) {
  if (address < z::DataOf)
    return isWatched(uint16_t(address), uint16_t(address));
  const Program &all = read(program);
  return all.shaped && all.properties.test(address - z::DataOf);
}

/// Reached code reads these variables or properties.
void Analyzer::name(llvm::BitVector Program::*all, ArrayRef<int> numbers) {
  llvm::BitVector &named = program.*all;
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

/// A property number groups the readers. Shared tables alias by address.
void Analyzer::writeProperty(const z::Objects::Cell &cell, Any value) {
  if (!value)
    return;
  value = sets.low(value, cell.size);
  Any &old = propertyWrites[cell.address];
  Any both = sets.join(old, value);
  if (both != old) {
    old = both;
    Known &property = properties[cell.number];
    property.any = sets.join(property.any, value);
    change(property, true);
  }
}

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
      writeProperty(cell, other ? sets.all : value);
  }
}

/// Whether the object tables are laid out as they are in the file.
bool Analyzer::hasObjects(Operation *op) {
  if (!*objects || read(program).shapeless || !assume(op, Tables))
    return false;
  set(&Program::shaped);
  return true;
}

/// Whether the values of the properties that an operation reads are known, if
/// that is assumed of it.
bool Analyzer::areKnown(Operation *op, Any numbers) {
  auto exists = [&](int number) {
    return number > 0 && number <= objects->numbers();
  };
  return !numbers->few.empty() && llvm::all_of(numbers->few, exists) &&
         *objects && !read(program).shapeless && mayAssume(op, Tables);
}

/// Restrict a table search to calls on which a store can change memory.
/// The instructions themselves still have their facts from all calls.
Any Analyzer::update(z::Setprop store, Any value) {
  auto guard = guards.find(store);
  if (guard == guards.end())
    return value;
  auto fn = store->getParentOfType<func::FuncOp>();
  auto &args = callees[numbers[fn]].guarded.at(guard->second);
  if (!read(args[guard->second]).any)
    return nullptr;
  auto load = store.getValue().getDefiningOp<z::Loadw>();
  auto ptr = dyn_cast<BlockArgument>(load.getBase());
  APInt index;
  if (!ptr || !matchPattern(load.getIndex(), m_ConstantInt(&index)))
    return value;
  auto loop = loops.find(ptr.getOwner());
  if (loop == loops.end())
    return value;
  auto root = [&](Value v) -> Any {
    auto get = v.getDefiningOp<z::Prop>();
    if (!get)
      return nullptr;
    auto arg = dyn_cast<BlockArgument>(get.getObject());
    Any ids = read(stateOf(get.getProperty())).value();
    if (!arg || arg.getOwner() != &fn.front() || !ids)
      return nullptr;
    Any objects = read(args[arg.getArgNumber()]).any;
    return objects ? property(get, objects, ids) : nullptr;
  };
  auto size = [&](Operation *op, ArrayRef<Any> in) {
    return fixedWords(in[0], 0, isa<z::Loadw>(op) ? 2 : 1);
  };
  auto records = loop->second.records(sets, {root, size});
  if (records && records->first == ptr.getArgNumber())
    if (Any words = fixedWords(records->second, index.getSExtValue(), 2))
      return words;
  return value;
}

/// What an operation can read from properties of objects.
Any Analyzer::property(Operation *op, Any objects, Any numbers) {
  if (!areKnown(op, numbers) || !hasObjects(op))
    return sets.all;
  name(&Program::properties, numbers->few);
  Any made = nullptr;
  for (int number : numbers->few) {
    made = sets.join(made, this->objects->value(sets, objects, number));
    if (read(properties[number]).any)
      this->objects->each(
          objects, number, true, [&](const z::Objects::Cell &cell) {
            made = sets.join(made, propertyWrites.lookup(cell.address));
          });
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
  if (!content || read(program).tableless ||
      (!content->properties.empty() && !hasObjects(op)))
    return nullptr;
  Any made = content->file;
  name(&Program::properties, content->properties.getArrayRef());
  for (int number : content->properties)
    made = sets.join(made, sets.low(read(properties[number]).any, span.width));
  if (!content->more)
    return made;
  auto [place, isNew] = cells.spans.insert({span.key(), nullptr});
  Any owners = sets.joinFrom(place->second, from ? from : sets.anywhere);
  bool changed = isNew || owners != place->second;
  place->second = owners;
  if (isNew)
    span.mark(cells.bytes);
  if (changed)
    spread.clear();
  change(cells, changed);
  return sets.join(made, read(cells.written[span.key()]).any);
}

/// Write to some cells of a span.
void Analyzer::write(const Span &span, Any value,
                     const llvm::BitVector *allowed) {
  if (record && !allowed)
    span.mark(record->blocked);
  read(cells);
  if (cells.bytes.find_first_in(span.low, span.last() + 1) < 0)
    return;
  for (auto &[key, owners] : cells.spans) {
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
      bool isHigh = width == 1 && by == 0 && !isLow;
      made = sets.join(
          made, isHigh ? sets.high(value)
                       : sets.low(same || isLow ? value : sets.all, width));
    }
    if (made && allowed) {
      bool hit = false;
      for (int at = low; at <= high && !hit; at += std::max(step, 1))
        hit = allowed->find_first_in(at, at + width) >= 0;
      if (!hit)
        continue;
    }
    if (made)
      give(cells.written[key], made);
  }
}

/// Write to any cell that is read through an address that a base comes from.
/// All others are assumed to be apart.
void Analyzer::writeFrom(Operation *op, Any from,
                         ArrayRef<std::pair<Span, Any>> fields) {
  if (record) {
    if (!from || from->low < z::DataOf || !*objects)
      unknownMemory(true);
    else
      for (int n : from->few)
        for (auto part : objects->data(n - z::DataOf))
          record->blocked.set(part.address, part.address + part.size);
  }
  bool known = from && from != sets.anywhere;
  if (!assume(op, known ? Bounds : Named))
    return write({0, UINT16_MAX, 1, 1}, sets.all);
  if (!known)
    return;
  read(cells);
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
  if (fields.empty() && !spread.insert(from).second)
    return;
  llvm::BitVector bytes(MemoryBytes);
  for (auto &[key, owners] : cells.spans) {
    auto [low, high, step, width] = key;
    if (shares(owners))
      Span{low, high, step, width}.mark(bytes);
  }
  if (fields.empty())
    return write({0, UINT16_MAX, 1, 1}, sets.all, &bytes);
  for (auto [where, value] : fields)
    write(where, value, &bytes);
}

/// Pre-v5 lines reserve the last byte for the terminator. Counted lines
/// can have a prefilled prefix, even if the capacity was reduced.
int Analyzer::fillText(Operation *op, Any base) {
  Any size = load(op, 0, base, sets.of(0), 1);
  if (!size)
    return UINT8_MAX;
  bool open = sets.with(size, nullptr) == sets.range(0, UINT8_MAX, 1) &&
              staysApart(op, base);
  store(op, 0, base, open ? sets.all : sets.range(1, 1 + size->high, 1), 1,
        sets.all);
  return version < 5 ? std::max(0, size->high - 1) : UINT8_MAX;
}

/// The parse buffer receives the token count and, per token, a dictionary
/// address, length and offset (S 13.6). Untouched records keep prior values.
void Analyzer::fillTokens(Operation *op, Any base, Any dictionary, bool keep,
                          int letters) {
  Any count = load(op, 1, base, sets.of(0), 1);
  if (!count)
    return;
  int n = std::min(count->high, letters);
  bool open = sets.with(count, nullptr) == sets.range(0, UINT8_MAX, 1) &&
              staysApart(op, base);
  if (open &&
      (base->low != base->high || !base->from || base->from == sets.anywhere ||
       uint16_t(base->low) + 4 * n + 1 > UINT16_MAX))
    return store(op, 1, base, sets.all, 1, sets.all);
  SmallVector<std::pair<Span, Any>, 4> records;
  auto emit = [&](Any index, int width, Any value) {
    if (open)
      records.emplace_back(*span(base, index, width), value);
    else
      store(op, 1, base, index, width, value, false);
  };
  emit(sets.of(1), 1, sets.range(0, n, 1));
  if (n) {
    Any words = dictionaries.matches(sets, bytes, dynamicEnd, staticEnd,
                                     version, dictionary);
    if (keep)
      words = sets.without(words, 0);
    if (words) {
      emit(sets.range(1, 2 * n - 1, 2), 2, words);
      emit(sets.range(4, 4 * n, 4), 1, sets.range(1, letters, 1));
      // A counted line can start its last token at byte 256.
      Any offset =
          version < 5 ? sets.range(1, letters, 1) : sets.range(0, UINT8_MAX, 1);
      emit(sets.range(5, 4 * n + 1, 4), 1, offset);
    }
  }
  if (open && !defer()) {
    note(written, op, 1, base->from);
    writeFrom(op, origin(base, base->from), records);
  }
}

//===----------------------------------------------------------------------===//
// Versions of the variables
//===----------------------------------------------------------------------===//

/// The variables that an operation touches and those that it writes, as far as
/// the text says it.
std::pair<Variables, Variables> Analyzer::effectsOf(Operation *op) {
  std::pair<Variables, Variables> made;
  auto one = [&](unsigned variable, bool writes) {
    made.first.set(variable);
    made.second[variable] = writes;
  };
  APInt number;
  if (auto global = globalOf(op))
    one(*global, op->getNumResults() == 0);
  else if (isa<z::Getvar, z::Setvar>(op)) {
    if (matchPattern(op->getOperand(0), m_ConstantInt(&number)))
      one(number.getZExtValue() % VariableCount, isa<z::Setvar>(op));
    else
      made = {~Variables(), isa<z::Setvar>(op) ? ~Variables() : Variables()};
  } else if (auto call = dyn_cast<func::CallOp>(op))
    made = effects[names.lookup(call.getCalleeAttr().getAttr())];
  else if (isa<z::Dispatch>(op))
    made = dispatched;
  else if (isa<z::Throw>(op) && !catching.empty())
    made.first.set();
  else if (auto found = strays.find(op); found != strays.end())
    made = {found->second, found->second};
  return made;
}

/// Find what each routine can touch and write. A dispatch can go to all.
void Analyzer::findEffects() {
  Variables locals;
  for (unsigned n = 0; n < FirstGlobal; ++n)
    locals.set(n);
  effects.resize(functions.size());
  for (unsigned function : catching)
    effects[function] = {~locals, ~locals};
  SmallVector<std::pair<unsigned, Operation *>> calls;
  auto add = [&](auto &to, const auto &from) {
    auto before = to;
    to.first |= from.first & ~locals;
    to.second |= from.second & ~locals;
    return to != before;
  };
  for (auto [number, function] : llvm::enumerate(functions))
    function.walk([&, number = number](Operation *op) {
      if (isa<func::CallOp, z::Dispatch>(op))
        calls.push_back({number, op});
      else
        add(effects[number], effectsOf(op));
    });
  for (bool changed = true; changed;) {
    changed = false;
    for (auto [number, op] : calls)
      changed |= add(effects[number], effectsOf(op));
    for (unsigned number : routines.set_bits())
      changed |= add(dispatched, effects[number]);
  }
  for (unsigned n = 0; n < VariableCount; ++n) {
    stray[n] = make(n);
    ever[n] = make(n);
  }
  for (auto [number, function] : llvm::enumerate(functions)) {
    Callee &callee = callees.emplace_back();
    callee.enters = order.lookup(&function.getBody().front());
    for (unsigned n = 0; n < VariableCount; ++n) {
      if (effects[number].first[n] || n < FirstGlobal) {
        callee.entry[n] = make(n);
        callee.entry[n]->kept = true;
        callee.entry[n]->same = &other;
      }
      // Nothing is known of a local before the routine sets it.
      if (n < FirstGlobal)
        callee.entry[n]->value = sets.all;
      if (effects[number].second[n])
        callee.exit[n] = make(n);
    }
  }
}

/// Make the versions of a routine. Besides the blocks where versions come
/// together, those behind the tests of one have their own.
void Analyzer::makeVersions(func::FuncOp function) {
  Region &body = function.getBody();
  Callee &callee = callees[numbers[function]];
  DenseMap<Block *, Variables> writes, joins, asked;
  // A read whose value is tested starts a version that is equal to that.
  auto isTested = [](Operation *op) {
    return isa<z::Get>(op) && llvm::any_of(op->getUsers(), [](Operation *user) {
             return isa<arith::CmpIOp, z::Propaddr>(user) ||
                    (isa<z::Prop>(user) &&
                     llvm::any_of(user->getUsers(),
                                  llvm::IsaPred<arith::CmpIOp>));
           });
  };
  DenseMap<Block *, SmallVector<Block *, 2>> frontier;
  auto above = [&](Block *block) {
    auto *node = dominance.getNode(block)->getIDom();
    return node ? node->getBlock() : nullptr;
  };
  auto tested = [&](Value test) {
    Variables all;
    for (Value value : partsOf(test, equals)) {
      if (auto get = value.getDefiningOp<z::Get>())
        all.set(get.getVariable());
      for (Operation *user : value.getUsers())
        if (isa<z::Set, z::Setvar>(user))
          if (Variables one = effectsOf(user).second; one.count() == 1)
            all |= one;
    }
    return all;
  };
  SmallVector<Block *> work;
  for (Block &block : body) {
    if (!dominance.isReachableFromEntry(&block))
      continue;
    work.push_back(&block);
    if (!body.hasOneBlock())
      for (Operation &op : block) {
        auto [touched, written] = effectsOf(&op);
        writes[&block] |= isTested(&op) ? touched : written;
      }
    if (auto fork = dyn_cast<cf::CondBranchOp>(block.getTerminator());
        fork && fork.getTrueDest() != fork.getFalseDest()) {
      Variables all = asked[&block] = tested(fork.getCondition());
      for (Block *to : fork->getSuccessors())
        joins[to] |= all;
    }
    if (block.hasNoPredecessors() || block.getSinglePredecessor())
      continue;
    for (Block *from : block.getPredecessors())
      for (Block *at = dominance.isReachableFromEntry(from) ? from : nullptr;
           at && at != above(&block); at = above(at))
        if (!llvm::is_contained(frontier[at], &block))
          frontier[at].push_back(&block);
  }
  while (!work.empty()) {
    Block *block = work.pop_back_val();
    Variables all = writes.lookup(block) | joins.lookup(block);
    for (Block *to : frontier.lookup(block)) {
      Variables &have = joins[to];
      if ((have | all) == have)
        continue;
      have |= all;
      work.push_back(to);
    }
  }
  for (auto &[block, all] : joins)
    for (unsigned n = 0; n < VariableCount; ++n)
      if (all[n] && callee.entry[n])
        merges[block].push_back(make(n));

  walkVersions(numbers[function], [&](Block *block, Versions &now) {
    for (Operation &op : *block) {
      auto [touched, written] = effectsOf(&op);
      bool leaves = isa<func::ReturnOp>(op);
      if (leaves)
        touched = effects[numbers[function]].second;
      if (isTested(&op))
        written = touched;
      if (touched.any()) {
        auto &all = links[&op];
        for (unsigned n = 0; n < VariableCount; ++n)
          if (touched[n] && now[n]) {
            Version *after = leaves       ? callee.exit[n]
                             : written[n] ? make(n)
                                          : nullptr;
            all.push_back({Edge::Along, 0, now[n], after});
            if (written[n])
              now[n] = after;
          }
      }
      if (isa<z::Get, z::Set, z::Setvar>(op) && written.count() == 1) {
        Version *version = links[&op].front().to;
        Value value = isa<z::Get>(op) ? op.getResult(0)
                                      : op.getOperand(op.getNumOperands() - 1);
        version->same = version;
        equal[value].push_back(version);
      }
    }
    Operation *end = block->getTerminator();
    for (auto [n, to] : llvm::enumerate(end->getSuccessors()))
      for (Version *version : merges.lookup(to))
        links[end].push_back(
            {Edge::Along, uint8_t(n), now[version->variable], version, nullptr,
             asked.lookup(block)[version->variable] ? end : nullptr});
  });
}

void Analyzer::join(Version *version, Any value, Any written, bool kept,
                    Version *same) {
  if (writing)
    return;
  value = sets.join(version->value, value);
  written = sets.join(version->written, written);
  kept |= version->kept;
  if (version->same == version)
    same = version;
  else if (!same || (version->same && version->same != same))
    same = &other;
  if (value == version->value && written == version->written &&
      kept == version->kept && same == version->same)
    return;
  version->same = same;
  version->value = value;
  version->written = written;
  version->kept = kept;
  if (!std::exchange(version->waits, true))
    grown.push_back(version);
}

/// Make the versions that edges go to anything if their variables are among
/// these. Returns the others.
template <typename RangeT>
Variables Analyzer::loosen(RangeT &&edges, Variables which) {
  if (which.any())
    for (const Edge &edge : edges)
      if (edge.to && which[edge.to->variable]) {
        loosen(edge.to);
        which.reset(edge.to->variable);
      }
  return which;
}

/// What is left of a version if a test holds or not.
Any Analyzer::limited(Any any, const Version *version, Value test, bool holds) {
  for (Value value : partsOf(test, equals))
    if (auto found = equal.find(value); found != equal.end())
      if (llvm::any_of(found->second, [&](const Version *other) {
            return other == version->same;
          }))
        any = limit(any, value, test, holds);
  return any;
}

void Analyzer::flow(const Edge &edge) {
  Any value = edge.from->value, written = edge.from->written;
  bool kept = edge.from->kept;
  Version *same = nullptr;
  switch (edge.kind) {
  case Edge::Along:
    same = edge.from->same;
    if (edge.fork) {
      llvm::SaveAndRestore at(here, order.lookup(edge.fork->getBlock()));
      bool holds = edge.successor == 0;
      Value test = edge.fork->getOperand(0);
      value = limited(value, edge.from, test, holds);
      written = limited(written, edge.from, test, holds);
      kept &= value != nullptr;
    }
    break;
  case Edge::Into:
    written = nullptr;
    kept = true;
    break;
  case Edge::Back:
    for (Any *any : {&value, &written})
      *any = edge.callee->kept ? sets.join(*any, edge.callee->written)
                               : edge.callee->written;
    kept &= edge.callee->kept;
    if (!edge.callee->written)
      same = edge.from->same;
    break;
  case Edge::Thrown:
    written = value;
    kept = false;
    break;
  }
  join(edge.to, value, written, kept, same);
}

/// Pass on what a version is now and will be. The edge has to stay in place.
void Analyzer::follow(const Edge &edge) {
  edge.from->next.push_back(&edge);
  if (edge.callee)
    edge.callee->next.push_back(&edge);
  flow(edge);
}

/// Pass on what has grown.
void Analyzer::settle() {
  while (!grown.empty()) {
    Version *version = grown.front();
    grown.pop_front();
    version->waits = false;
    for (const Edge *edge : version->next)
      flow(*edge);
    if (!version->isRead)
      continue;
    for (Value result : results.lookup(version))
      give(result, version->value);
    for (unsigned place : readers.lookup(version))
      again(place);
  }
}

/// Take the versions before an operation to those after it.
void Analyzer::pass(Operation &op, Versions &now) {
  if (auto found = links.find(&op); found != links.end())
    for (const Edge &link : found->second)
      if (link.to)
        now[link.to->variable] = link.to;
}

/// Propagate each block's outgoing versions to its immediate dominator
/// children.
void Analyzer::walkVersions(unsigned function,
                            function_ref<void(Block *, Versions &)> act) {
  Region &body = functions[function].getBody();
  SmallVector<std::pair<Block *, Versions>, 0> work;
  work.emplace_back(&body.front(), callees[function].entry);
  while (!work.empty()) {
    auto [block, now] = work.pop_back_val();
    if (auto found = merges.find(block); found != merges.end())
      for (Version *version : found->second)
        now[version->variable] = version;
    act(block, now);
    if (!body.hasOneBlock())
      for (auto *child : llvm::reverse(dominance.getNode(block)->children()))
        work.emplace_back(child->getBlock(), now);
  }
}

/// Go to the reached blocks of a routine with the versions where they start.
void Analyzer::eachStart(unsigned function,
                         function_ref<void(Block &, const Versions &)> act) {
  walkVersions(function, [&](Block *block, Versions &now) {
    if (reached.contains(block))
      act(*block, now);
    for (Operation &op : block->without_terminator())
      pass(op, now);
  });
}

/// Find the globals that routines do not touch, which are as in their callers.
void Analyzer::finish() {
  const llvm::BitVector &named = program.variables;
  DenseMap<Callee *, Variables> added;
  auto complete = [&](Callee &callee) {
    for (unsigned n = FirstGlobal; n < VariableCount; ++n)
      if (named.test(n) && !callee.entry[n]) {
        callee.entry[n] = make(n);
        added[&callee].set(n);
        if (callee.looseIn[n])
          join(callee.entry[n], sets.all, nullptr, true);
      }
  };
  llvm::for_each(callees, complete);
  llvm::for_each(gates, complete);
  auto passInto = [&](const Versions &now, Callee *to) {
    const Variables &all = added[to];
    for (unsigned n = FirstGlobal; n < VariableCount; ++n)
      if (all[n])
        connect({Edge::Into, 0, now[n], to->entry[n]});
  };
  DenseMap<Operation *, SmallVector<Callee *, 2>> to;
  for (auto [op, callee] : callers)
    to[op].push_back(callee);
  for (unsigned number = 0; number < functions.size(); ++number)
    eachStart(number, [&](Block &block, Versions now) {
      for (Operation &op : block.without_terminator()) {
        for (Callee *callee : to.lookup(&op))
          if (!isa<z::Sys>(op))
            passInto(now, callee);
          else
            for (Version *entry : callee->entry)
              if (entry)
                join(entry, sets.all, nullptr, true);
        pass(op, now);
      }
    });
  for (Gate &gate : gates)
    for (Callee &callee : callees)
      if (ways.contains({&gate, &callee, 0}))
        passInto(gate.entry, &callee);
  auto entry = module->getAttrOfType<FlatSymbolRefAttr>("z.entry");
  Callee &first = callees[entry ? names.lookup(entry.getAttr()) : 0];
  for (unsigned n = FirstGlobal; n < VariableCount; ++n)
    if (first.entry[n])
      join(first.entry[n], atStart[n], nullptr, true);
  settle();
}

//===----------------------------------------------------------------------===//
// Calls
//===----------------------------------------------------------------------===//

void Analyzer::reach(Block *block) {
  if (!writing && reached.insert(block).second)
    again(order.lookup(block));
}

void Analyzer::enter(unsigned function, ArrayRef<Any> arguments,
                     Operation *caller) {
  Block *block = &functions[function].getBody().front();
  for (auto pull : equals.memory.pulls(functions[function])) {
    auto [source, free] = equals.memory.pushed(caller, pull);
    Any value = source ? at(source) : sets.all;
    if (source) {
      Any count = at(free);
      for (int header : {z::Least, 0})
        if (!count || count->contains(int16_t(header - pull.displacement)))
          value = sets.join(value, sets.of(header));
    }
    give(incomingSlots[pull.load], value ? value : sets.all);
  }
  for (auto &[guard, group] : callees[function].guarded)
    if (Any arg = arguments[guard]; arg && (arg->low || arg->high))
      for (auto [known, value] : llvm::zip(group, arguments))
        give(known, value);
  for (auto [parameter, any] : llvm::zip(block->getArguments(), arguments))
    give(parameter, any);
  reach(block);
}

Gate *Analyzer::makeGate() {
  Gate *gate = &gates.emplace_back();
  gate->enters = waiting.size();
  waiting.resize(waiting.size() + 2);
  for (unsigned n = 0; n < VariableCount; ++n) {
    gate->entry[n] = dispatched.first[n] ? make(n) : nullptr;
    gate->exit[n] = dispatched.second[n] ? make(n) : nullptr;
  }
  return gate;
}

/// The gate of all dispatches to these routines.
Gate *Analyzer::gateTo(ArrayRef<unsigned> targets) {
  Gate *&gate = gatesByTargets[targets.vec()];
  if (gate)
    return gate;
  gate = makeGate();
  gate->targets.resize(functions.size());
  for (unsigned target : targets)
    gate->targets.set(target);
  return gate;
}

/// Call a routine or those of a gate. `nothing` says that the address can be 0,
/// which does nothing and gives 0.
bool Analyzer::call(Operation *op, std::optional<unsigned> target, Gate *gate,
                    ArrayRef<Value> arguments, unsigned given, bool nothing,
                    ArrayRef<std::pair<unsigned, Any>> cases) {
  Any result = nothing ? sets.of(0) : nullptr;
  if (nothing && isFirst(op, nullptr))
    for (const Edge &link : links[op])
      if (link.to)
        follow(link);
  // What is loose before the call and what is after it.
  const Variables before = loose.held;
  if (nothing)
    loosen(links[op], before);
  if (!isa<z::Sys>(op))
    for (const Edge &link : links[op])
      if (link.to)
        loose.held.reset(link.to->variable);
  SmallVector<Any> values;
  for (Value value : arguments)
    values.push_back(at(value));
  auto lead = [&](Callee &to) {
    if (isFirst(op, &to)) {
      callers.push_back({op, &to});
      for (const Edge &link : links[op])
        if (Version *entry = to.entry[link.from->variable])
          connect({Edge::Into, 0, link.from, entry});
      // The interpreter calls it at any time.
      for (Version *entry : to.entry)
        if (isa<z::Sys>(op) && entry)
          join(entry, sets.all, nullptr, true);
    }
    for (unsigned n = 0; n < VariableCount && before.any(); ++n)
      if (before[n] && to.entry[n])
        join(to.entry[n], sets.all, nullptr, true);
      else if (before[n])
        to.looseIn.set(n);
    Any back = read(to.result).any;
    result = sets.join(result, back);
    if (back) {
      Variables left = to.looseOut;
      for (unsigned n = 0; n < VariableCount && before.any(); ++n)
        if (before[n] && (!to.exit[n] || (look(to.exit[n]), to.exit[n]->kept)))
          left.set(n);
      loose.held |= left;
      loose.written |= to.looseOut;
    }
    if (!back || !isFirst(op, &to, true))
      return;
    for (const Edge &link : links[op])
      if (Version *exit = to.exit[link.from->variable]; exit && link.to)
        connect({Edge::Back, 0, link.from, link.to, exit});
      else if (link.to)
        follow(link);
  };
  auto direct = [&](unsigned number, SmallVectorImpl<Any> &args) {
    unsigned most = functions[number].getNumArguments();
    args.truncate(std::min<size_t>(args.size(), most));
    while (args.size() < most)
      args.push_back(initial(number, args.size()));
    enter(number, args, op);
    lead(callees[number]);
  };
  if (target)
    direct(*target, values);
  for (auto [number, arg] : cases) {
    auto args = values;
    args.front() = arg;
    direct(number, args);
  }
  if (gate) {
    auto last = std::make_pair(gate->passed, gate->fewest);
    for (auto [all, value] : llvm::zip(gate->passed, values))
      all = sets.join(all, value);
    gate->fewest = std::min(gate->fewest, given);
    if (!writing && (isFirst(gate, nullptr) ||
                     last != std::make_pair(gate->passed, gate->fewest)))
      again(gate->enters);
    lead(*gate);
  }
  if (!result)
    return false;
  if (op->getNumResults()) {
    if (auto *sources = equals.memory.sources(op))
      result = forwarded(*sources);
    give(op->getResult(0), result);
  }
  return true;
}

/// A reduction record supplies both the packed routine and its operand.
/// Group the rows by routine before joining the values of the other column.
Analyzer::Cases Analyzer::byRecord(Value address, Value argument,
                                   ArrayRef<unsigned> targets) {
  auto fn = address.getDefiningOp<z::Loadw>();
  auto arg = argument.getDefiningOp<z::Loadw>();
  APInt f, a;
  if (!fn || !arg || first(fn->getOperand(0)) != first(arg->getOperand(0)) ||
      !matchPattern(fn->getOperand(1), m_ConstantInt(&f)) ||
      !matchPattern(arg->getOperand(1), m_ConstantInt(&a)))
    return {};
  Any base = at(fn->getOperand(0));
  if (!base || base->all().empty())
    return {};
  DenseMap<unsigned, SmallVector<int, 2>> rows;
  for (int start : base->all()) {
    int key = uint16_t(start + 2 * f.getSExtValue());
    int value = uint16_t(start + 2 * a.getSExtValue());
    if (!isFixed({key, key, 0, 2}) || !isFixed({value, value, 0, 2}))
      return {};
    if (auto it = packed.find(wordAt(key)); it != packed.end())
      rows[it->second].push_back(wordAt(value));
  }
  Cases cases;
  for (unsigned target : targets) {
    auto found = rows.find(target);
    if (found == rows.end())
      return {};
    cases.emplace_back(target, sets.listed(found->second));
  }
  return cases;
}

bool Analyzer::dispatch(Operation *op, Value address, ValueRange arguments) {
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
    told.targets = std::move(all);
    told.complete = !open;
  }
  std::optional<unsigned> only;
  if (targets.size() == 1)
    only = targets[0];
  if (targets.size() > 1 && !arguments.empty()) {
    auto cases = byRecord(address, arguments.front(), targets);
    if (!cases.empty())
      return call(op, {}, nullptr, llvm::to_vector(arguments), arguments.size(),
                  any->contains(0), cases);
  }
  Gate *gate = open ? openGate : targets.size() > 1 ? gateTo(targets) : nullptr;
  return call(op, only, gate, llvm::to_vector(arguments), arguments.size(),
              any->contains(0));
}

/// An open dispatch can go to these routines.
void Analyzer::refer(const llvm::BitVector &targets) {
  bool changed = targets.test(program.named);
  program.named |= targets;
  change(program, changed);
}

//===----------------------------------------------------------------------===//
// Operations
//===----------------------------------------------------------------------===//

void Analyzer::branch(BranchOpInterface op) {
  SmallVector<Attribute> constants;
  for (Value operand : op->getOperands()) {
    Any any = at(operand);
    constants.push_back(any && any->low == any->high
                            ? IntegerAttr::get(operand.getType(), any->low)
                            : IntegerAttr());
  }
  // The only way that it can go, if there is one.
  Block *only = op.getSuccessorForOperands(constants);
  auto fork = dyn_cast<cf::CondBranchOp>(op.getOperation());
  for (unsigned n = 0; n < op->getNumSuccessors(); ++n) {
    Block *to = op->getSuccessor(n);
    if (only && to != only)
      continue;
    Value test;
    if (fork && fork.getTrueDest() != fork.getFalseDest())
      test = fork.getCondition();
    auto after = [&](Any any, Value value) {
      return test && isAbout(test, value) ? limit(any, value, test, n == 0)
                                          : any;
    };
    bool possible = true;
    auto isOn = [&, n = n](const Edge &link) { return link.successor == n; };
    for (const Edge &link : llvm::make_filter_range(links[op], isOn))
      if (Any any = link.fork ? look(link.from) : nullptr;
          any && !limited(any, link.from, test, n == 0))
        possible &= loose.held[link.from->variable] ||
                    look(stray[link.from->variable]) != nullptr;
    SmallVector<Any> given;
    for (Value operand : op.getSuccessorOperands(n).getForwardedOperands())
      given.push_back(after(afterLoads(op, operand, at(operand)), operand));
    if (!possible || llvm::is_contained(given, nullptr))
      continue;
    for (auto [parameter, any] : llvm::zip_equal(to->getArguments(), given))
      give(parameter, any);
    bool isNew = isFirst(op, to, n);
    for (const Edge &link : llvm::make_filter_range(links[op], isOn))
      if (isNew)
        follow(link);
      else if (link.fork)
        flow(link);
    Loose &there = looseAt[order.lookup(to)];
    auto rest = loosen(llvm::make_filter_range(links[op], isOn), loose.held);
    if (grow(there.held, rest) | grow(there.written, loose.written))
      again(order.lookup(to));
    reach(to);
  }
}

/// A successful scan returns a field address, never the field value.
/// In a fixed table only the first occurrence of each key is reachable.
Any Analyzer::scan(z::Scan op, Any key, Any table, Any count, Any form) {
  Any miss = sets.of(0);
  if (!count->low && !count->high)
    return miss;
  if (table->few.empty() || form->low != form->high)
    return sets.all;
  int stride = form->low & 127;
  int width = (form->low & 128) ? 2 : 1;
  if (width == 1 && (key->high < 0 || key->low > UINT8_MAX))
    return miss;
  auto ends = endsOf(limits, op, table);
  SmallVector<int> addresses;
  for (int number : table->few) {
    int start = uint16_t(number);
    int n = !stride ? 1 : count->low < 0 ? UINT16_MAX : count->high;
    if (const auto *end = tableOf(ends, start);
        stride && end && start + width <= end->end &&
        end->end - width + stride < MemoryBytes &&
        start + (n - 1) * stride + width > end->end &&
        stays(op, table->from, end->why))
      n = 1 + (end->end - start - width) / stride;
    if (start + (n - 1) * stride + width > MemoryBytes)
      return sets.all;
    llvm::DenseSet<int> seen;
    bool canMiss = true;
    for (int i = 0; i < n; ++i) {
      int at = start + i * stride;
      if (isFixed({at, at, 0, width})) {
        int field = width == 1 ? byteAt(at) : wordAt(at);
        if (!key->contains(field) || !seen.insert(field).second)
          continue;
        if (key->low == key->high && i < count->low)
          canMiss = false;
      }
      addresses.push_back(int16_t(at));
      if (!canMiss)
        break;
    }
    if (canMiss)
      addresses.push_back(0);
  }
  return sets.of(addresses, table->from, true);
}

/// What an instruction of the interpreter does to memory and to the flow.
void Analyzer::system(z::Sys op) {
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
      dispatch(op, routine, {});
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
      unknownMemory(true);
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
            1, sets.all);
  } else if (name == "tokenise") {
    fillTokens(op, operand(1), operand(2), !operand(3)->contains(0), UINT8_MAX);
  } else if (name == "encode_text") {
    fill(op, 3, operand(3), 6);
  } else if (name == "get_cursor") {
    fill(op, 0, operand(0), 4);
  } else if (name == "picture_data") {
    fill(op, 1, operand(1), 4);
  } else if (name == "read_mouse") {
    fill(op, 0, operand(0), 8);
  } else if (name != "save_undo" && name != "restore_undo") {
    forget(op);
  }
}

bool Analyzer::step(Operation *op) {
  replaced = nullptr;
  bool goesOn = act(op);
  // What it does not surely write stays as it is.
  if (goesOn && !isa<func::CallOp, z::Dispatch>(op) && !links[op].empty() &&
      isFirst(op, replaced))
    for (const Edge &link : links[op])
      if (link.to && link.to != replaced)
        follow(link);
  if (goesOn && !isa<func::CallOp, z::Dispatch>(op))
    loose.held = loosen(
        llvm::make_filter_range(
            links[op], [&](const Edge &link) { return link.to != replaced; }),
        loose.held);
  if (replaced)
    loose.held.reset(replaced->variable);
  return goesOn;
}

bool Analyzer::act(Operation *op) {
  // Each use of a value that cannot be is in code that cannot run.
  SmallVector<Any, 4> in;
  for (Value operand : op->getOperands())
    in.push_back(afterLoads(op, operand, at(operand)));
  if (llvm::is_contained(in, nullptr))
    return false;
  if (record && isa<z::Prop, z::Setprop>(op)) {
    if (!*objects || program.shapeless)
      unknownMemory(true);
    else
      for (auto cell : objects->within(0, MemoryBytes - 1))
        if (in[1]->contains(cell.number) &&
            (!cell.object || in[0]->contains(cell.object)))
          observe(op, {cell.address, cell.address, 0, cell.size});
  }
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
        int at = globals + 2 * (op.getVariable() - FirstGlobal);
        if (at >= 0 && at + 1 < MemoryBytes)
          observe(op, {at, at, 0, 2});
        name(&Program::variables, int(op.getVariable()));
        Version *version = links[op].front().from;
        for (Version *from : {version, stray[op.getVariable()]}) {
          if (isFirst(op, from)) {
            results[from].push_back(op.getValue());
            from->isRead = true;
          }
          give(op.getValue(), from->value);
        }
        if (loose.held[op.getVariable()])
          give(op.getValue(), sets.all);
        return true;
      })
      .Case([&](z::Set op) {
        assign(op, op.getVariable(), in[0], true);
        return true;
      })
      .Case([&](z::Pop op) {
        Value def = first(op->getResult(0));
        give(op->getResult(0), def != op->getResult(0) ? at(def) : sets.all);
        return true;
      })
      .Case([&](z::Getvar op) {
        if (record && in[0]->few.empty())
          record->blocked.set(globals,
                              std::min(globals + GlobalBytes, MemoryBytes));
        name(&Program::variables, in[0]->few);
        Any made = in[0]->few.empty() ? sets.all : nullptr;
        for (int number : in[0]->few) {
          unsigned n = uint8_t(number);
          blockGlobal(n);
          made = sets.join(made, n ? valueOf(op, n) : sets.all);
        }
        give(op.getValue(), made);
        return true;
      })
      .Case([&](z::Setvar op) {
        ArrayRef<int> few = in[0]->few;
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
          assign(op, n, in[1], few.size() == 1);
        return true;
      })
      .Case<z::Loadb, z::Loadw>([&](auto op) {
        accesses[op] = {in[0], in[1], isOpen(op)};
        int width = isa<z::Loadw>(op) ? 2 : 1;
        auto found = fields.find(op);
        if (found == fields.end() || in[1]->few.size() < 2) {
          if (found != fields.end() && !found->second.parts.empty()) {
            found->second.parts.clear();
            change(found->second, true);
          }
          give(op.getValue(), load(op, 0, in[0], in[1], width));
          return true;
        }
        Any joined = nullptr;
        SmallVector<std::pair<Any, Any>, 0> parts;
        for (int n : in[1]->few) {
          Any index = sets.of(n);
          Any value = load(op, 0, in[0], index, width);
          parts.emplace_back(index, value);
          joined = sets.join(joined, value);
        }
        if (found->second.parts != parts) {
          found->second.parts = std::move(parts);
          change(found->second, true);
        }
        give(op.getValue(), joined);
        return true;
      })
      .Case<z::Storeb, z::Storew>([&](auto op) {
        accesses[op] = {in[1], in[2], isOpen(op)};
        int width = isa<z::Storew>(op) ? 2 : 1;
        if (Operation *source = copies.lookup(op)) {
          const auto &parts = read(fields[source]).parts;
          // A strong update of a global requires a unique destination.
          auto where = span(in[1], in[2], width);
          if (!parts.empty() && where &&
              (where->last() < globals ||
               where->low >= globals + GlobalBytes)) {
            for (auto [index, value] : parts)
              if (value && in[2]->contains(index->low))
                store(op, 1, in[1], index, width, value, false);
            return true;
          }
        }
        store(op, 1, in[1], in[2], width, in[0]);
        return true;
      })
      .Case([&](z::Scan op) {
        // The bytes that it reads.
        int most = in[2]->high * (in[3]->high & 127) - 1;
        bool known = in[2]->low >= 0 && in[3]->low == in[3]->high;
        if (!known || most >= 0)
          accesses[op] = {in[1], known ? sets.range(0, most, 1) : sets.all,
                          isOpen(op)};
        if (record && (!known || in[2]->high)) {
          int width = (in[3]->high & 128) ? 2 : 1;
          int stride = in[3]->high & 127;
          auto area =
              known ? span(in[1],
                           sets.range(0, (in[2]->high - 1) * stride, stride), 1)
                    : std::nullopt;
          if (area && area->high + width <= MemoryBytes) {
            area->width = width;
            area->mark(record->blocked);
          } else
            unknownMemory(false);
        }
        give(op.getAddress(), scan(op, in[0], in[1], in[2], in[3]));
        return true;
      })
      .Case([&](z::Copy op) {
        Any sizes = in[2];
        int size = std::max(std::abs(sizes->low), std::abs(sizes->high));
        if (size == 0)
          return true;
        bool isEven = sizes->low % 2 == 0 && sizes->stride % 2 == 0;
        // An arbitrary word count doubled to bytes has no known end either.
        bool open =
            sets.with(sizes, nullptr) ==
            (isEven ? sets.range(INT16_MIN, INT16_MAX - 1, 2) : sets.anywhere);
        auto write = [&](unsigned which, Any to, bool sure) {
          bool clears = which == 0;
          // A copy forwards can repeat a byte of its own, which parts words.
          int width = isEven && (clears || sizes->low >= 0) ? 2 : 1;
          Any cells = open ? sets.all : sets.range(0, size / width - 1, 1);
          Any value = clears ? sets.of(0)
                      : open ? sets.all
                             : load(op, 0, in[0], cells, width);
          if (value)
            store(op, which, to, cells, width, value,
                  sure && sizes->low == sizes->high);
        };
        Any to = sets.without(in[1], 0);
        if (in[1]->contains(0))
          write(0, in[0], !to);
        if (to && open)
          unknownMemory(false);
        if (to)
          write(1, to, to == in[1]);
        return true;
      })
      .Case([&](z::Line op) {
        int letters = fillText(op, in[0]);
        if (Any words = sets.without(in[1], 0))
          fillTokens(op, words, sets.of(0), false, letters);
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
        if (read(program).printsToMemory)
          forget(op);
        return true;
      })
      .Case([&](z::Sys op) {
        system(op);
        other();
        return true;
      })
      .Case([&](z::Prop op) {
        give(op.getValue(), property(op, in[0], in[1]));
        return true;
      })
      .Case([&](z::Propaddr op) {
        Any made = nullptr;
        if (hasObjects(op)) {
          auto [ids, fields, addresses] = objects->present(sets, in[0], in[1]);
          made = addresses;
          auto &relation = present[op];
          give(relation[0], ids);
          give(relation[1], fields);
          for (int number : in[1]->few)
            made = sets.join(made, objects->address(sets, in[0], number));
        }
        give(op.getValue(), made ? made : sets.all);
        return true;
      })
      .Case<z::Setattr, z::Insert, z::Remove, z::Setprop>([&](Operation *op) {
        // What it writes to depends on the tables of the file.
        if (!*objects || (isa<z::Setprop>(op) && !read(cells).spans.empty() &&
                          !hasObjects(op)))
          loseTables();
        if (!assume(op, Tables))
          forget(op);
        else if (auto store = dyn_cast<z::Setprop>(op)) {
          Any updated = update(store, in[2]);
          for (int number = 1; number <= objects->numbers(); ++number)
            if (in[1]->contains(number))
              objects->each(in[0], number, false,
                            [&](const z::Objects::Cell &cell) {
                              writeProperty(cell, updated);
                            });
        }
        return true;
      })
      .Case([&](func::CallOp op) {
        return call(op, names.lookup(op.getCalleeAttr().getAttr()), nullptr,
                    llvm::to_vector(op.getOperands()), 0, false);
      })
      .Case([&](z::Dispatch op) {
        return dispatch(op, op.getAddress(), op.getArguments());
      })
      .Case([&](func::ReturnOp op) {
        if (isFirst(op, nullptr))
          for (const Edge &link : links[op])
            follow(link);
        Callee &own = callees[numbers[op->getParentOfType<func::FuncOp>()]];
        loosen(links[op], loose.held);
        Variables left = loose.written;
        for (Version *exit : own.exit)
          if (exit)
            left.reset(exit->variable);
        change(own.result, grow(own.looseOut, left));
        give(own.result, in[0]);
        return false;
      })
      .Case([&](z::Throw op) {
        for (unsigned function : catching) {
          if (isFirst(op, &callees[function]))
            for (const Edge &link : links[op])
              if (Version *exit = callees[function].exit[link.from->variable])
                connect({Edge::Thrown, 0, link.from, exit});
          for (Version *exit : callees[function].exit)
            if (exit && loose.held[exit->variable])
              loosen(exit);
          give(callees[function].result, in[0]);
        }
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
        branch(op);
        return false;
      })
      .Default([&](Operation *op) {
        if (!isMemoryEffectFree(op) &&
            !isa<z::Pop, z::Push, z::RandomOp, z::Arguments, z::Catch, z::Attr,
                 z::Parent, z::Sibling, z::Child, z::Propnext, z::Proplen>(op))
          forget(op);
        if (solving && op->getNumResults() == 1 &&
            isa<InferIntRangeInterface>(op) &&
            cycles->limits(op->getResult(0))) {
          pending.insert({op, here});
          return read(stateOf(op->getResult(0))).value() != nullptr;
        }
        other();
        return true;
      });
}

void Analyzer::visit(unsigned place) {
  ++visits;
  here = place;
  if (place >= blocks.size()) {
    Gate *gate = &gates[(place - blocks.size()) / 2];
    bool enters = place == gate->enters;
    const llvm::BitVector &targets =
        gate->open ? read(program).named : gate->targets;
    for (unsigned function : targets.set_bits()) {
      Callee &to = callees[function];
      if (!enters) {
        Any back = read(to.result).any;
        if (back && isFirst(gate, &to, true)) {
          for (Version *exit : gate->exit)
            if (exit && to.exit[exit->variable])
              connect({Edge::Along, 0, to.exit[exit->variable], exit});
            else if (exit)
              join(exit, nullptr, nullptr, true);
        }
        if (back)
          change(gate->result, grow(gate->looseOut, to.looseOut));
        give(gate->result, back);
        continue;
      }
      if (isFirst(gate, &to)) {
        for (Version *entry : gate->entry)
          if (entry && to.entry[entry->variable])
            connect({Edge::Into, 0, entry, to.entry[entry->variable]});
      }
      SmallVector<Any> arguments;
      for (unsigned n = 0; n < functions[function].getNumArguments(); ++n) {
        Any any = gate->passed[n];
        if (n >= gate->fewest)
          any = sets.join(any, initial(function, n));
        arguments.push_back(any);
      }
      enter(function, arguments);
    }
    if (enters)
      again(gate->enters + 1);
    return settle();
  }
  loose = looseAt[place];
  runLoop(blocks[place]);
  for (Operation &op : *blocks[place])
    if (!step(&op))
      break;
  settle();
}

//===----------------------------------------------------------------------===//
// Facts
//===----------------------------------------------------------------------===//

z::Ends Analyzer::ends() {
  std::set<int> bounds = {staticEnd};
  bounds.insert({globals, lastGlobal});
  int dictionary = uint16_t(wordAt(8));
  int dictionaryEnd = 0;
  if (dictionary >= HeaderBytes && dictionary + 1 < staticEnd) {
    int size = dictionary + 1 + byteAt(dictionary);
    bounds.insert(dictionary);
    if (size + 2 < staticEnd) {
      dictionaryEnd = size + 3 + byteAt(size) * std::abs(wordAt(size + 1));
      bounds.insert(dictionaryEnd);
    }
  }
  for (func::FuncOp function : functions)
    if (auto address = function->getAttrOfType<IntegerAttr>("z.address");
        address && reached.contains(&function.front()))
      bounds.insert(address.getInt());
  if (*objects)
    objects->bounds([&](int address) { bounds.insert(address); });
  if (!options.assumed.contains(Tables))
    bounds.clear();
  auto constant = [&](int address, int width) -> std::optional<int> {
    if (address < dynamicEnd || address + width > staticEnd)
      return std::nullopt;
    return width == 2 ? wordAt(address) : byteAt(address);
  };
  // A vector immediately followed by the counted blocks it indexes.
  // Blocks are either packed or individually rounded to whole words.
  SmallVector<int> records;
  for (const auto &entry : loops) {
    auto shape = entry.second.layout();
    if (!shape)
      continue;
    auto *load = shape->count->getOperand(0).getDefiningOp();
    if (!isa_and_present<z::Loadw>(load))
      continue;
    auto it = accesses.find(load);
    if (it == accesses.end() || it->second.open || !it->second.base)
      continue;
    Any base = it->second.base;
    int start = uint16_t(base->low);
    if (base->low != base->high || start < dynamicEnd || start + 2 > staticEnd)
      continue;
    int first = uint16_t(wordAt(start));
    if (first <= start || first > staticEnd || (first - start) % 2)
      continue;
    size_t before = records.size();
    int width = isa<z::Loadb>(shape->count) ? 1 : 2;
    int64_t next = first;
    std::optional<bool> padded;
    for (int slot = start; slot < first; slot += 2) {
      if (next != uint16_t(wordAt(slot)) || next + width > staticEnd)
        break;
      int count = width == 1 ? byteAt(next) : wordAt(next);
      if (count <= 0 || shape->first < width)
        break;
      int64_t end = next + shape->first + int64_t(count) * shape->stride;
      if (end > staticEnd)
        break;
      if ((end - next) % 2) {
        if (!padded && slot + 2 < first)
          padded = uint16_t(wordAt(slot + 2)) == end + 1;
        if (padded.value_or(false)) {
          if (end == staticEnd || byteAt(end))
            break;
          ++end;
        }
      }
      records.push_back(next);
      next = end;
    }
    if (records.size() - before != size_t((first - start) / 2))
      records.resize(before);
  }
  return z::Ends(
      {*objects,
       {bounds.begin(), bounds.end()},
       constant,
       [&](Block *block, Value value) { return testsOf(block, value); },
       version,
       dictionaryEnd,
       [&](int word) { return packed.contains(word); }},
      accesses, records);
}

Attribute Analyzer::fact(Any any) {
  MLIRContext *context = module.getContext();
  Attribute &made = facts[any];
  if (made)
    return made;
  if (!any || (any->all().empty() && any->low == z::Least &&
               any->high == z::Most && any->stride == 1))
    return made = UnitAttr::get(context);
  if (!any->all().empty())
    return made =
               z::NumbersAttr::get(context, SmallVector<int32_t>(any->all()));
  return made = z::RangeAttr::get(context, any->low, any->high, any->stride);
}

SmallVector<Operation *> Analyzer::dispatches(bool open) {
  // Nothing waits for what is read here.
  llvm::SaveAndRestore<bool> done(writing, true);
  SmallVector<Operation *> all;
  module.walk([&](z::Dispatch op) {
    if (!reached.contains(op->getBlock()))
      return;
    here = order.lookup(op->getBlock());
    Any address = at(op.getAddress());
    if (address && address->all().empty() == open)
      all.push_back(op);
  });
  return all;
}

void Analyzer::tell(const z::Ends &tables,
                    function_ref<bool(Operation &, const z::Facts &)> act) {
  if (options.globals)
    finish();
  writing = true;
  used.insert(Legal);
  MLIRContext *context = module.getContext();
  for (auto [number, function] : llvm::enumerate(functions)) {
    DenseMap<Block *, SmallVector<Attribute, 0>> globals;
    if (options.globals)
      eachStart(number, [&](Block &block, const Versions &start) {
        for (unsigned n = FirstGlobal; n < VariableCount; ++n)
          globals[&block].push_back(
              fact(!program.variables.test(n) ? nullptr
                   : looseAt[order.lookup(&block)].held[n]
                       ? sets.all
                       : sets.join(start[n]->value, stray[n]->value)));
      });
    for (Block &block : function.getBody()) {
      here = order.lookup(&block);
      bool goesOn = reached.contains(&block);
      if (goesOn)
        loose = looseAt[here];
      for (Operation &op : block) {
        told = {};
        if (&op == &block.front())
          told.globals = std::move(globals[&block]);
        reasons.clear();
        origins.clear();
        written.clear();
        within.clear();
        SmallVector<Any> in;
        for (Value operand : op.getOperands())
          in.push_back(goesOn ? at(operand) : nullptr);
        told.live = goesOn && !llvm::is_contained(in, nullptr);
        goesOn = told.live && step(&op);
        if (told.live) {
          for (Value value : op.getResults())
            told.out.push_back(fact(stateOf(value).any));
          auto access = accesses.find(&op);
          Any base = access == accesses.end() ? nullptr : access->second.base;
          auto ends = base ? endsOf(&tables, &op, base) : ArrayRef<z::End>();
          if (base && isa<z::Loadb, z::Loadw, z::Storeb, z::Storew>(op)) {
            // Dominating loads may have excluded sentinels from the cursor.
            in[in.size() - 2] = base;
            in.back() = access->second.index;
            project(&op, in[in.size() - 2], in.back(), ends);
          }
          for (auto [operand, any] : llvm::zip(op.getOperands(), in))
            told.in.push_back(fact(afterStores(&op, operand, any)));
          for (const z::End &end : ends) {
            stays(&op, base->from, end.why);
            within.push_back(z::EndAttr::get(context, end.why, end.start,
                                             end.end, end.least, end.most));
          }
        }
        if (!act(op, told) && !told.live)
          break;
      }
    }
  }
}

ArrayAttr Analyzer::assumptions() {
  SmallVector<Attribute> all;
  for (StringRef what : used)
    all.push_back(StringAttr::get(module.getContext(), what));
  return ArrayAttr::get(module.getContext(), all);
}

/// Evaluate the deterministic prefix from the file image. A result describes
/// only the first visit, since a dispatch can call even the entry routine.
void Analyzer::startup(Solution &solution) {
  auto entry = module->getAttrOfType<FlatSymbolRefAttr>("z.entry");
  auto image = module->getAttrOfType<DenseIntElementsAttr>("z.bytes");
  if (!entry || !image || image.size() < HeaderBytes ||
      !names.count(entry.getAttr()))
    return;
  unsigned first = names.lookup(entry.getAttr());
  auto function = functions[first];
  if (function.getNumArguments() || function.isExternal())
    return;
  int end = std::min<int>(MemoryBytes, image.size());
  int extension = version < 5 ? 0 : uint16_t(wordAt(0x36));
  SmallVector<uint8_t> memory(bytes.begin(), bytes.begin() + end);
  struct Frame {
    Operation *pc;
    DenseMap<Value, uint16_t> values;
    explicit Frame(func::FuncOp f) : pc(&f.front().front()) {}
  };
  std::vector<Frame> stack;
  stack.emplace_back(function);
  // Bound work by the size of the input even for a nonterminating prefix.
  size_t remaining = image.size();
  Builder builder(module.getContext());
  while (remaining--) {
    auto &[pc, env] = stack.back();
    Operation *op = pc;
    SmallVector<uint16_t> in;
    for (Value operand : op->getOperands()) {
      auto it = env.find(operand);
      if (it == env.end())
        return;
      in.push_back(it->second);
    }
    if (isa<cf::BranchOp, cf::CondBranchOp>(op)) {
      unsigned edge = isa<cf::CondBranchOp>(op) && !in.front();
      Block *dest = op->getSuccessor(edge);
      auto args = cast<BranchOpInterface>(op).getSuccessorOperands(edge);
      SmallVector<uint16_t> next;
      for (unsigned i = 0; i < dest->getNumArguments(); ++i)
        next.push_back(env.lookup(args[i]));
      for (auto [arg, value] : llvm::zip(dest->getArguments(), next))
        env[arg] = value;
      pc = &dest->front();
      continue;
    }
    if (auto call = dyn_cast<func::CallOp>(op)) {
      auto target = names.find(call.getCalleeAttr().getAttr());
      if (target == names.end())
        return;
      auto to = functions[target->second];
      if (to.isExternal() || to.getNumArguments() != in.size() ||
          call.getNumResults() != 1)
        return;
      Frame frame(to);
      for (auto [arg, value] : llvm::zip(to.getArguments(), in))
        frame.values[arg] = value;
      stack.push_back(std::move(frame));
      continue;
    }
    if (isa<func::ReturnOp>(op)) {
      if (stack.size() == 1 || in.size() != 1)
        return;
      stack.pop_back();
      Frame &caller = stack.back();
      caller.values[caller.pc->getResult(0)] = in.front();
      caller.pc = caller.pc->getNextNode();
      continue;
    }
    pc = op->getNextNode();
    if (auto c = dyn_cast<arith::ConstantIntOp>(op)) {
      if (c.getType().getIntOrFloatBitWidth() > 16)
        return;
      env[c.getResult()] = c.value();
      continue;
    }
    if (isa<arith::AddIOp, arith::SubIOp, arith::MulIOp, arith::CmpIOp,
            arith::AndIOp, arith::OrIOp, arith::XOrIOp>(op)) {
      if (!op->getOperand(0).getType().isInteger(16))
        return;
      Any value = numbersOf(
          op, {sets.of(int16_t(in[0])), sets.of(int16_t(in[1]))}, false);
      if (!value || value->low != value->high)
        return;
      env[op->getResult(0)] = value->low;
      continue;
    }
    int width = isa<z::Loadb, z::Storeb>(op) ? 1 : 2;
    int at;
    if (auto global = globalOf(op); global && isa<z::Get, z::Set>(op))
      at = globals + 2 * (*global - FirstGlobal);
    else if (isa<z::Loadb, z::Loadw, z::Storeb, z::Storew>(op))
      at = uint16_t(in[in.size() - 2] + width * in.back());
    else
      return;
    if (at < HeaderBytes || at + width > end ||
        (extension && at + width > extension &&
         at < extension + ExtensionBytes))
      return;
    if (!op->getNumResults() && at + width > dynamicEnd)
      return;
    if (!isa<z::Get, z::Set>(op) && !solution.get(op, "z.start_address")) {
      NamedAttrList attrs(solution.lookup(op));
      attrs.append("z.start_address", builder.getI32IntegerAttr(at));
      solution.put(op, attrs);
    }
    if (op->getNumResults())
      env[op->getResult(0)] =
          width == 1 ? memory[at] : (memory[at] << 8) | memory[at + 1];
    else {
      memory[at + width - 1] = in.front();
      if (width == 2)
        memory[at] = in.front() >> 8;
    }
  }
}

void Analyzer::collect(const z::Ends &tables, Solution &solution) {
  record = &solution.memory;
  Builder builder(module.getContext());
  if (!program.lost)
    tell(tables, [&](Operation &op, const z::Facts &told) {
      NamedAttrList attrs;
      if (!told.globals.empty())
        attrs.append("z.globals", builder.getArrayAttr(told.globals));
      if (!told.live) {
        attrs.append("z.never", builder.getUnitAttr());
        solution.put(&op, attrs);
        return false;
      }
      auto write = [&](StringRef name, ArrayRef<Attribute> all) {
        if (!llvm::all_of(all, llvm::IsaPred<UnitAttr>))
          attrs.append(name, builder.getArrayAttr(all));
      };
      if (!isa<arith::ConstantOp>(op)) {
        write("z.in", told.in);
        write("z.out", told.out);
      }
      if (told.complete)
        attrs.append("targets", builder.getArrayAttr(told.targets));
      for (auto [name, all] : {std::pair("z.ends", &within),
                               {"z.assumes", &reasons},
                               {"z.from", &origins},
                               {"z.apart", &written}})
        if (!all->empty())
          attrs.append(name, builder.getArrayAttr(*all));
      solution.put(&op, attrs);
      return true;
    });
  record = nullptr;
  if (!program.lost)
    startup(solution);
  NamedAttrList attrs;
  attrs.append("z.assumes", assumptions());
  solution.put(module, attrs);
}

//===----------------------------------------------------------------------===//
// The pass
//===----------------------------------------------------------------------===//

struct Slots {
  explicit Slots(ModuleOp module) {
    auto slots = module.walk([](PromotableAllocationOpInterface op) {
      return op.getPromotableSlots().empty() ? WalkResult::advance()
                                             : WalkResult::interrupt();
    });
    promotable = slots.wasInterrupted();
  }
  bool promotable;
};

/// Keep the standalone pass and the recovery pipeline on the same options.
template <class Base> struct Settings : Base {
  Settings() = default;
  Settings(const Settings &other) : Base(other) {}
  template <class Other> explicit Settings(const Other &options) {
    assumed = ArrayRef<std::string>(options.assumed);
    open = ArrayRef<unsigned>(options.open);
    globals = options.globals.getValue();
    basis = options.basis.getValue();
    reverse = options.reverse.getValue();
    closed = options.closed.getValue();
    leaveOut = options.leaveOut.getValue();
    trace = options.trace.getValue();
  }
  LogicalResult emit(ModuleOp module, const Solution &solution,
                     const z::Roles *roles = nullptr,
                     DominanceInfo *dominance = nullptr,
                     const z::Equals *equals = nullptr) {
    unsigned changed = solution.annotate(module);
    if (trace)
      llvm::errs() << "z-analyze changed=" << changed << "\n";
    if (facts.empty())
      return success();
    z::Told told{{},      {open.begin(), open.end()},
                 globals, basis && leaveOut.empty(),
                 roles,   dominance,
                 equals};
    for (const std::string &name : assumed)
      if (name != leaveOut && (leaveOut != "ALL" || name == Found))
        told.assumed.push_back(name);
    llvm::sort(told.assumed);
    llvm::sort(told.open);
    return z::writeFacts(module, facts, told, solution);
  }

  typename Base::template ListOption<std::string> assumed{
      *this, "assume", llvm::cl::desc("The assumptions that facts may rest on"),
      llvm::cl::list_init<std::string>({Tables.str(), Bounds.str(), Named.str(),
                                        Referred.str(), Found.str(),
                                        Interrupt.str(), Next.str()})};
  typename Base::template ListOption<unsigned> open{
      *this, "open",
      llvm::cl::desc("The instructions of which nothing is assumed")};
  typename Base::template Option<bool> globals{
      *this, "globals", llvm::cl::desc("Write the globals at each block"),
      llvm::cl::init(false)};
  typename Base::template Option<bool> reverse{
      *this, "reverse",
      llvm::cl::desc("Visit in the reverse order, to test that facts stay"),
      llvm::cl::init(false)};
  typename Base::template Option<bool> basis{
      *this, "basis", llvm::cl::desc("Write which assumptions each fact needs"),
      llvm::cl::init(false)};
  typename Base::template Option<std::string> leaveOut{
      *this, "without",
      llvm::cl::desc("Go on without this assumption, or `ALL`, and write what "
                     "still holds, to test the needs of facts")};
  typename Base::template Option<bool> closed{
      *this, "closed",
      llvm::cl::desc("Fail if one more visit finds more, to test the runs"),
      llvm::cl::init(false)};
  typename Base::template Option<bool> trace{
      *this, "trace",
      llvm::cl::desc("Report worklist visits and solver restarts")};
  typename Base::template Option<std::string> facts{
      *this, "facts",
      llvm::cl::desc("Also write the facts to a file of this name")};
};

struct Recovery : Settings<PassPipelineOptions<Recovery>> {
  Recovery() {
    globals = true;
    basis = true;
  }
};

struct Analyze : Settings<PassWrapper<Analyze, OperationPass<ModuleOp>>> {
  MLIR_DEFINE_EXPLICIT_INTERNAL_INLINE_TYPE_ID(Analyze)

  Analyze() = default;
  explicit Analyze(const Recovery &options)
      : Settings(options), deferExport(true) {}
  Analyze(const Analyze &other)
      : Settings(other), deferExport(other.deferExport) {}
  bool deferExport = false;

  StringRef getArgument() const final { return "z-analyze"; }
  StringRef getDescription() const final {
    return "Find what the values and globals of a story can be";
  }

  /// Solve the coupled worklist and compute the basis on the completed run.
  LogicalResult analyze(ModuleOp module, const Options &options,
                        Solution &solution) {
    // A write that only the analysis finds has no place in the order of the
    // run that finds it, so the next one has the places.
    Strays strays;
    const bool cached = getCachedAnalysis<Structure>().has_value();
    const auto &structure = getAnalysis<Structure>();
    unsigned solves = 0, writes = 0, refinements = 0, rollbacks = 0, visits = 0;
    auto report = llvm::scope_exit([&] {
      if (trace)
        llvm::errs() << "z-analyze structure=" << (cached ? "reused" : "new")
                     << " solves=" << solves << " writes=" << writes
                     << " refinements=" << refinements
                     << " rollbacks=" << rollbacks << " visits=" << visits
                     << "\n";
    });
    z::Ends ends, previous;
    bool refine = options.assumed.contains(Next);

    Strays without;
    llvm::DenseSet<Operation *> whole;
    for (;;) {
      // What the run before this one had is in pieces that few others fit in.
      malloc_trim(0);
      ++solves;
      Analyzer analyzer(module, options, strays, &ends, structure);
      auto count = llvm::scope_exit([&] { visits += analyzer.visits; });
      if (failed(analyzer.solve()))
        return failure();
      if (strays != analyzer.found() && !analyzer.isLost()) {
        ++writes;
        strays = analyzer.found();
        continue;
      }
      // A newly resolved base can expose a write to a dispatch table.
      // Replay the last accepted bounds without retaining a second solver.
      if (refine && refinements &&
          (analyzer.isLost() ||
           llvm::any_of(analyzer.dispatches(true),
                        [&](auto *op) { return whole.contains(op); }))) {
        ++rollbacks;
        std::swap(ends, previous);
        strays = std::move(without);
        refine = false;
        continue;
      }
      if (refine && !analyzer.isLost()) {
        auto next = analyzer.ends();
        if (next.refine(ends)) {
          ++refinements;
          previous = std::move(ends);
          ends = std::move(next);
          without = strays;
          whole.insert_range(analyzer.dispatches(false));
          continue;
        }
      }
      // Keep the independently inferred bounds as diagnostics even when
      // applying the first set would lose a dispatch.
      const auto &tables = rollbacks && refinements == 1 ? previous : ends;
      if (!leaveOut.empty()) {
        if (failed(goOn(analyzer, assumedWithout(options, leaveOut))))
          return failure();
        analyzer.collect(leaveOut == "ALL" || leaveOut == Next ? z::Ends()
                                                               : tables,
                         solution);
        return success();
      }
      if (!basis) {
        analyzer.collect(tables, solution);
        return check(analyzer);
      }
      const State state = analyzer.state();
      analyzer.collect(tables, solution);
      return findNeeds(module, options, analyzer, state, tables, solution);
    }
  }

  /// All assumptions but one, or for `ALL` none but `FOUND`.
  static llvm::StringSet<> assumedWithout(const Options &options,
                                          StringRef what) {
    llvm::StringSet<> assumed;
    for (StringRef name : options.assumed.keys())
      if (what == "ALL" ? name == Found : name != what)
        assumed.insert(name);
    return assumed;
  }

  LogicalResult check(Analyzer &analyzer) {
    if (closed && !analyzer.isClosed())
      return getOperation().emitError("a visit finds more after the run");
    return success();
  }

  LogicalResult goOn(Analyzer &analyzer, const llvm::StringSet<> &assumed) {
    analyzer.goOn(assumed);
    return check(analyzer);
  }

  /// Go on from the completed run without each of the assumptions that it used,
  /// and without all but `FOUND`.
  LogicalResult findNeeds(ModuleOp module, const Options &options,
                          Analyzer &analyzer, const State &state,
                          const z::Ends &ends, Solution &solution) {
    auto name = [&](StringRef what) {
      return StringAttr::get(&getContext(), what);
    };
    auto used = solution.get<ArrayAttr>(module, "z.assumes");
    // Then nothing is known.
    if (used.empty())
      return success();
    SmallVector<std::pair<int8_t, StringRef>> runs = {{z::Proven, "ALL"}};
    for (auto [place, what] : llvm::enumerate(z::Assumptions))
      if (llvm::is_contained(used, name(what)))
        runs.push_back({int8_t(1 << place), what});
    z::Needs needs(module, solution);
    SmallVector<NamedAttribute> all;
    for (auto [bit, what] : runs) {
      analyzer.restore(state);
      llvm::StringSet<> assumed = assumedWithout(options, what);
      if (failed(goOn(analyzer, assumed)))
        return failure();
      needs.start(bit);
      if (analyzer.isLost())
        needs.lookAtNothing();
      else
        analyzer.tell(assumed.contains(Next) ? ends : z::Ends(),
                      [&](Operation &op, const z::Facts &told) {
                        return needs.look(op, told);
                      });
      all.emplace_back(name(what), analyzer.assumptions());
    }
    auto least = cast<ArrayAttr>(all.front().getValue());
    needs.write(llvm::is_contained(least, name(Found)));
    NamedAttrList attrs(solution.lookup(module));
    attrs.append("z.without", DictionaryAttr::get(&getContext(), all));
    solution.put(module, attrs);
    return success();
  }

  void runOnOperation() override {
    Options options;
    for (const std::string &name : assumed)
      options.assumed.insert(name);
    options.open.insert(open.begin(), open.end());
    options.globals = globals;
    options.reverse = reverse;
    ModuleOp module = getOperation();
    Solution::Key key{{assumed.begin(), assumed.end()},
                      {open.begin(), open.end()},
                      globals,
                      reverse,
                      basis,
                      closed,
                      leaveOut};
    auto cached = getCachedAnalysis<Solution>();
    if (cached && cached->get().key == key) {
      if (trace)
        llvm::errs()
            << "z-analyze solution=reused solves=0 visits=0 changed=0\n";
      markAllAnalysesPreserved();
    } else {
      Solution fresh(module);
      if (failed(analyze(module, options, fresh))) {
        signalPassFailure();
        return;
      }
      fresh.key = std::move(key);
      getAnalysis<Solution>() = std::move(fresh);
      markAnalysesPreserved<DominanceInfo, Structure, Slots, Solution>();
    }
    if (!deferExport && failed(emit(module, getAnalysis<Solution>())))
      signalPassFailure();
  }
};

/// The nested function manager invalidates analyses of the enclosing module.
/// Skip it when there are no slots left, so subsequent solves can reuse them.
struct Prepare : PassWrapper<Prepare, OperationPass<ModuleOp>> {
  MLIR_DEFINE_EXPLICIT_INTERNAL_INLINE_TYPE_ID(Prepare)

  Prepare() { pipeline.addNestedPass<func::FuncOp>(createMem2Reg()); }

  void getDependentDialects(DialectRegistry &registry) const override {
    pipeline.getDependentDialects(registry);
  }

  void runOnOperation() override {
    if (!getAnalysis<Slots>().promotable)
      markAllAnalysesPreserved();
    else if (failed(runPipeline(pipeline, getOperation())))
      signalPassFailure();
  }

  OpPassManager pipeline{ModuleOp::getOperationName()};
};

/// Export reads the same solution as the backward analysis.
struct Export : Settings<PassWrapper<Export, OperationPass<ModuleOp>>> {
  MLIR_DEFINE_EXPLICIT_INTERNAL_INLINE_TYPE_ID(Export)

  explicit Export(const Recovery &options) : Settings(options) {
    facts = options.facts.getValue();
  }
  Export(const Export &other) : Settings(other) {}

  void runOnOperation() override {
    const z::Roles *roles = nullptr;
    if (!facts.empty()) {
      bool cached = getCachedAnalysis<z::Roles>().has_value();
      roles = &getAnalysis<z::Roles>();
      if (trace)
        llvm::errs() << "z-recover roles=" << (cached ? "reused" : "new")
                     << " words=" << roles->words.size()
                     << " conflicts=" << roles->conflicts
                     << " visits=" << (cached ? 0 : roles->visits) << "\n";
    }
    if (failed(emit(getOperation(), getAnalysis<Solution>(), roles,
                    &getAnalysis<DominanceInfo>(),
                    &getAnalysis<Structure>().equals)))
      signalPassFailure();
    markAllAnalysesPreserved();
  }
};

} // namespace

void z::registerAnalysis() {
  PassRegistration<Analyze>();
  PassPipelineRegistration<Recovery>(
      "z-recover", "Promote slots, solve values and recover initializer roles",
      [](OpPassManager &pm, const Recovery &options) {
        pm.addPass(std::make_unique<Prepare>());
        pm.addPass(std::make_unique<Analyze>(options));
        pm.addPass(std::make_unique<Export>(options));
      });
}
