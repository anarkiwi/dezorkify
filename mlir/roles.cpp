//===- roles.cpp - Backward requirements on SSA values --------------------===//

#include "roles.h"
#include "basis.h"
#include "callbacks.h"
#include "equal.h"
#include "idioms.h"
#include "mlir/Dialect/ControlFlow/IR/ControlFlowOps.h"
#include "mlir/IR/Dominance.h"
#include "mlir/IR/Matchers.h"
#include "mlir/Pass/AnalysisManager.h"
#include "solution.h"
#include "z.h"
#include <set>

using namespace mlir;

namespace {

enum Role : unsigned {
  Routine = 1,
  Text = 2,
  Table = 4,
  Numeric = 8,
  Object = 16,
  Property = 32,
  AttributeRole = 64,
  Scalar = 0xff,
  WordShift = 8,
  ByteShift = 16,
  WordAccess = 1u << 24,
  Method = 1u << 25,
  TableBase = 1u << 26,
  ReadByte = 1u << 27,
  ReadWord = 1u << 28,
  Address = Routine | Text | Table
};

using Slots = std::array<SmallVector<unsigned, 1>, 2>;

/// Follow only branch operands. An object slot must forward exactly one
/// formal, even when a branch bypasses several substitutions at once.
struct Sources {
  BlockArgument formal;
  std::set<unsigned> globals;
  std::set<Operation *> substitutions;
  Value parentOf;
  bool simple = true;

  bool trace(Value root, unsigned slot) {
    SmallVector<Value> pending{root};
    DenseSet<Value> seen;
    while (!pending.empty()) {
      Value v = pending.pop_back_val();
      if (!seen.insert(v).second)
        continue;
      if (auto read = v.getDefiningOp<z::Get>()) {
        if (read.getVariable() != slot)
          globals.insert(read.getVariable());
        continue;
      }
      if (auto *def = v.getDefiningOp();
          isa_and_nonnull<func::CallOp, z::Loadw>(def)) {
        substitutions.insert(def);
        continue;
      }
      if (auto parent = v.getDefiningOp<z::Parent>()) {
        if (parentOf && parentOf != parent->getOperand(0))
          return false;
        parentOf = parent->getOperand(0);
        continue;
      }
      auto arg = dyn_cast<BlockArgument>(v);
      if (!arg)
        return false;
      Block *block = arg.getOwner();
      if (block->isEntryBlock()) {
        if (formal && formal != arg)
          return false;
        formal = arg;
        continue;
      }
      unsigned edges = 0;
      for (auto edge = block->pred_begin(); edge != block->pred_end(); ++edge) {
        auto branch = dyn_cast<BranchOpInterface>((*edge)->getTerminator());
        if (!branch)
          return false;
        auto incoming = branch.getSuccessorOperands(
            edge.getSuccessorIndex())[arg.getArgNumber()];
        if (!incoming)
          return false;
        pending.push_back(incoming);
        ++edges;
      }
      simple &= v == root && edges == 2;
    }
    return bool(formal);
  }
};

static bool actionIndex(func::FuncOp fn, Value index, unsigned action) {
  Sources sources;
  return sources.trace(index, action) && sources.formal == fn.getArgument(0) &&
         sources.globals.empty() && sources.substitutions.empty() &&
         !sources.parentOf;
}

// A saved global is active at a use if the binding dominates the use
// and the saved value is restored after the binding.
static bool scopedBinding(z::Set set, z::Set restore, DominanceInfo &dom) {
  auto read = restore.getValue().getDefiningOp<z::Get>();
  return read && read.getVariable() == set.getVariable() &&
         restore.getVariable() == set.getVariable() &&
         dom.dominates(read.getOperation(), set) && dom.dominates(set, restore);
}

static Slots objectSlots(func::FuncOp fn) {
  Slots slots;
  struct Binding {
    z::Set store;
    Sources sources;
  };
  std::array<SmallVector<Binding, 1>, 2> candidates;
  DenseMap<unsigned, SmallVector<z::Set, 1>> restores;
  DominanceInfo dominance;
  fn.walk([&](z::Set set) {
    if (auto read = set.getValue().getDefiningOp<z::Get>();
        read && read.getVariable() == set.getVariable())
      restores[set.getVariable()].push_back(set);
  });
  fn.walk([&](z::Set set) {
    Value value = set.getValue();
    if (!isa<BlockArgument>(value) || set.getVariable() < 16)
      return;
    Sources sources;
    if (!sources.trace(value, set.getVariable()) ||
        (sources.formal != fn.getArgument(1) &&
         sources.formal != fn.getArgument(2)))
      return;
    unsigned slot = sources.formal.getArgNumber() - 1;
    if (value == sources.formal) {
      slots[slot].push_back(set.getVariable());
      return;
    }
    // A single shared pronoun has one global alternative. More general
    // substitutions need a saved value spanning the binding and its restore.
    if (!(sources.simple && sources.globals.size() == 1) &&
        !llvm::any_of(restores[set.getVariable()], [&](z::Set restore) {
          return scopedBinding(set, restore, dominance);
        }))
      return;
    candidates[slot].push_back({set, std::move(sources)});
  });
  for (auto &[direct, a] : candidates[0])
    for (auto &[indirect, b] : candidates[1])
      if (a.globals == b.globals && a.substitutions == b.substitutions &&
          !a.parentOf && (!b.parentOf || b.parentOf == direct.getValue())) {
        slots[0].push_back(direct.getVariable());
        slots[1].push_back(indirect.getVariable());
      }
  return slots;
}

/// A use can require any subset of the roles. Copy edges include parameter
/// passing and returns, so a new requirement in a recursive component visits
/// only the values whose set grows.
class Requirements {
  DenseMap<Value, SmallVector<Value, 2>> copies;
  DenseMap<Value, unsigned> roles, direct;
  DenseMap<Operation *, SmallVector<func::ReturnOp, 1>> exits;
  SmallVector<Value> work;
  SymbolTable symbols;

