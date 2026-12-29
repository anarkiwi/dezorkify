//===- roles.cpp - Backward requirements on SSA values --------------------===//

#include "roles.h"
#include "basis.h"
#include "equal.h"
#include "mlir/Dialect/ControlFlow/IR/ControlFlowOps.h"
#include "mlir/IR/Matchers.h"
#include "mlir/Pass/AnalysisManager.h"
#include "solution.h"
#include "z.h"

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

/// A use can require any subset of the roles. Copy edges include parameter
/// passing and returns, so a new requirement in a recursive component visits
/// only the values whose set grows.
class Requirements {
  DenseMap<Value, SmallVector<Value, 2>> copies;
  DenseMap<Value, unsigned> roles, direct;
  DenseMap<Operation *, SmallVector<func::ReturnOp, 1>> exits;
  SmallVector<Value> work;
  SymbolTable symbols;

  const bool source;
  DenseMap<unsigned, Value> cells;
  SmallVector<std::pair<Value, Value>> shared, comparisons;
  DenseMap<unsigned, SmallVector<Value>> stores;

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
  explicit Requirements(ModuleOp module, bool source = false)
      : symbols(module), source(source) {}

  static int literal(Value v) {
    APInt n;
    return matchPattern(v, m_ConstantInt(&n)) ? int(n.getZExtValue()) : -1;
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
      if (isa<z::Setvar, z::Push>(op))
        return;
      if (isa<z::Loadw, z::Copy>(op))
        require(op->getOperand(0), WordAccess);
      if (auto read = dyn_cast<z::Get>(op))
        return cell(read.getVariable(), read.getResult());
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
            copies[subject].push_back(arg);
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
      if (source && isa<arith::AddIOp, arith::SubIOp, arith::CmpIOp>(op))
        continue;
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

  /// Scalar, byte-element and word-element demands share the same SSA edges.
  void recover(ModuleOp module, const z::Solution &solution,
               const z::Equals &equals, z::Roles &out) {
    module.walk([&](Operation *op) { visit(op, solution); });
    for (auto fn : module.getOps<func::FuncOp>())
      frame(fn);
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
    DenseMap<Value, SmallVector<unsigned, 1>> saved;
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
      if (!matchPattern(set.getValue(), m_Constant()))
        saved[set.getValue()].push_back(set.getVariable());
      else if (int object = literal(set.getValue()); object > 0)
        assignments.insert({set.getVariable(), unsigned(object)});
    });
    // Both object slots can replace a pronoun with the same global.
    // Restrict these merges to the two incoming values of each slot.
    using Slots = std::array<SmallVector<unsigned, 1>, 2>;
    DenseMap<Operation *, std::map<unsigned, Slots>> substitutions;
    for (auto &[value, destinations] : saved) {
      auto join = dyn_cast<BlockArgument>(value);
      if (!join || join.getOwner()->isEntryBlock())
        continue;
      auto fn = dyn_cast<func::FuncOp>(join.getOwner()->getParentOp());
      auto incoming = copies.find(value);
      if (!fn || fn.getNumArguments() < 3 || incoming == copies.end() ||
          incoming->second.size() != 2)
        continue;
      for (unsigned i : {0u, 1u}) {
        auto read = incoming->second[i].getDefiningOp<z::Get>();
        if (!read)
          continue;
        for (unsigned j : {1u, 2u})
          if (incoming->second[1 - i] == fn.getArgument(j))
            substitutions[fn][read.getVariable()][j - 1].append(destinations);
      }
    }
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
        if ((mask & 1) && llvm::is_contained(dest->second, key.first))
          moves.emplace(key.second,
                        std::make_pair(unsigned(object), key.first));
    });
    DenseMap<unsigned, unsigned> properties;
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
          properties[p] |= direct.lookup(op->getResult(0)) & Address;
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
        unsigned use = direct.lookup(param) & (Text | Object);
        if ((use == Object || use == Text) &&
            arg.getDefiningOp<arith::ConstantOp>() && (get(arg) & Numeric))
          roles[arg] = use;
      }
    });
    for (auto [key, v] : cells) {
      if (key < 256)
        emit("global", key, 0, get(v));
      else {
        unsigned mask = properties.lookup(key - 256);
        if (!mask && (get(v) & Scalar) == Object)
          mask = Object;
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
          for (auto id : found->second) {
            // A dispatcher binds its action and object arguments to globals.
            auto fn = load->getParentOfType<func::FuncOp>();
            if (fn && fn.getNumArguments() >= 3 &&
                load.getIndex() == fn.getArgument(0)) {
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
              for (unsigned i : {1u, 2u}) {
                auto destinations = saved.lookup(fn.getArgument(i));
                for (auto &[global, slots] : substitutions[fn])
                  if (!slots[0].empty() && !slots[1].empty())
                    destinations.append(slots[i - 1]);
                for (unsigned dest : destinations)
                  if (dest != id && dest >= 16)
                    emit(i == 1 ? "dispatch-direct" : "dispatch-indirect", id,
                         dest, Object);
              }
            }
            if (global)
              emit("dispatch-global", global.getVariable(), id, Table);
            else if (base >= 0)
              emit("dispatch-table", base, id, Table);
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
    Requirements(module, true)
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
