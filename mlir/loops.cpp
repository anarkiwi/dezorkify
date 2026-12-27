//===- loops.cpp - Loops whose turns can all be run -----------------------===//

#include "loops.h"
#include "mlir/Dialect/ControlFlow/IR/ControlFlowOps.h"
#include "mlir/IR/Matchers.h"
#include "z.h"
#include "llvm/ADT/SetVector.h"

using namespace mlir;
using namespace z;
using Edge = Loop::Edge;

static SmallVector<Edge, 2> edgesTo(Block *block) {
  SmallVector<Edge, 2> edges;
  for (auto from = block->pred_begin(); from != block->pred_end(); ++from)
    edges.push_back({*from, from.getSuccessorIndex()});
  return edges;
}

/// What an edge gives for an argument of the block that it goes to.
static Value givenBy(Edge edge, unsigned argument) {
  return cast<BranchOpInterface>(edge.first->getTerminator())
      .getSuccessorOperands(edge.second)[argument];
}

/// The operation of a value that its operands and the file alone can tell.
static Operation *computes(Value value) {
  Operation *op = value.getDefiningOp();
  return op && op->getNumOperands() && op->getNumResults() == 1 &&
                 (isa<Loadb, Loadw>(op) ||
                  (isPure(op) && isa<InferIntRangeInterface>(op)))
             ? op
             : nullptr;
}

namespace {

/// The values in one turn of a loop, or before the first one.
struct Turn {
  Block *header;
  DominanceInfo &dominance;
  Sets &sets;
  const Loop::Facts &facts;
  llvm::DenseMap<Value, Any> values;

  Any at(Value value) {
    if (auto found = values.find(value); found != values.end())
      return found->second;
    // Where a value depends on itself, in a loop within the turn, this is also
    // what it was before.
    Any any = values[value] = facts.known(value);
    if (!any)
      return any;
    if (auto argument = dyn_cast<BlockArgument>(value)) {
      // Before the loop it can be of an earlier time than the root.
      Block *block = argument.getOwner();
      if (!dominance.properlyDominates(header, block))
        return any;
      any = nullptr;
      Block *fork = dominance.getNode(block)->getIDom()->getBlock();
      for (Edge edge : edgesTo(block))
        if (reaches(edge, fork))
          any = sets.join(any, at(givenBy(edge, argument.getArgNumber())));
    } else if (Operation *op = computes(value)) {
      SmallVector<Any, 2> in;
      for (Value operand : op->getOperands())
        in.push_back(at(operand));
      if (llvm::is_contained(in, nullptr))
        any = nullptr;
      else if (Any made = facts.compute(op, in))
        any = made;
    }
    return values[value] = any;
  }

  /// Whether the end of a block can go this way.
  bool takes(Edge edge) {
    auto fork = dyn_cast<cf::CondBranchOp>(edge.first->getTerminator());
    if (!fork || fork.getTrueDest() == fork.getFalseDest())
      return true;
    Any test = at(fork.getCondition());
    return test && test->contains(edge.second == 0);
  }

  /// Whether a run can come from the end of a block, or from the start of the
  /// routine, to an edge, by all tests that lead there.
  bool reaches(Edge edge, Block *start) {
    auto *node = dominance.getNode(edge.first);
    if (!node || !takes(edge))
      return false;
    for (; node && node->getBlock() != start; node = node->getIDom())
      if (Block *block = node->getBlock(); block->getSinglePredecessor())
        if (!takes(edgesTo(block).front()))
          return false;
    return true;
  }
};

} // namespace

Loop::Loop(Block *header, DominanceInfo &dominance)
    : header(header), dominance(dominance) {
  for (Edge edge : edgesTo(header))
    (dominance.dominates(header, edge.first) ? back : in).push_back(edge);
  if (back.empty())
    return;
  llvm::SetVector<Value> work;
  for (Edge edge : in)
    for (unsigned n = 0; n < header->getNumArguments(); ++n)
      work.insert(givenBy(edge, n));
  for (size_t n = 0; n < work.size(); ++n) {
    Value value = work[n];
    if (Operation *op = computes(value))
      work.insert(op->operand_begin(), op->operand_end());
    else if (!matchPattern(value, m_Constant()))
      starts.push_back(value);
  }
  if (starts.empty())
    starts.push_back(Value());
}

SmallVector<Loop::Tuple> Loop::run(Value root, Sets &sets, const Facts &facts,
                                   llvm::BitVector &open) const {
  SmallVector<Tuple> found;
  Any all = root ? facts.known(root) : nullptr;
  if (all && all->few.empty()) {
    open.set();
    return found;
  }
  // The loop can start without the root, over an edge that does not need it.
  int none = 0;
  for (int number : all ? all->few : ArrayRef<int>(none)) {
    Turn before{header, dominance, sets, facts, llvm::DenseMap<Value, Any>()};
    if (all)
      before.values[root] = sets.of(number, all->from);
    SmallVector<Tuple> tuples;
    // Add the tuple that an edge gives. An argument that is not one number
    // there is open, and so are all after more turns than a set has numbers.
    auto add = [&](Turn &turn, Edge edge, Block *start) {
      if (!turn.reaches(edge, start))
        return;
      Tuple tuple(open.size(), nullptr);
      for (unsigned n = 0; n < open.size(); ++n) {
        if (open.test(n))
          continue;
        tuple[n] = turn.at(givenBy(edge, n));
        if (!tuple[n])
          return;
        if (tuple[n]->low != tuple[n]->high)
          open.set(n);
      }
      if (llvm::is_contained(tuples, tuple))
        return;
      if (tuples.size() == Sets::Few)
        open.set();
      tuples.push_back(tuple);
    };
    unsigned closed = open.count();
    for (Edge edge : in)
      add(before, edge, nullptr);
    for (size_t n = 0; n < tuples.size() && open.count() == closed; ++n) {
      Turn turn = before;
      for (auto [argument, any] : llvm::zip(header->getArguments(), tuples[n]))
        if (any)
          turn.values[argument] = any;
      for (Edge edge : back)
        add(turn, edge, header);
    }
    // What was found so far rests on an argument that is open now.
    if (open.count() != closed)
      return open.all() ? SmallVector<Tuple>() : run(root, sets, facts, open);
    found.append(tuples);
  }
  return found;
}
