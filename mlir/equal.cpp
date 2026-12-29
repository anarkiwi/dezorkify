//===- equal.cpp - Values that are always equal ---------------------------===//

#include "equal.h"
#include "mlir/Dialect/ControlFlow/IR/ControlFlowOps.h"
#include "mlir/IR/Matchers.h"
#include "mlir/Interfaces/SideEffectInterfaces.h"
#include "solution.h"
#include "z.h"
#include "llvm/Support/GenericIteratedDominanceFrontier.h"
#include <map>

using namespace mlir;
using namespace z;

/// Whether an operation can change what another one reads.
bool z::writes(Operation &op) {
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
  // Keep expression equalities separate from the solver's memory versions.
  // These identities only remove operators. SSA dominance order closes each
  // class before its users, with block arguments as opaque leaves.
  DenseMap<Value, Value> roots;
  auto root = [&](Value value) {
    auto leader = first(value);
    auto representative = roots.lookup(leader);
    return representative ? representative : leader;
  };
  bool source = body.getParentOp()->hasAttr("z.source");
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
               Solution::inputs(op.getAttrDictionary()).getAsOpaquePointer()}};
      for (Value operand : op.getOperands())
        key.second.push_back(first(operand).getAsOpaquePointer());
      // Of the blocks that are done, those that dominate this one are on the
      // way to it in the tree.
      Value &earlier = known[key], value = op.getResult(0);
      if (earlier && dominance.dominates(earlier.getParentBlock(), block))
        firsts[value] = earlier;
      else
        earlier = value;
      if (!source || !value.getType().isInteger(16) ||
          !isa<arith::AddIOp, arith::SubIOp, arith::MulIOp, arith::AndIOp,
               arith::OrIOp>(op))
        continue;
      unsigned mask = 0;
      auto left = root(op.getOperand(0)), right = root(op.getOperand(1));
      if (left == right && isa<arith::AndIOp, arith::OrIOp>(op))
        mask = 3;
      auto neutral = arith::getNeutralElement(&op);
      for (unsigned i : {0u, 1u}) {
        auto c = op.getOperand(i).getDefiningOp<arith::ConstantIntOp>();
        if (!c || c.getLoc() != op.getLoc() || !c->hasAttr("z.operand"))
          continue;
        if (isa<arith::SubIOp>(op) ? i == 1 && c.value() == 0
                                   : neutral && c.getValue() == *neutral)
          mask |= 1u << (1 - i);
      }
      if (mask) {
        choices[&op] = mask;
        roots[value] = mask & 1 ? left : right;
      }
    }
    if (!body.hasOneBlock())
      for (DominanceInfoNode *child : dominance.getNode(block)->children())
        work.push_back({child->getBlock(), version});
  }
}

/// A comparison whose equality edge is the only edge from source to target.
static arith::CmpIOp equalOn(Block *source, Block *target) {
  if (!source)
    return {};
  auto br = dyn_cast<cf::CondBranchOp>(source->getTerminator());
  if (!br || br.getTrueDest() == br.getFalseDest())
    return {};
  auto cmp = br.getCondition().getDefiningOp<arith::CmpIOp>();
  using Is = arith::CmpIPredicate;
  if (!cmp || cmp->getBlock() != source ||
      cmp.getPredicate() != (br.getTrueDest() == target ? Is::eq : Is::ne))
    return {};
  return cmp;
}

/// On this edge the stored field is already the value of the property.
/// Any intervening writes must themselves leave memory unchanged.
static bool unchanged(Block *from, arith::CmpIOp cmp, Setprop store,
                      Loadw field) {
  auto old = cmp.getLhs().getDefiningOp<Prop>();
  auto read = cmp.getRhs().getDefiningOp<Loadw>();
  auto same = [](Value a, Value b) {
    APInt x, y;
    return a == b || (matchPattern(a, m_ConstantInt(&x)) &&
                      matchPattern(b, m_ConstantInt(&y)) && x == y);
  };
  if (!old || !read || old->getBlock() != from || read->getBlock() != from ||
      !same(old.getObject(), store.getObject()) ||
      !same(old.getProperty(), store.getProperty()) ||
      !same(read.getBase(), field.getBase()) ||
      !same(read.getIndex(), field.getIndex()) || llvm::any_of(*from, writes))
    return false;
  for (Operation &op : *store->getBlock()) {
    if (&op == store)
      break;
    if (!writes(op))
      continue;
    auto set = dyn_cast<Set>(op);
    Block *before = from->getSinglePredecessor();
    auto test = equalOn(before, from);
    if (!set || !test || llvm::any_of(*before, writes))
      return false;
    auto get = test.getLhs().getDefiningOp<Get>();
    if (!get || get->getBlock() != before ||
        get.getVariable() != set.getVariable() ||
        !same(test.getRhs(), set.getValue()))
      return false;
  }
  return true;
}

BlockArgument z::guardOf(Operation *op, ArrayRef<char> bytes) {
  auto store = cast<Setprop>(op);
  auto field = store.getValue().getDefiningOp<Loadw>();
  Block *block = op->getBlock();
  auto function = op->getParentOfType<func::FuncOp>();
  if (!function || !field || field->getBlock() != block)
    return {};
  BlockArgument guard;
  for (Block *from : block->getPredecessors()) {
    auto cmp = equalOn(from, block);
    if (!cmp)
      return {};
    if (unchanged(from, cmp, store, field))
      continue;
    // At a null base, a word in the fixed part of the header (S 11)
    // cannot pass a test for zero if the file gives it a nonzero value.
    auto test = cmp.getLhs().getDefiningOp<Loadw>();
    APInt index;
    if (!test || !matchPattern(cmp.getRhs(), m_Zero()) ||
        !matchPattern(test.getIndex(), m_ConstantInt(&index)))
      return {};
    auto arg = dyn_cast<BlockArgument>(test.getBase());
    unsigned at = uint16_t(2 * index.getZExtValue());
    if (!arg || arg.getOwner() != &function.front() ||
        (guard && guard != arg) || at < 2 || at >= 16 ||
        (!bytes[at] && !bytes[at + 1]))
      return {};
    guard = arg;
  }
  return guard;
}
