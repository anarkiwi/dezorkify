//===- loops.cpp - Loops whose turns can all be run -----------------------===//

#include "loops.h"
#include "mlir/Dialect/ControlFlow/IR/ControlFlowOps.h"
#include "mlir/IR/Matchers.h"
#include "z.h"
#include "llvm/ADT/SetVector.h"
#include <numeric>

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

/// An induction step with a constant difference.
static int step(Value next, Value current) {
  Operation *op = next.getDefiningOp();
  APInt by;
  if (!isa_and_present<arith::AddIOp, arith::SubIOp>(op))
    return 0;
  auto lhs = op->getOperand(0), rhs = op->getOperand(1);
  if (isa<arith::AddIOp>(op) && rhs == current)
    std::swap(lhs, rhs);
  if (lhs != current || !matchPattern(rhs, m_ConstantInt(&by)))
    return 0;
  return (isa<arith::AddIOp>(op) ? 1 : -1) * by.getSExtValue();
}

void Loop::cursors(Sets &sets, const Facts &facts,
                   llvm::function_ref<bool(Operation *, Any)> excludesFlags,
                   MutableArrayRef<std::optional<Any>> values) const {
  if (in.size() != 1 || back.size() != 1)
    return;
  auto required = [&](Operation *load) {
    Block *body = load->getBlock();
    Block *guard = body->getSinglePredecessor();
    if (!guard || !dominance.dominates(header, guard) ||
        !dominance.dominates(guard, back.front().first))
      return false;
    auto branch = dyn_cast<cf::CondBranchOp>(guard->getTerminator());
    if (!branch)
      return false;
    auto cmp = branch.getCondition().getDefiningOp<arith::CmpIOp>();
    if (!cmp || (cmp.getPredicate() != arith::CmpIPredicate::eq &&
                 cmp.getPredicate() != arith::CmpIPredicate::ne))
      return false;
    auto arg = dyn_cast<BlockArgument>(cmp.getLhs());
    APInt initial, test;
    if (!arg || arg.getOwner() != header ||
        !matchPattern(givenBy(in.front(), arg.getArgNumber()),
                      m_ConstantInt(&initial)) ||
        !matchPattern(cmp.getRhs(), m_ConstantInt(&test)))
      return false;
    bool equal = cmp.getPredicate() == arith::CmpIPredicate::eq;
    return branch->getSuccessor((initial == test) != equal) == body;
  };
  for (auto [i, ptr] : llvm::enumerate(header->getArguments())) {
    int by = step(givenBy(back.front(), i), ptr);
    if (!by || values[i])
      continue;
    Any start = facts.known(givenBy(in.front(), i));
    if (!start || !start->payload)
      continue;
    int stride = std::gcd(std::gcd(start->payload, by), 1 << 16);
    if (stride == 1)
      continue;
    for (Operation *load : ptr.getUsers()) {
      if (load->getOperand(0) != ptr || !excludesFlags(load, start) ||
          !required(load))
        continue;
      // A sentinel can enter the header, but cannot reach the first latch.
      int low = Least + (sets.addressesOnly(start)->low - Least) % stride;
      values[i] = sets.join(start, sets.range(low, Most, stride, start->from));
      break;
    }
  }
}