  z::Roles *const source;
  DenseMap<unsigned, Value> cells;
  SmallVector<std::pair<Value, Value>> shared, comparisons;
  DenseMap<unsigned, SmallVector<Value>> stores;

  struct GlobalUses {
    bool arithmetic = false, scan = false;
    SmallVector<unsigned, 1> scalar;
    SmallVector<unsigned, 1> signTests;
  };
  DenseMap<unsigned, GlobalUses> globals;
  bool indirectWrite = false;

  void observe(z::Get read) {
    auto &uses = globals[read.getVariable()];
    for (OpOperand &operand : read.getResult().getUses()) {
      Operation *op = operand.getOwner();
      if (op->getLoc() != read->getLoc())
        continue;
      if (operand.getOperandNumber() != 0) {
        uses.scan |= isa<z::Scan>(op) && operand.getOperandNumber() == 1;
        continue;
      }
      auto loc = dyn_cast<FileLineColLoc>(op->getLoc());
      if (!loc)
        continue;
      bool scalar = isa<arith::MulIOp, z::Div, z::Rem>(op);
      uses.arithmetic |= scalar;
      if (auto print = dyn_cast<z::Print>(op))
        scalar |= print.getKind() == z::PrintKind::Num;
      if (auto cmp = dyn_cast<arith::CmpIOp>(op);
          cmp && (cmp.getPredicate() == arith::CmpIPredicate::slt ||
                  cmp.getPredicate() == arith::CmpIPredicate::sgt)) {
        scalar = true;
        if (literal(cmp.getRhs()) == 0)
          uses.signTests.push_back(loc.getLine());
      }
      if (scalar)
        uses.scalar.push_back(loc.getLine());
    }
  }

  void require(Value v, unsigned mask) {
    if (!v.getType().isInteger(16) ||
        (!source && matchPattern(v, m_Constant())))
      return;
    unsigned &old = roles[v];
    if (mask & ~old) {
      old |= mask;
      work.push_back(v);
    }
  }

  void pass(ValueRange actual, ValueRange formal) {
    for (auto [arg, param] : llvm::zip(actual, formal))
      copies[param].push_back(arg);
  }

  void call(Operation *op, StringRef target, ValueRange args) {
    auto fn = symbols.lookup<func::FuncOp>(target);
    if (!fn || fn.isExternal()) {
      for (Value arg : args)
        require(arg, Numeric);
      return;
    }
    pass(args, fn.getArguments());
    auto [found, inserted] = exits.try_emplace(fn);
    if (inserted)
      for (Block &block : fn.getBody())
        if (auto ret = dyn_cast<func::ReturnOp>(block.getTerminator()))
          found->second.push_back(ret);
    for (auto ret : found->second)
      pass(ret.getOperands(), op->getResults());
  }

public:
  explicit Requirements(ModuleOp module, z::Roles *source = nullptr)
      : symbols(module), source(source) {}

  static int literal(Value v) {
    APInt n;
    return matchPattern(v, m_ConstantInt(&n)) ? int(n.getZExtValue()) : -1;
  }

  /// Match a single callback property on both parser objects and on a
  /// separate global together with its parent. Container callbacks on the
  /// parent of a parser object belong to a different phase.
  int actionProperty(func::FuncOp fn, const Slots &slots,
                     SmallVectorImpl<unsigned> &receivers) {
    std::map<std::pair<unsigned, int>, unsigned> actors;
    std::set<int> properties;
    unsigned objects = 0;
    auto observe = [&](z::Prop prop) {
      int id = literal(prop.getProperty());
      Value receiver = prop.getObject();
      auto parent = receiver.getDefiningOp<z::Parent>();
      auto global =
          (parent ? parent.getObject() : receiver).getDefiningOp<z::Get>();
      for (unsigned i : {0u, 1u}) {
        bool slot =
            global && llvm::is_contained(slots[i], global.getVariable());
        Sources sources;
        bool formal =
            isa<BlockArgument>(receiver) && sources.trace(receiver, 0) &&
            sources.formal == fn.getArgument(i + 1) && !sources.parentOf;
        if (slot || formal) {
          if (!parent) {
            properties.insert(id);
            objects |= 1u << i;
          }
          return;
        }
      }
      if (global)
        actors[{global.getVariable(), id}] |= parent ? 2 : 1;
    };
    fn.walk([&](z::Prop prop) {
      SmallVector<Value> pending{prop.getResult()};
      DenseSet<Value> seen;
      while (!pending.empty()) {
        Value target = pending.pop_back_val();
        if (!seen.insert(target).second)
          continue;
        for (OpOperand &use : target.getUses()) {
          if (auto dispatch = dyn_cast<z::Dispatch>(use.getOwner());
              dispatch && dispatch.getAddress() == target) {
            observe(prop);
            return;
          }
          if (auto call = dyn_cast<func::CallOp>(use.getOwner()))
            if (auto callee = symbols.lookup<func::FuncOp>(call.getCallee());
                callee && !callee.isExternal())
              pending.push_back(callee.getArgument(use.getOperandNumber()));
        }
      }
    });
    if (objects != 3 || properties.size() != 1)
      return 0;
    int id = *properties.begin();
    for (auto [key, mask] : actors)
      if (key.second == id && mask == 3)
        receivers.push_back(key.first);
    return receivers.empty() ? 0 : id;
  }

