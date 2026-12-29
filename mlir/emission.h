//===- emission.h - Project promoted values onto source frames -----------===//
#ifndef Z_EMISSION_H
#define Z_EMISSION_H

#include "equal.h"
#include "mlir/IR/Matchers.h"
#include "z.h"
#include "llvm/ADT/SetVector.h"

namespace z {
struct SourceFrame {
  struct Site {
    unsigned live = 0, writes = 0, pops = 0, alternatives = 0;
    bool pushes = false;
    llvm::SmallVector<unsigned, 2> inputs;
    bool demanded = true, ordered = false, unusedCall = false;
  };
  llvm::MapVector<unsigned, Site> sites;
  unsigned checked = 0;
  llvm::SmallSetVector<unsigned, 8> bases;

  mlir::LogicalResult
  analyze(mlir::func::FuncOp fn, const Equals &equals,
          llvm::ArrayRef<llvm::SmallVector<unsigned, 4>> flow) {
    using namespace mlir;
    auto slots = fn->getAttrOfType<DenseI32ArrayAttr>("z.frame");
    if (!slots || size_t(slots.size()) != 5 * flow.size())
      return fn.emitError("missing source frame accesses");
    bool explicitFrame = fn->hasAttr("z.explicit");
    for (Block &block : llvm::drop_begin(fn.getBody())) {
      unsigned pc =
          cast<FileLineColLoc>(block.getTerminator()->getLoc()).getLine();
      auto [it, inserted] = sites.insert({pc, Site{}});
      auto &site = it->second;
      if (inserted) {
        unsigned i = 5 * (sites.size() - 1);
        site.live = explicitFrame ? 0xffff : slots[i];
        site.writes = slots[i + 1];
        site.demanded = slots[i + 2];
        site.pops = slots[i + 3];
        site.pushes = slots[i + 4];
      }
      for (auto &op : block.without_terminator()) {
        site.alternatives |= equals.alternatives(&op);
        site.ordered |= writes(op) || isa<Div, Rem>(op);
        if (isa<func::CallOp, Dispatch>(op) && op.use_empty() && !explicitFrame)
          site.unusedCall = true;
        if (isa<Loadw>(op)) {
          APInt base;
          if (matchPattern(op.getOperand(0), m_ConstantInt(&base)))
            bases.insert(base.getZExtValue());
        }
        if (isa<Arguments>(op)) {
          unsigned needed = 7;
          if (op.hasOneUse())
            if (auto cmp = dyn_cast<arith::CmpIOp>(*op.getUsers().begin()))
              if (auto n = cmp.getLhs().getDefiningOp<arith::ConstantIntOp>();
                  n && n.getLoc() == op.getLoc() && n->hasAttr("z.operand"))
                needed = uint16_t(n.value()) <= 7 ? uint16_t(n.value()) : 0;
          checked = std::max(checked, needed);
        }
      }
    }
    // A dead SSA result still occupies a physical slot if any successor
    // consumes it. Local slots are reusable only when dead on every path.
    llvm::DenseMap<unsigned, SmallVector<unsigned, 2>> predecessors;
    llvm::SetVector<unsigned> work;
    for (auto &row : flow) {
      auto &site = sites[row[0]];
      for (auto next : ArrayRef<unsigned>(row).drop_front(2)) {
        predecessors[next].push_back(row[0]);
        if (sites[next].demanded)
          site.unusedCall = false;
      }
      if (site.live)
        work.insert(row[0]);
    }
    // Connect stack operands within an uninterrupted expression. A join or
    // a statement requires physical materialization of the outstanding roots.
    SmallVector<unsigned> roots;
    auto next = fn->getAttrOfType<DenseI32ArrayAttr>("z.source");
    for (auto [i, pair] : llvm::enumerate(sites)) {
      auto &[pc, site] = pair;
      auto &preds = predecessors[pc];
      if (!i || preds.size() != 1 ||
          preds.front() != sites.begin()[i - 1].first ||
          unsigned(next[i - 1]) != pc || pc == flow.front().front())
        roots.clear();
      unsigned take = std::min<unsigned>(site.pops, roots.size());
      auto args = ArrayRef<unsigned>(roots).take_back(take);
      site.inputs.append(args.begin(), args.end());
      roots.resize(roots.size() - take);
      if (take != site.pops)
        site.ordered = true;
      if (site.pushes && !site.unusedCall)
        roots.push_back(pc);
      else
        roots.clear();
    }
    while (!work.empty()) {
      unsigned pc = work.pop_back_val();
      for (unsigned before : predecessors[pc]) {
        auto &site = sites[before];
        unsigned extra = sites[pc].live & ~site.writes & ~site.live;
        if (extra) {
          site.live |= extra;
          work.insert(before);
        }
      }
    }
    return success();
  }
};
} // namespace z
#endif