void Loop::countdown(Sets &sets, const Facts &facts,
                     MutableArrayRef<std::optional<Any>> values) const {
  if (in.size() != 1 || back.size() != 1)
    return;
  auto branch = dyn_cast<cf::CondBranchOp>(header->getTerminator());
  if (!branch)
    return;
  auto cmp = branch.getCondition().getDefiningOp<arith::CmpIOp>();
  if (!cmp || !matchPattern(cmp.getRhs(), m_Zero()))
    return;
  using Is = arith::CmpIPredicate;
  if (cmp.getPredicate() != Is::slt && cmp.getPredicate() != Is::sge)
    return;
  Block *body = branch->getSuccessor(cmp.getPredicate() == Is::slt);
  if (body->getSinglePredecessor() != header ||
      !dominance.dominates(body, back.front().first))
    return;
  for (auto [n, count] : llvm::enumerate(header->getArguments())) {
    if (givenBy(back.front(), n) != cmp.getLhs() ||
        step(cmp.getLhs(), count) != -1)
      continue;
    Any size = facts.known(givenBy(in.front(), n));
    if (!size || size->low == Least)
      return;
    for (auto [i, arg] : llvm::enumerate(header->getArguments())) {
      int by = step(givenBy(back.front(), i), arg);
      if (!by || values[i])
        continue;
      Any start = facts.known(givenBy(in.front(), i));
      if (!start)
        continue;
      int distance = by * std::max(0, size->high);
      int low = start->low + std::min(0, distance);
      int high = start->high + std::max(0, distance);
      if (low >= Least && high <= Most)
        values[i] =
            sets.range(low, high, std::gcd(start->stride, by), start->from);
    }
    return;
  }
}

std::optional<Loop::Layout> Loop::layout() const {
  if (in.size() != 1 || back.size() != 1)
    return {};
  Edge latch = back.front();
  Edge guard = latch;
  while (guard.first != header && guard.first->getSinglePredecessor() &&
         isa<cf::BranchOp>(guard.first->getTerminator()))
    guard = edgesTo(guard.first).front();
  auto branch = dyn_cast<cf::CondBranchOp>(guard.first->getTerminator());
  if (!branch)
    return {};
  auto cmp = branch.getCondition().getDefiningOp<arith::CmpIOp>();
  if (!cmp)
    return {};
  auto test = cmp.getPredicate();
  if (guard.second)
    test = arith::invertPredicate(test);
  APInt bound;
  using Is = arith::CmpIPredicate;
  if (!matchPattern(cmp.getRhs(), m_ConstantInt(&bound)) ||
      !((test == Is::sge && bound == 1) || (test == Is::sgt && bound == 0)))
    return {};
  // The back edge carries the decremented count only when it stays positive.
  for (auto [n, count] : llvm::enumerate(header->getArguments())) {
    if (givenBy(latch, n) != cmp.getLhs() || step(cmp.getLhs(), count) != -1)
      continue;
    Operation *load = givenBy(in.front(), n).getDefiningOp();
    if (!isa_and_present<Loadb, Loadw>(load) ||
        !matchPattern(load->getOperand(1), m_Zero()))
      continue;
    Value base = load->getOperand(0);
    for (auto [i, ptr] : llvm::enumerate(header->getArguments())) {
      int first = step(givenBy(in.front(), i), base);
      int stride = step(givenBy(latch, i), ptr);
      if (first > 0 && stride > 0)
        return Layout{load, unsigned(i), first, stride};
    }
  }
  return {};
}

std::optional<std::pair<unsigned, Any>>
Loop::records(Sets &sets, const Facts &facts) const {
  auto shape = layout();
  if (!shape)
    return {};
  auto [load, i, first, stride] = *shape;
  Any roots = facts.known(load->getOperand(0));
  if (!roots || roots->all().empty())
    return {};
  // Starts are sorted. For overlapping tables, emit each progression
  // only beyond its previous end, even when the counts are large.
  SmallVector<int> records;
  SmallVector<int> ends(stride, INT16_MIN);
  for (int root : roots->all()) {
    Any size = facts.compute(load, {sets.of(root), sets.of(0)});
    if (!size || size->low != size->high || size->low <= 0)
      return {};
    int start = root + first;
    int end = start + stride * size->low;
    if (end > (root < 0 ? 0 : 1 << 16))
      return {};
    int &previous = ends[(start - INT16_MIN) % stride];
    for (int at = std::max(start, previous); at < end; at += stride)
      records.push_back(int16_t(at));
    previous = std::max(previous, end);
  }
  return std::make_pair(i, sets.of(records, roots->from, true));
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