  void cell(unsigned key, Value value) {
    auto [it, fresh] = cells.try_emplace(key, value);
    if (!fresh)
      shared.emplace_back(it->second, value);
  }

  void visit(Operation *op, const z::Solution &solution) {
    if (auto br = dyn_cast<cf::BranchOp>(op))
      return pass(br.getDestOperands(), br.getDest()->getArguments());
    if (auto br = dyn_cast<cf::CondBranchOp>(op)) {
      pass(br.getTrueDestOperands(), br.getTrueDest()->getArguments());
      return pass(br.getFalseDestOperands(), br.getFalseDest()->getArguments());
    }
    if (auto select = dyn_cast<arith::SelectOp>(op)) {
      copies[select.getResult()] = {select.getTrueValue(),
                                    select.getFalseValue()};
      return;
    }
    if (auto direct = dyn_cast<func::CallOp>(op))
      return call(op, direct.getCallee(), direct.getOperands());
    if (auto dispatch = dyn_cast<z::Dispatch>(op)) {
      if (source)
        direct[dispatch.getAddress()] |= Routine;
      auto targets = solution.get<ArrayAttr>(op, "targets");
      if (targets && !targets.empty()) {
        require(dispatch.getAddress(), Routine);
        for (auto target : targets.getAsRange<FlatSymbolRefAttr>())
          call(op, target.getValue(), dispatch.getArguments());
        return;
      }
      if (source)
        return require(dispatch.getAddress(), Routine);
      if (!targets)
        require(dispatch.getAddress(), Routine | Numeric);
    }
    if (isa<func::ReturnOp>(op))
      return;
    if (source) {
      if (auto set = dyn_cast<z::Setvar>(op)) {
        // Address-taken frames also use setvar for constant local slots.
        int slot = literal(set.getVariable());
        if (slot < 0)
          indirectWrite = true;
        else if (uint8_t(slot) >= 16)
          stores[uint8_t(slot)].push_back(set.getValue());
        return;
      }
      if (isa<z::Push>(op))
        return;
      if (isa<z::Loadw, z::Copy>(op))
        require(op->getOperand(0), WordAccess);
      if (auto read = dyn_cast<z::Get>(op)) {
        observe(read);
        return cell(read.getVariable(), read.getResult());
      }
      if (auto write = dyn_cast<z::Set>(op)) {
        stores[write.getVariable()].push_back(write.getValue());
        return;
      }
      if (isa<z::Parent, z::Sibling, z::Child>(op))
        require(op->getResult(0), Object);
      if (isa<z::Propnext>(op))
        require(op->getResult(0), Property);
      if (isa<z::Prop, z::Setprop>(op)) {
        int p = literal(op->getOperand(1));
        if (p >= 0) {
          if (isa<z::Prop>(op))
            cell(256 + p, op->getResult(0));
          else
            stores[256 + p].push_back(op->getOperand(2));
        }
      }
      if (auto cmp = dyn_cast<arith::CmpIOp>(op);
          cmp && (cmp.getPredicate() == arith::CmpIPredicate::eq ||
                  cmp.getPredicate() == arith::CmpIPredicate::ne)) {
        for (unsigned i : {0u, 1u})
          if (literal(op->getOperand(i)) >= 0) {
            Value subject = op->getOperand(1 - i), arg = op->getOperand(i);
            comparisons.emplace_back(subject, arg);
          }
        return;
      }
    }
    // Null and -1 are sentinels and never relocated.
    if (auto cmp = dyn_cast<arith::CmpIOp>(op);
        cmp && (cmp.getPredicate() == arith::CmpIPredicate::eq ||
                cmp.getPredicate() == arith::CmpIPredicate::ne))
      for (Value operand : op->getOperands()) {
        APInt n;
        if (matchPattern(operand, m_ConstantInt(&n)) &&
            (n.isZero() || n.isAllOnes()))
          return;
      }
    for (auto [i, operand] : llvm::enumerate(op->getOperands())) {
      unsigned role = Numeric;
      if (source && isa<arith::AddIOp, arith::SubIOp, arith::CmpIOp>(op)) {
        // Ordered comparisons constrain the value, not an address literal
        // on the opposite side of the comparison.
        if (isa<arith::CmpIOp>(op))
          direct[operand] |= Numeric;
        continue;
      }
      if ((i == 0 && isa<z::Loadw, z::Loadb, z::Proplen>(op)) ||
          (i == 1 && isa<z::Storew, z::Storeb, z::Scan>(op)) ||
          (i < 2 && isa<z::Line, z::Copy>(op)))
        role = Table;
      if (auto print = dyn_cast<z::Print>(op); print && i == 0) {
        if (print.getKind() == z::PrintKind::String)
          role = Text;
        if (print.getKind() == z::PrintKind::Table)
          role = Table;
      }
      if (source) {
        if (auto sys = dyn_cast<z::Sys>(op);
            sys && sys.getName() == "tokenise" && i < 2)
          role = Table;
        bool stream = i == 1 && isa<z::Sys>(op) &&
                      cast<z::Sys>(op).getName() == "output_stream";
        if (stream || (role == Table && !isa<z::Proplen>(op))) {
          StringRef access = "table-site";
          if (isa<z::Loadb>(op) ||
              (isa<z::Scan>(op) && literal(cast<z::Scan>(op).getForm()) == 1))
            access = "byte-read";
          else if (isa<z::Loadw>(op))
            access = "word-read";
          else if (isa<z::Storew>(op))
            access = "word-write";
          else if (stream && literal(op->getOperand(0)) == 3)
            access = "capture-buffer";
          else if (isa<z::Print>(op) && literal(operand) >= 0)
            source->types[{"printed-table", unsigned(literal(operand)), 0}] =
                Table;
          if (auto loc = dyn_cast<FileLineColLoc>(op->getLoc()))
            source->types[{access, loc.getLine(),
                           isa<z::Storew, z::Storeb>(op) ? 0 : int(i)}] = Table;
        }
        if (role == Table && !isa<z::Proplen>(op)) {
          role |= TableBase;
          if (isa<z::Loadb>(op))
            role |= ReadByte;
          if (isa<z::Loadw>(op))
            role |= ReadWord;
        }
        if (isa<z::Set>(op) || (i == 0 && isa<z::Storew, z::Storeb>(op)) ||
            (i == 2 && isa<z::Setprop>(op)))
          continue;
        if (isa<z::Insert, z::Remove, z::Parent, z::Sibling, z::Child>(op))
          role = Object;
        if (isa<z::Attr, z::Setattr>(op))
          role = i == 0 ? Object : AttributeRole;
        if (isa<z::Prop, z::Setprop, z::Propnext, z::Propaddr>(op))
          role = i == 0 ? Object : Property;
        if (auto print = dyn_cast<z::Print>(op);
            print && print.getKind() == z::PrintKind::Object)
          role = Object;
      }
      if (source && role == Object && i == 0)
        if (auto read = operand.getDefiningOp<z::Get>();
            read && read.getLoc() == op->getLoc())
          if (auto loc = dyn_cast<FileLineColLoc>(op->getLoc()))
            globals[read.getVariable()].scalar.push_back(loc.getLine());
      if (source)
        direct[operand] |= role;
      require(operand, role);
    }
  }

