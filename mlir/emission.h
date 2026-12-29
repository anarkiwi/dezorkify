//===- emission.h - Project promoted values onto source frames -----------===//
#ifndef Z_EMISSION_H
#define Z_EMISSION_H

#include "equal.h"
#include "mlir/Dialect/ControlFlow/IR/ControlFlowOps.h"
#include "mlir/IR/Matchers.h"
#include "z.h"
#include "llvm/ADT/SetVector.h"
#include <array>

namespace z {
struct SourceFrame {
  struct Site {
    unsigned live = 0, writes = 0, pops = 0, alternatives = 0;
    bool pushes = false;
    llvm::SmallVector<unsigned, 2> inputs, users;
    bool required = false, explicitStack = false;
    bool demanded = true, ordered = false, unusedResult = false;
  };
  llvm::MapVector<unsigned, Site> sites;
  unsigned checked = 0;
  llvm::SmallVector<std::array<unsigned, 4>> selects;

  // A single block argument carries the result of two exclusive value arms.
  // Each arm may end in a separate jump instruction.
  void select(mlir::cf::CondBranchOp branch) {
    using namespace mlir;
    auto pc = [](Block *b) {
      return cast<FileLineColLoc>(b->getTerminator()->getLoc()).getLine();
    };
    unsigned test = pc(branch->getBlock());
    auto movable = [&](unsigned at) {
      auto &site = sites[at];
      return !site.ordered && !site.writes && !site.pops;
    };
    if (!movable(test))
      return;
    Block *join = nullptr;
    for (auto *arm : branch->getSuccessors()) {
      if (!arm->getSinglePredecessor() || !sites[pc(arm)].pushes ||
          !movable(pc(arm)))
        return;
      auto jump = dyn_cast<cf::BranchOp>(arm->getTerminator());
      if (!jump)
        return;
      auto *to = jump.getDest();
      if (to->getSinglePredecessor() && to->getOperations().size() == 1 &&
          !sites[pc(to)].pushes && movable(pc(to))) {
        jump = dyn_cast<cf::BranchOp>(to->getTerminator());
        if (!jump)
          return;
        to = jump.getDest();
      }
      if (join && join != to)
        return;
      join = to;
    }
    if (join->getNumArguments() != 1 || !join->getArgument(0).hasOneUse() ||
        (*join->getArgument(0).getUsers().begin())->getBlock() != join ||
        llvm::range_size(join->getPredecessors()) != 2 ||
        sites[pc(join)].pops != 1)
      return;
    unsigned yes = pc(branch.getTrueDest()), no = pc(branch.getFalseDest());
    if (test < std::min(yes, no) && std::max(yes, no) < pc(join))
      selects.push_back({pc(join), test, yes, no});
  }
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
        site.explicitStack = explicitFrame;
        site.live = explicitFrame ? 0xffff : slots[i];
        site.writes = slots[i + 1];
        site.demanded = slots[i + 2];
        site.pops = slots[i + 3];
        site.pushes = slots[i + 4];
      }
      for (auto &op : block.without_terminator()) {
        if (site.pushes)
          for (auto *user : op.getUsers())
            if (auto loc = dyn_cast<FileLineColLoc>(user->getLoc()))
              if (!llvm::is_contained(site.users, loc.getLine()))
                site.users.push_back(loc.getLine());
        site.alternatives |= equals.alternatives(&op);
        site.ordered |= writes(op) || isa<Div, Rem>(op);
        if (isa<func::CallOp, Dispatch, RandomOp>(op) && op.use_empty() &&
            !explicitFrame)
          site.unusedResult = true;
        if (!explicitFrame && isa<Child, Sibling>(op) && op.hasOneUse()) {
          auto cmp = dyn_cast<arith::CmpIOp>(*op.getUsers().begin());
          if (cmp && cmp->hasOneUse() && cmp->getBlock() == &block &&
              *cmp->getUsers().begin() == block.getTerminator() &&
              isa<cf::CondBranchOp>(block.getTerminator()))
            site.unusedResult = true;
        }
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
    if (!explicitFrame)
      for (Block &block : llvm::drop_begin(fn.getBody()))
        if (auto cond = dyn_cast<cf::CondBranchOp>(block.getTerminator()))
          select(cond);
    // A dead SSA result still occupies a physical slot if any successor
    // consumes it. Local slots are reusable only when dead on every path.
    llvm::DenseMap<unsigned, SmallVector<unsigned, 2>> predecessors;
    llvm::SetVector<unsigned> work;
    for (auto &row : flow) {
      auto &site = sites[row[0]];
      for (auto next : ArrayRef<unsigned>(row).drop_front(2)) {
        predecessors[next].push_back(row[0]);
        site.required |= sites[next].demanded;
      }
      site.unusedResult &= !site.required;
      llvm::sort(site.users);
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
      if (site.pushes && !site.unusedResult)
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
