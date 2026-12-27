//===- equal.cpp - Values that are always equal ---------------------------===//

#include "equal.h"
#include "mlir/Interfaces/SideEffectInterfaces.h"
#include "llvm/Support/GenericIteratedDominanceFrontier.h"
#include <map>

using namespace mlir;
using namespace z;

/// Whether an operation can change what another one reads.
static bool writes(Operation &op) {
  auto effects = dyn_cast<MemoryEffectOpInterface>(op);
  return !isMemoryEffectFree(&op) &&
         !(effects && effects.onlyHasEffect<MemoryEffects::Read>());
}

void Equals::add(Region &body, DominanceInfo &dominance) {
  // All that can be read is one variable in SSA form, whose versions have
  // numbers. A block where several come together starts one.
  llvm::SmallPtrSet<Block *, 16> writing, joins;
  for (Block &block : body)
    if (dominance.isReachableFromEntry(&block) && llvm::any_of(block, writes))
      writing.insert(&block);
  if (!body.hasOneBlock()) {
    llvm::IDFCalculatorBase<Block, false> frontier(dominance.getDomTree(&body));
    frontier.setDefiningBlocks(writing);
    SmallVector<Block *> found;
    frontier.calculate(found);
    joins.insert(found.begin(), found.end());
  }
  // The operation, its attributes, its operands and the version that it reads.
  using Key = std::pair<uintptr_t, SmallVector<const void *, 5>>;
  std::map<Key, Value> known;
  uintptr_t versions = 0;
  SmallVector<std::pair<Block *, uintptr_t>> work{{&body.front(), 0}};
  while (!work.empty()) {
    auto [block, version] = work.pop_back_val();
    if (joins.contains(block))
      version = ++versions;
    for (Operation &op : *block) {
      if (writes(op)) {
        version = ++versions;
        continue;
      }
      if (op.getNumResults() != 1 || op.getNumRegions())
        continue;
      Key key{isMemoryEffectFree(&op) ? 0 : version,
              {op.getName().getAsOpaquePointer(),
               op.getAttrDictionary().getAsOpaquePointer()}};
      for (Value operand : op.getOperands())
        key.second.push_back(first(operand).getAsOpaquePointer());
      // Of the blocks that are done, those that dominate this one are on the
      // way to it in the tree.
      Value &earlier = known[key], value = op.getResult(0);
      if (earlier && dominance.dominates(earlier.getParentBlock(), block))
        firsts[value] = earlier;
      else
        earlier = value;
    }
    if (!body.hasOneBlock())
      for (DominanceInfoNode *child : dominance.getNode(block)->children())
        work.push_back({child->getBlock(), version});
  }
}