  /// Forward frame definitions only across unambiguous control flow.
  void frame(func::FuncOp fn) {
    auto links = z::frameCopies(fn.getBody());
    for (auto [use, def] : llvm::reverse(links)) {
      copies[use].push_back(def);
      direct[def] |= direct.lookup(use);
    }
  }

  static Operation *previousWrite(Operation *start, Operation *stop = nullptr) {
    Operation *op = start;
    do {
      if (auto prev = op->getPrevNode())
        op = prev;
      else if (auto pred = op->getBlock()->getSinglePredecessor())
        op = pred->getTerminator();
      else
        return nullptr;
    } while (op != start && op != stop && !z::writes(*op));
    return op;
  }

  /// A temporary global is transparent only up to its reaching store.
  static Value stored(Value value) {
    auto read = value.getDefiningOp<z::Get>();
    if (!read)
      return value;
    auto set = dyn_cast_or_null<z::Set>(previousWrite(read));
    return set && set.getVariable() == read.getVariable() ? set.getValue()
                                                          : Value{};
  }

  unsigned routineEdge(Block *pred, Block *block, z::Loadw load) {
    auto branch = dyn_cast<cf::CondBranchOp>(pred->getTerminator());
    if (!branch || branch.getTrueDest() == branch.getFalseDest())
      return 0;
    auto cmp = branch.getCondition().getDefiningOp<arith::CmpIOp>();
    auto match = branch.getTrueDest() == block ? arith::CmpIPredicate::eq
                                               : arith::CmpIPredicate::ne;
    if (!cmp || cmp.getPredicate() != match || literal(cmp.getRhs()) != 2)
      return 0;
    Value result = stored(cmp.getLhs());
    auto call = result ? result.getDefiningOp<func::CallOp>() : nullptr;
    if (!call || !call.getNumOperands())
      return 0;
    auto word = call.getOperand(0).getDefiningOp<z::Loadw>();
    if (!word || word.getBase() != load.getBase() ||
        word.getIndex() != load.getIndex() || previousWrite(call, word) != word)
      return 0;
    Operation *last = previousWrite(branch);
    if (auto set = dyn_cast_or_null<z::Set>(last);
        set && set.getValue() == result)
      last = previousWrite(set);
    if (last != call)
      return 0;
    auto fn = symbols.lookup<func::FuncOp>(call.getCallee());
    if (!fn || fn.isExternal())
      return 0;
    SmallVector<std::array<unsigned, 3>> loads;
    auto sites = z::stringBounds(fn, loads, fn.getArgument(0));
    return sites.size() == 1 ? sites.front()[0] : 0;
  }

  /// Find a routine-class edge on every path to the indexed call.
  unsigned routineGuard(z::Loadw load) {
    SmallVector<Block *> pending{load->getBlock()};
    DenseSet<Block *> seen;
    unsigned guard = 0;
    while (!pending.empty()) {
      Block *block = pending.pop_back_val();
      if (!seen.insert(block).second)
        continue;
      for (Operation &op : *block) {
        if (&op == load)
          break;
        if (!isa<z::Set>(op) && z::writes(op))
          return 0;
      }
      if (block->hasNoPredecessors())
        return 0;
      for (Block *pred : block->getPredecessors()) {
        unsigned pc = routineEdge(pred, block, load);
        if (!pc)
          pending.push_back(pred);
        else if (guard && guard != pc)
          return 0;
        else
          guard = pc;
      }
    }
    return guard;
  }

