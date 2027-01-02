//===- roles.cpp - Backward requirements on SSA values --------------------===//

#include "roles.h"
#include "basis.h"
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
  Address = Routine | Text | Table
};

/// A use can require any subset of the roles. Copy edges include parameter
/// passing and returns, so a new requirement in a recursive component visits
/// only the values whose set grows.
class Requirements {
  DenseMap<Value, SmallVector<Value, 2>> copies;
  DenseMap<Value, unsigned> roles;
  DenseMap<Operation *, SmallVector<func::ReturnOp, 1>> exits;
  SmallVector<Value> work;
  SymbolTable symbols;

  void require(Value v, unsigned mask) {
    if (!v.getType().isInteger(16) || matchPattern(v, m_Constant()))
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
  explicit Requirements(ModuleOp module) : symbols(module) {}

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
      auto targets = solution.get<ArrayAttr>(op, "targets");
      if (targets && !targets.empty()) {
        require(dispatch.getAddress(), Routine);
        for (auto target : targets.getAsRange<FlatSymbolRefAttr>())
          call(op, target.getValue(), dispatch.getArguments());
        return;
      }
      if (!targets)
        require(dispatch.getAddress(), Routine | Numeric);
    }
    if (isa<func::ReturnOp>(op))
      return;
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
      require(operand, role);
    }
  }

  unsigned solve() {
    unsigned visits = 0;
    while (!work.empty()) {
      Value v = work.pop_back_val();
      ++visits;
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
