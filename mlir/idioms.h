//===- idioms.h - Runtime classifiers in promoted SSA ---------------------===//

#ifndef Z_IDIOMS_H
#define Z_IDIOMS_H

#include "mlir/Dialect/ControlFlow/IR/ControlFlowOps.h"
#include "mlir/IR/Matchers.h"
#include "mlir/Interfaces/SideEffectInterfaces.h"
#include "z.h"
#include <array>

namespace z {

/// Inform classifies a value as a string (3) or a routine (2) by comparing
/// it against both packed bases with the same unsigned comparison function.
inline llvm::SmallVector<std::array<unsigned, 3>>
stringBounds(mlir::func::FuncOp function,
             llvm::SmallVectorImpl<std::array<unsigned, 3>> &loads,
             mlir::Value subject = {}) {
  using namespace mlir;
  llvm::SmallVector<std::array<unsigned, 3>> sites;

  // Follow a single-entry chain without crossing another observable action.
  auto reaches = [](Operation *from, Operation *to) {
    while (from != to) {
      if (auto jump = dyn_cast<cf::BranchOp>(from)) {
        auto *dest = jump.getDest();
        if (!dest->getSinglePredecessor())
          return false;
        from = &dest->front();
      } else {
        if (from->hasTrait<OpTrait::IsTerminator>() || !isPure(from))
          return false;
        from = from->getNextNode();
      }
    }
    return true;
  };
  auto comparison = [&](cf::CondBranchOp branch, unsigned kind,
                        unsigned &base) -> func::CallOp {
    auto cmp = branch.getCondition().getDefiningOp<arith::CmpIOp>();
    auto ret = dyn_cast<func::ReturnOp>(branch.getFalseDest()->getTerminator());
    APInt number;
    if (!cmp || cmp.getPredicate() != arith::CmpIPredicate::slt ||
        !matchPattern(cmp.getRhs(), m_Zero()) ||
        (kind &&
         (!ret || ret.getNumOperands() != 1 ||
          !matchPattern(ret.getOperand(0), m_ConstantInt(&number)) ||
          number != kind || !reaches(&branch.getFalseDest()->front(), ret))))
      return {};
    auto call = cmp.getLhs().getDefiningOp<func::CallOp>();
    if (!call || call.getNumOperands() < 2 || !call->hasOneUse() ||
        !cmp->hasOneUse() || !reaches(call->getNextNode(), branch))
      return {};
    auto given = call->getAttrOfType<IntegerAttr>("z.given");
    if ((given ? given.getInt() : call.getNumOperands()) != 2)
      return {};
    auto literal = call.getOperand(1).getDefiningOp<arith::ConstantIntOp>();
    if (!literal || literal.getLoc() != call.getLoc())
      return {};
    auto index = literal->getAttrOfType<IntegerAttr>("z.operand");
    if (!index || index.getInt() != 2)
      return {};
    base = uint16_t(literal.value());
    return call;
  };
  function.walk([&](cf::CondBranchOp branch) {
    unsigned text, routine;
    // Strict-mode reads guard a byte, a word or an encoded string.
    if (function.getNumArguments() &&
        branch.getTrueDest()->getSinglePredecessor()) {
      for (Operation &op : *branch.getTrueDest()) {
        auto print = dyn_cast<Print>(op);
        bool string = print && print.getKind() == PrintKind::Address &&
                      print->getOperand(0) == function.getArgument(0);
        bool load = isa<Loadb, Loadw>(op) && function.getNumArguments() >= 2 &&
                    op.getOperand(0) == function.getArgument(0) &&
                    op.getOperand(1) == function.getArgument(1);
        if (string || load)
          if (auto call = comparison(branch, 0, text);
              call &&
              (!string || call.getOperand(0) == function.getArgument(0)))
            if (auto loc = dyn_cast<FileLineColLoc>(call.getLoc());
                loc && loc.getFilename() == "story")
              loads.push_back({loc.getLine(), text,
                               string           ? 0u
                               : isa<Loadb>(op) ? 1u
                                                : 2u});
        if (!isPure(&op))
          break;
      }
    }
    auto first = comparison(branch, 3, text);
    if (!first || (subject && first.getOperand(0) != subject))
      return;
    Block *block = branch.getTrueDest();
    while (block->getSinglePredecessor()) {
      if (auto next = dyn_cast<cf::CondBranchOp>(block->getTerminator())) {
        auto second = comparison(next, 2, routine);
        if (!second || first.getCallee() != second.getCallee() ||
            first.getOperand(0) != second.getOperand(0) ||
            !reaches(&branch.getTrueDest()->front(), second))
          return;
        if (auto loc = dyn_cast<FileLineColLoc>(first.getLoc());
            loc && loc.getFilename() == "story")
          sites.push_back({loc.getLine(), text, routine});
        return;
      }
      auto jump = dyn_cast<cf::BranchOp>(block->getTerminator());
      if (!jump)
        return;
      block = jump.getDest();
    }
  });
  return sites;
}

} // namespace z

#endif