  /// Bind a returned property address to the actual selector at its call
  /// site. A lookup helper can also serve unrelated reads and writes.
  Value propertySelector(Value base) {
    SmallVector<std::pair<Value, Operation *>> pending{{base, nullptr}};
    DenseSet<std::pair<Value, Operation *>> seen;
    Value selector;
    while (!pending.empty()) {
      auto [value, caller] = pending.pop_back_val();
      value = stored(value);
      if (!value || !seen.insert({value, caller}).second)
        continue;
      if (auto address = value.getDefiningOp<z::Propaddr>()) {
        auto arg = dyn_cast<BlockArgument>(address->getOperand(1));
        if (!arg || !arg.getOwner()->isEntryBlock())
          return {};
        Value actual = caller ? caller->getOperand(arg.getArgNumber()) : arg;
        if (selector && selector != actual)
          return {};
        selector = actual;
      } else if (auto arg = dyn_cast<BlockArgument>(value)) {
        if (!arg.getOwner()->isEntryBlock())
          for (Value incoming : copies.lookup(value))
            pending.emplace_back(incoming, caller);
      } else if (!caller && value.getDefiningOp<func::CallOp>()) {
        for (Value result : copies.lookup(value))
          pending.emplace_back(result, value.getDefiningOp());
      }
    }
    return selector;
  }

  void guardedMethods(ModuleOp module, z::Roles &out) {
    DenseSet<std::pair<Value, Value>> matched;
    module.walk([&](z::Dispatch dispatch) {
      auto load = dispatch.getAddress().getDefiningOp<z::Loadw>();
      if (!load || matched.count({load.getBase(), load.getIndex()}))
        return;
      unsigned pc = routineGuard(load);
      if (!pc)
        return;
      matched.insert({load.getBase(), load.getIndex()});
      Value selector = propertySelector(load.getBase());
      if (!selector)
        return;
      SmallVector<Value> pending{selector};
      DenseSet<Value> seen;
      while (!pending.empty()) {
        Value value = pending.pop_back_val();
        if (!seen.insert(value).second)
          continue;
        if (int id = literal(value); id > 0)
          out.types[{"guarded-method", pc, id}] = Routine;
        else if (auto prop = value.getDefiningOp<z::Prop>()) {
          if (int key = literal(prop.getProperty()); key > 0)
            out.types[{"guarded-selector", pc, key}] = Property;
        } else if (value.getDefiningOp<z::Get>()) {
          if (Value def = stored(value))
            pending.push_back(def);
        } else if (isa<BlockArgument>(value) ||
                   value.getDefiningOp<arith::SelectOp>())
          llvm::append_range(pending, copies.lookup(value));
      }
    });
  }

  /// Scalar, byte-element and word-element demands share the same SSA edges.
  DenseSet<Value> returnedTables() const {
    // A word returned from a table parameter belongs to the actual table
    // at this call. Keep distinct callers of the same reader separate.
    DenseSet<Value> sources;
    for (auto &entry : exits) {
      SmallVector<std::pair<Value, bool>> pending;
      DenseSet<std::pair<Value, unsigned>> seen;
      for (auto ret : entry.second)
        for (Value value : ret.getOperands())
          pending.emplace_back(value, false);
      while (!pending.empty()) {
        auto [v, base] = pending.pop_back_val();
        if (!seen.insert({v, base}).second)
          continue;
        if (auto arg = dyn_cast<BlockArgument>(v);
            arg && arg.getOwner()->isEntryBlock()) {
          if (base)
            sources.insert(arg);
          continue;
        }
        if (auto load = v.getDefiningOp<z::Loadw>(); load && !base)
          pending.emplace_back(load.getBase(), true);
        else if (auto add = v.getDefiningOp<arith::AddIOp>(); add && base)
          for (Value input : add->getOperands())
            pending.emplace_back(input, true);
        else if (!v.getDefiningOp<func::CallOp>() && !v.getDefiningOp<z::Get>())
          for (Value input : copies.lookup(v))
            pending.emplace_back(input, base);
      }
    }
    return sources;
  }

  void recover(ModuleOp module, const z::Solution &solution,
               const z::Equals &equals, z::Roles &out) {
    module.walk([&](Operation *op) { visit(op, solution); });
    for (auto fn : module.getOps<func::FuncOp>())
      frame(fn);
    auto sources = returnedTables();
    // Only values passed to the selector count as calls to a method.
    guardedMethods(module, out);
    for (auto [subject, arg] : comparisons)
      copies[subject].push_back(arg);
    // Keep demands on the same SSA value or memory version separate from
    // demands on the storage location across all versions.
    solve();
    auto version = module->getAttrOfType<IntegerAttr>("z.version");
    const int lastProperty = version && version.getInt() == 3 ? 31 : 63;
    DenseMap<Value, unsigned> local, context;
    for (auto [value, mask] : roles)
      if (value.getDefiningOp<z::Get>())
        local[equals.first(value)] |= mask & Scalar;
    for (auto [value, arg] : comparisons)
      context[arg] |= (get(value) & Scalar) | local.lookup(equals.first(value));
    auto connect = [&](Value use, Value def) {
      copies[use].push_back(def);
      require(def, get(use));
    };
    for (auto [a, b] : shared) {
      connect(a, b);
      connect(b, a);
    }
    for (auto &[key, values] : stores)
      if (auto read = cells.lookup(key))
        for (Value value : values)
          connect(read, value);
    solve();
    auto emit = [&](StringRef kind, unsigned id, int field, unsigned mask) {
      if (mask & Scalar)
        out.types[{kind, id, field}] |= mask & Scalar;
    };
    for (auto fn : module.getOps<func::FuncOp>())
      if (auto at = fn->getAttrOfType<IntegerAttr>("z.address"))
        for (auto [index, arg] : llvm::enumerate(fn.getArguments())) {
          unsigned mask = get(arg);
          emit("parameter", at.getInt(), index + 1, mask);
          if ((mask & Scalar) != Table || !(mask & TableBase))
            continue;
          // Mixed widths establish a base but do not justify a vector layout.
          unsigned reads = mask & (ReadByte | ReadWord);
          StringRef access = reads == ReadByte   ? "byte-base"
                             : reads == ReadWord ? "word-base"
                                                 : "table-base";
          emit(access, at.getInt(), index + 1, Table);
          unsigned elements = (mask >> WordShift) & Scalar;
          if (reads == ReadWord && (elements & Address) == Text)
            emit("text-elements", at.getInt(), index + 1, Text);
        }
    // An advancing pointer has an initial base and a recurrence on the
    // same block argument. An invariant table with a changing index does not.
    for (auto &[arg, incoming] : copies) {
      if (!isa<BlockArgument>(arg) || !(get(arg) & TableBase))
        continue;
      if (!llvm::any_of(incoming, [&](Value value) {
            auto add = value.getDefiningOp<arith::AddIOp>();
            return add && (add.getLhs() == arg || add.getRhs() == arg);
          }))
        continue;
      for (Value initial : incoming)
        if (auto c = initial.getDefiningOp<arith::ConstantIntOp>();
            c && c->hasAttr("z.operand"))
          emit("induction-base", uint16_t(c.value()), 0, Table);
    }
    DenseMap<Value, SmallVector<z::Set, 1>> saved;
    DominanceInfo dominance;
    DenseMap<std::pair<Operation *, unsigned>, SmallVector<z::Set, 1>> restores;
    DenseSet<std::pair<unsigned, unsigned>> assignments;
    DenseMap<Operation *, std::map<std::pair<unsigned, int>, unsigned>>
        callbacks;
    module.walk([&](z::Dispatch call) {
      auto prop = call.getAddress().getDefiningOp<z::Prop>();
      if (!prop || literal(prop.getProperty()) <= 0)
        return;
      Value object = prop.getObject();
      auto parent = object.getDefiningOp<z::Parent>();
      if (parent)
        object = parent.getObject();
      if (auto read = object.getDefiningOp<z::Get>())
        callbacks[call->getParentOfType<func::FuncOp>()]
                 [{read.getVariable(), literal(prop.getProperty())}] |=
            parent ? 2 : 1;
    });
    module.walk([&](z::Set set) {
      if (auto read = set.getValue().getDefiningOp<z::Get>();
          read && read.getVariable() == set.getVariable())
        restores[{set->getParentOfType<func::FuncOp>(), set.getVariable()}]
            .push_back(set);
      if (!matchPattern(set.getValue(), m_Constant()))
        saved[set.getValue()].push_back(set);
      else if (int object = literal(set.getValue()); object > 0)
        assignments.insert({set.getVariable(), unsigned(object)});
    });
    // A room change moves the actor and saves the same destination. The
    // destination global receives the room's property callback.
    std::multimap<int, std::pair<unsigned, unsigned>> moves;
    module.walk([&](z::Insert move) {
      int object = literal(move.getObject());
      auto dest = saved.find(move.getParent());
      if (object <= 0 || dest == saved.end())
        return;
      auto fn = move->getParentOfType<func::FuncOp>();
      auto calls = callbacks.find(fn);
      if (calls == callbacks.end())
        return;
      for (auto [key, mask] : calls->second)
        if ((mask & 1) && llvm::any_of(dest->second, [&](z::Set set) {
              return set.getVariable() == key.first;
            }))
          moves.emplace(key.second,
                        std::make_pair(unsigned(object), key.first));
    });
    DenseSet<Operation *> bound;
    DenseMap<unsigned, unsigned> properties;
    DenseMap<unsigned, SmallVector<unsigned>> compared;
    for (auto [subject, arg] : comparisons)
      if (auto global = subject.getDefiningOp<z::Get>())
        if (auto loc = dyn_cast<FileLineColLoc>(arg.getLoc()))
          compared[global.getVariable()].push_back(loc.getLine());
    DenseSet<Value> readers;
    auto elements = [&](Value base, Value result) {
      if (auto global = base.getDefiningOp<z::Get>())
        emit("elements", global.getVariable(), 0,
             direct.lookup(result) & (Text | Object));
    };
    module.walk([&](Operation *op) {
      if (isa<z::Prop>(op)) {
        int p = literal(op->getOperand(1));
        if (p >= 0)
          properties[p] |=
              direct.lookup(op->getResult(0)) & (Address | Numeric);
      }
      if (isa<z::Loadw>(op)) {
        readers.insert(op->getOperand(0));
        elements(op->getOperand(0), op->getResult(0));
      }
    });
    module.walk([&](func::CallOp call) {
      auto target = symbols.lookup<func::FuncOp>(call.getCallee());
      if (!target || target.isExternal())
        return;
      for (auto [arg, param] :
           llvm::zip(call.getOperands(), target.getArguments())) {
        if (readers.contains(param) && call->getNumResults())
          elements(arg, call.getResult(0));
        if (auto table = arg.getDefiningOp<z::Get>();
            table && sources.contains(param))
          for (auto set : call->getUsers())
            if (auto dest = dyn_cast<z::Set>(set))
              for (unsigned pc : compared.lookup(dest.getVariable()))
                emit("comparison-table", pc, table.getVariable(), Table);
        unsigned use = direct.lookup(param) & (Text | Object);
        if ((use == Object || use == Text) &&
            arg.getDefiningOp<arith::ConstantOp>() && (get(arg) & Numeric))
          roles[arg] = use;
      }
    });
    DenseSet<Value> numericStores;
    for (auto [key, v] : cells) {
      if (key < 256) {
        unsigned mask = get(v);
        emit("global", key, 0, mask);
        const auto &uses = globals[key];
        // Relocation can change the sign of an immutable scan base.
        if (uses.scan && !indirectWrite && !stores.count(key))
          for (unsigned pc : uses.signTests)
            emit("numeric-operand", pc, 0, Numeric);
        if (mask & Address)
          continue;
        for (unsigned pc : uses.scalar)
          emit("scalar-initial", pc, key, Numeric);
        if (uses.arithmetic && stores.count(key))
          numericStores.insert(stores[key].begin(), stores[key].end());
      } else {
        unsigned use = properties.lookup(key - 256);
        unsigned mask = use & Address;
        if (!mask && (get(v) & Scalar) == Object)
          mask = Object;
        if (!mask && (use & Numeric) && !(get(v) & (Scalar & ~Numeric)))
          mask = Numeric;
        emit("property", key - 256, 0, mask);
      }
    }
    module.walk([&](Operation *op) {
      if (auto c = dyn_cast<arith::ConstantIntOp>(op);
          c && c.getType().isInteger(16)) {
        if (get(c.getResult()) & Method)
          emit("method", literal(c.getResult()), 0, Routine);
        if (auto index = op->getAttrOfType<IntegerAttr>("z.operand"))
          if (auto loc = dyn_cast<FileLineColLoc>(op->getLoc())) {
            unsigned mask = get(c.getResult());
            unsigned use = context.lookup(c.getResult());
            if ((mask & Scalar) == (Object | Property) &&
                context.count(c.getResult())) {
              if (!use && literal(c.getResult()) > lastProperty)
                use = Object;
              if (use == Object || use == Property)
                emit("comparison-context", loc.getLine(), index.getInt(), use);
            }
            if (numericStores.contains(c.getResult()))
              emit("numeric-operand", loc.getLine(), index.getInt(), Numeric);
            emit("literal", loc.getLine(), index.getInt(), mask);
          }
      }
      if (isa<z::Propaddr>(op)) {
        int p = literal(op->getOperand(1));
        if (p >= 0) {
          unsigned mask = get(op->getResult(0));
          emit("vector", p, 0, mask >> WordShift);
          emit("vector", p, 1, mask >> ByteShift);
          if (mask & WordAccess)
            emit("indexed", p, 0, Table);
        } else
          emit("dynamic", 0, 0, Property);
      }
      if (auto add = dyn_cast<arith::AddIOp>(op);
          add && (get(add.getResult()) & TableBase)) {
        for (auto operand : add.getOperands())
          if (auto c = operand.getDefiningOp<arith::ConstantIntOp>();
              c && c.getLoc() == add.getLoc() && c->hasAttr("z.operand"))
            emit("computed-base", uint16_t(c.value()), 0, Table);
      }
      // Identify dispatch by the value saved to a global and used as an index.
      if (auto load = dyn_cast<z::Loadw>(op)) {
        auto found = saved.find(load.getIndex());
        if (found != saved.end()) {
          auto global = load.getBase().getDefiningOp<z::Get>();
          int base = literal(load.getBase());
          auto fn = load->getParentOfType<func::FuncOp>();
          SmallVector<z::Set, 1> active;
          // History slots can receive the same argument on a conditional path.
          if (fn && found->second.size() > 1)
            for (z::Set set : found->second) {
              if (!dominance.dominates(set, load))
                continue;
              if (llvm::any_of(
                      restores[{fn, set.getVariable()}], [&](z::Set restore) {
                        return scopedBinding(set, restore, dominance) &&
                               !dominance.dominates(restore, load);
                      }))
                active.push_back(set);
            }
          for (z::Set set : found->second) {
            unsigned id = set.getVariable();
            if (global)
              emit("dispatch-global", global.getVariable(), id, Table);
            else if (base >= 0)
              emit("dispatch-table", base, id, Table);
            if (!active.empty() && !llvm::is_contained(active, set))
              continue;
            // A dispatcher binds its action and object arguments to globals.
            if (fn && fn.getNumArguments() >= 3 &&
                actionIndex(fn, load.getIndex(), id)) {
              // The actor and its parent share an action property. Require
              // the moving object to be a possible value of that actor.
              for (auto [key, mask] : callbacks[fn]) {
                if (mask != 3)
                  continue;
                auto [actor, property] = key;
                auto [start, end] = moves.equal_range(property);
                for (auto it = start; it != end; ++it) {
                  auto [player, room] = it->second;
                  if (actor != room && assignments.contains({actor, player})) {
                    emit("dispatch-actor", id, actor, Object);
                    emit("dispatch-room", id, room, Object);
                    emit("dispatch-player", id, player, Object);
                    emit("dispatch-property", id, property, Property);
                  }
                }
              }
              if (auto at = fn->getAttrOfType<IntegerAttr>("z.address");
                  at && (global || base >= 0) && id >= 16) {
                auto address = at.getInt();
                emit("dispatch-routine", id, address, Routine);
                if (global)
                  emit("dispatch-routine-global", global.getVariable(), address,
                       Routine);
                else
                  emit("dispatch-routine-table", base, address, Routine);
                if (bound.insert(fn).second) {
                  auto slots = objectSlots(fn);
                  SmallVector<unsigned, 1> receivers;
                  if (int property = actionProperty(fn, slots, receivers);
                      property > 0 && property <= lastProperty) {
                    emit("dispatch-action-property", address, property,
                         Property);
                    for (unsigned actor : receivers)
                      emit("dispatch-actor-slot", address, actor, Object);
                  }
                  for (unsigned i : {0u, 1u})
                    for (unsigned dest : slots[i])
                      emit(i ? "dispatch-indirect-slot"
                             : "dispatch-direct-slot",
                           address, dest, Object);
                }
              }
            }
          }
        }
      }
      if (isa<z::Loadw, z::Storew>(op)) {
        unsigned i = isa<z::Storew>(op);
        int base = literal(op->getOperand(i));
        if (base >= 0)
          emit("field", base, literal(op->getOperand(i + 1)),
               get(i ? op->getOperand(0) : op->getResult(0)));
      }
    });
    z::callbackArguments(
        module, symbols, solution,
        [&](Value arg) -> BlockArgument {
          Sources sources;
          if (sources.trace(equals.first(arg), UINT_MAX) &&
              sources.globals.empty() && sources.substitutions.empty() &&
              !sources.parentOf)
            return sources.formal;
          return {};
        },
        [&](Value arg) {
          unsigned mask = get(arg) & Scalar;
          if (mask == Numeric)
            return z::CallbackUse::Numeric;
          return !mask || mask == Routine ? z::CallbackUse::Compatible
                                          : z::CallbackUse::Other;
        },
        out);
  }

  unsigned solve() {
    unsigned visits = 0;
    while (!work.empty()) {
      Value v = work.pop_back_val();
      ++visits;
      if (source) {
        auto *op = v.getDefiningOp();
        unsigned mask = get(v);
        if (isa_and_nonnull<z::Loadw>(op))
          require(op->getOperand(0),
                  WordAccess | ((mask & Scalar) << WordShift));
        if (isa_and_nonnull<z::Loadb>(op))
          require(op->getOperand(0), (mask & Scalar) << ByteShift);
        if (isa_and_nonnull<z::Propaddr>(op) && (mask & (Routine << WordShift)))
          require(op->getOperand(1), Method);
      }
      auto found = copies.find(v);
      if (found != copies.end())
        for (Value source : found->second)
          require(source, roles.lookup(v));
    }
    return visits;
  }

  unsigned get(Value v) const { return roles.lookup(v); }
};

struct Reads {
  unsigned roles = 0;
  bool unknownOutput = false, excludedWord = false;
  SmallVector<z::Roles::Read, 1> sources;
};

} // namespace

z::Roles::Roles(ModuleOp module, AnalysisManager &manager) {
  const Solution &solution = manager.getAnalysis<Solution, ModuleOp>();
  auto data = module->getAttrOfType<DenseIntElementsAttr>("z.bytes");
  auto assumes = solution.get<ArrayAttr>(module, "z.assumes");
  if (!data || data.size() < 64 || !assumes)
    return;
  // Disjointness also depends on the facts of other memory operations.
  for (auto name : assumes.getAsRange<StringAttr>())
    for (auto [i, assumption] : llvm::enumerate(Assumptions))
      if (name == assumption)
        needs |= 1u << i;
  if (!(needs & ~Found))
    needs |= uint8_t(Proven);

  if (llvm::any_of(module.getOps<func::FuncOp>(),
                   [](func::FuncOp fn) { return fn->hasAttr("z.source"); }))
    Requirements(module, this)
        .recover(module, solution, equalValues(manager), *this);
  Requirements requirements(module);
  for (auto fn : module.getOps<func::FuncOp>())
    for (Block &block : fn.getBody())
      for (Operation &op : block) {
        if (solution.get(&op, "z.never"))
          break;
        requirements.visit(&op, solution);
      }
  visits = requirements.solve();
  auto bytes = data.getValues<APInt>();
  auto word = [&](int at) {
    return unsigned(bytes[at].getZExtValue() * 256 +
                    bytes[at + 1].getZExtValue());
  };
  DenseMap<int, Reads> reads;
  auto blocked = solution.memory.blocked;
  llvm::BitVector numeric(blocked.size());
  for (auto &[op, span] : solution.memory.words) {
    unsigned mask = requirements.get(op->getResult(0));
    if (mask & Numeric)
      span.mark(numeric);
    if (!(mask & Address))
      continue;
    auto out = solution.get<ArrayAttr>(op, "z.out");
    for (int at = span.low; at <= span.high && at + 1 < int(data.size());
         at += std::max(1, span.step)) {
      unsigned value = word(at);
      if (at < 64 || !value || value == UINT16_MAX) {
        blocked.set(at, at + 2);
        continue;
      }
      auto &entry = reads[at];
      entry.roles |= mask;
      if (!out || isa<UnitAttr>(out[0]))
        entry.unknownOutput = true;
      else if (!z::contains(out[0], int16_t(value)))
        entry.excludedWord = true;
      if (entry.sources.empty() || entry.sources.back().op != op ||
          entry.sources.back().span.key() != span.key())
        entry.sources.push_back({op, span, mask});
    }
  }
  for (auto &[at, uses] : reads) {
    Word &item = words[at];
    item.value = word(at);
    item.sources = std::move(uses.sources);
    if (blocked[at] || blocked[at + 1])
      item.reasons.push_back("blocked");
    if (numeric[at] || numeric[at + 1])
      item.reasons.push_back("numeric");
    if (reads.count(at - 1) || reads.count(at + 1))
      item.reasons.push_back("overlap");
    if (uses.unknownOutput)
      item.reasons.push_back("unknown_output");
    if (uses.excludedWord)
      item.reasons.push_back("excluded_word");
    switch (uses.roles & Address) {
    case Routine:
      item.role = "routine";
      break;
    case Text:
      item.role = "text";
      break;
    case Table:
      item.role = "table";
      break;
    default:
      item.reasons.push_back("mixed_roles");
    }
    if (!item.reasons.empty()) {
      item.role = "conflict";
      ++conflicts;
    }
  }
}
