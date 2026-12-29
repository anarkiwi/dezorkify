//===- memory.cpp - Reaching definitions of Z-machine fields --------------===//

#include "memory.h"
#include "equal.h"
#include "mlir/IR/Matchers.h"
#include "z.h"

using namespace mlir;
using namespace z;

namespace {

bool privateWrite(Operation *op) { return isa<Push, Pop, RandomOp>(op); }

/// A byte displacement and the SSA terms of an address modulo 65536.
struct Field {
  Value base, index;
  unsigned width;
  uint16_t offset = 0;
  bool valid = true;

  /// Strip only additions and subtractions by constants. Independent
  /// variables with identical ranges can still name different cells.
  Value term(Value v, int scale, const Equals &equals, func::CallOp call) {
    while (true) {
      if (!call) {
        v = equals.first(v);
        if (auto source = equals.memory.copyOf(v)) {
          v = source;
          continue;
        }
      }
      APInt n;
      if (matchPattern(v, m_ConstantInt(&n))) {
        offset += scale * n.getSExtValue();
        return {};
      }
      if (call) {
        auto arg = dyn_cast<BlockArgument>(v);
        if (arg && arg.getOwner()->isEntryBlock()) {
          v = call.getOperand(arg.getArgNumber());
          call = {};
          continue;
        }
      }
      Operation *op = v.getDefiningOp();
      if (!isa_and_present<arith::AddIOp, arith::SubIOp>(op))
        break;
      if (matchPattern(op->getOperand(1), m_ConstantInt(&n))) {
        offset += (isa<arith::AddIOp>(op) ? scale : -scale) * n.getSExtValue();
        v = op->getOperand(0);
      } else if (isa<arith::AddIOp>(op) &&
                 matchPattern(op->getOperand(0), m_ConstantInt(&n))) {
        offset += scale * n.getSExtValue();
        v = op->getOperand(1);
      } else
        break;
    }
    // A local expression has no identity across two calls.
    if (call)
      valid = false;
    return v;
  }

  Field() = default;
  Field(Operation *op, const Equals &equals, func::CallOp call = {}) {
    unsigned i = isa<Storeb, Storew>(op);
    width = isa<Storew, Loadw>(op) ? 2 : 1;
    base = term(op->getOperand(i), 1, equals, call);
    index = term(op->getOperand(i + 1), width, equals, call);
  }

  enum Alias { Same, Apart, Unknown };
  Alias alias(const Field &other) const {
    if (!other.valid || base != other.base || index != other.index ||
        (index && width != other.width))
      return Unknown;
    if (offset == other.offset && width == other.width)
      return Same;
    return uint16_t(offset - other.offset) >= other.width &&
                   uint16_t(other.offset - offset) >= width
               ? Apart
               : Unknown;
  }
};

/// Substitute an incoming argument. Other stored values retain the
/// callee's conservative union across invocations.
Value actual(Value value, func::CallOp call) {
  if (call)
    if (auto arg = dyn_cast<BlockArgument>(value);
        arg && arg.getOwner()->isEntryBlock())
      return call.getOperand(arg.getArgNumber());
  return value;
}
} // namespace

void MemoryFlow::writesThrough(Value value, const Equals &equals,
                               function_ref<void(Write)> visit) const {
  Field relative;
  Value root = relative.term(value, 1, equals, {});
  if (auto it = stores.find(root); it != stores.end())
    for (Write write : it->second) {
      write.offset = int16_t(write.offset - relative.offset);
      visit(write);
    }
}

void MemoryFlow::summarize(ModuleOp module, DominanceInfo &dominance) {
  for (auto fn : module.getOps<func::FuncOp>()) {
    if (fn.isExternal())
      continue;
    SmallVector<Operation *> returns, writesTo;
    bool opaque = false, catches = false;
    for (Block &block : fn.getBody())
      for (Operation &op : block) {
        catches |= isa<Catch>(op);
        if (isa<func::ReturnOp>(op))
          returns.push_back(&op);
        else if (isa<Storeb, Storew>(op))
          writesTo.push_back(&op);
        else if (!privateWrite(&op) && writes(op))
          opaque = true;
      }
    // A throw can return from a catching routine without visiting an exit.
    if (catches || returns.empty())
      continue;
    for (Operation *store : writesTo)
      if (llvm::all_of(returns, [&](Operation *exit) {
            return dominance.properlyDominates(store, exit);
          }))
        required[fn.getNameAttr()].push_back(store);
    if (opaque || writesTo.size() > 1 ||
        (!writesTo.empty() && !required.contains(fn.getNameAttr())))
      continue;
    Summary summary{};
    if (!writesTo.empty())
      summary.store = writesTo.front();
    if (returns.size() == 1 && returns.front()->getNumOperands() == 1)
      summary.result = returns.front()->getOperand(0);
    summaries[fn.getNameAttr()] = summary;
  }
}

std::pair<Value, Value> MemoryFlow::pushed(Operation *call, Pull pull) const {
  auto it = stacks.find(call);
  if (it == stacks.end() || it->second.base != pull.base)
    return {};
  return {it->second.slots.lookup(uint16_t(2 * pull.displacement)),
          it->second.free};
}

void MemoryFlow::resolve(const Equals &equals, DominanceInfo &dominance,
                         ArrayRef<MemoryVersion> versions,
                         const DenseMap<Block *, unsigned> &exits,
                         ArrayRef<std::pair<Operation *, unsigned>> reads) {
  auto summary = [&](func::CallOp call) -> const Summary * {
    auto it = summaries.find(call.getCalleeAttr().getAttr());
    return it == summaries.end() ? nullptr : &it->second;
  };
  auto define = [&](Operation *op, Sources found) {
    if (found.width == 2 && !found.pullIndex && found.values.size() == 1) {
      Value value = found.values.front();
      if (value.getParentRegion() == op->getParentRegion() &&
          dominance.dominates(value, op))
        copies[op->getResult(0)] = value;
    }
    definitions.try_emplace(op, std::move(found));
  };
  // Express each reaching payload store relative to the free count passed
  // to the callee. A merge or an unrelated write ends the known prefix.
  auto saveStack = [&](Operation *op, unsigned id) {
    Operation *header = versions[id].write;
    APInt n;
    if (!isa_and_present<Storew>(header) ||
        !matchPattern(header->getOperand(2), m_Zero()) ||
        !matchPattern(header->getOperand(1), m_ConstantInt(&n)))
      return;
    Stack stack;
    stack.base = unsigned(n.getZExtValue());
    stack.free = header->getOperand(0);
    Field free;
    Value root = free.term(stack.free, 2, equals, {});
    for (id = versions[id].before; id; id = versions[id].before) {
      auto *write = versions[id].write;
      if (!isa_and_present<Storew>(write))
        break;
      Field slot(write, equals);
      if (slot.base)
        break;
      if (!slot.index && slot.offset == stack.base)
        continue;
      if (slot.index != root || (slot.offset - stack.base) % 2)
        break;
      unsigned by = uint16_t(slot.offset - stack.base - free.offset);
      stack.slots.try_emplace(by, write->getOperand(0));
    }
    if (!stack.slots.empty())
      stacks.try_emplace(op, std::move(stack));
  };
  llvm::SmallPtrSet<Operation *, 8> entryLoads;
  for (auto [op, version] : reads) {
    if (isa<func::CallOp, Dispatch>(op))
      saveStack(op, version);
    if (isa<Dispatch>(op))
      continue;
    if (!version && isa<Loadw>(op))
      entryLoads.insert(op);
    Operation *load = op;
    auto call = dyn_cast<func::CallOp>(op);
    if (call) {
      auto *info = summary(call);
      if (!info || !info->result)
        continue;
      if (auto arg = dyn_cast<BlockArgument>(info->result);
          arg && arg.getOwner()->isEntryBlock()) {
        define(op, {2, {actual(info->result, call)}});
        continue;
      }
      load = info->result.getDefiningOp();
      if (info->store || !isa_and_present<Loadb, Loadw>(load))
        continue;
    }
    Field field(load, equals, call);
    if (!field.valid)
      continue;
    if (auto *store = versions[version].write;
        !call && store &&
        (field.width == 2 ? isa<Storew>(store) : isa<Storeb>(store)) &&
        equals.first(store->getOperand(2)) == equals.first(load->getOperand(1)))
      candidates[load] = store;
    Sources found{field.width, {}};
    // A user-stack pull writes its new free count before reading that slot.
    // Split off index zero modulo 32768. On every other path header writes
    // cannot touch the payload, even across several pushes and pulls.
    Value stack;
    if (auto *header = versions[version].write;
        !call && field.index && isa<Loadw>(load) &&
        isa_and_present<Storew>(header) &&
        equals.first(header->getOperand(1)) ==
            equals.first(load->getOperand(0)) &&
        equals.first(header->getOperand(0)) ==
            equals.first(load->getOperand(1)) &&
        matchPattern(header->getOperand(2), m_Zero())) {
      stack = equals.first(load->getOperand(0));
      found.pullIndex = load->getOperand(1);
    }
    SmallVector<unsigned> work{version};
    llvm::SmallDenseSet<unsigned, 8> seen;
    bool complete = true, entry = false, merged = false;
    while (!work.empty()) {
      unsigned id = work.pop_back_val();
      if (!seen.insert(id).second)
        continue;
      auto [write, merge, before] = versions[id];
      if (merge) {
        merged = true;
        // A term defined inside a loop need not denote the same address
        // on the previous traversal of its header.
        auto invariant = [&](Value term) {
          return !term ||
                 dominance.properlyDominates(term.getParentBlock(), merge);
        };
        if (!invariant(field.base) || !invariant(field.index)) {
          complete = false;
          break;
        }
        for (auto *pred : merge->getPredecessors())
          if (auto it = exits.find(pred); it != exits.end())
            work.push_back(it->second);
        continue;
      }
      if (!write) {
        entry = !id;
        complete = false;
        break;
      }
      auto callee = dyn_cast<func::CallOp>(write);
      if (callee)
        if (auto *info = summary(callee))
          write = info->store;
      if (!write || privateWrite(write)) {
        work.push_back(before);
        continue;
      }
      if (!isa<Storeb, Storew>(write)) {
        complete = false;
        break;
      }
      if (stack && !callee && isa<Storew>(write) &&
          equals.first(write->getOperand(1)) == stack &&
          matchPattern(write->getOperand(2), m_Zero())) {
        work.push_back(before);
        continue;
      }
      auto alias = field.alias(Field(write, equals, callee));
      if (alias == Field::Unknown) {
        complete = false;
        break;
      }
      if (alias == Field::Apart)
        work.push_back(before);
      else
        found.values.push_back(actual(write->getOperand(0), callee));
    }
    if (complete && !found.values.empty())
      define(op, std::move(found));
    if (entry && !merged && stack && !field.base) {
      auto *free = field.index.getDefiningOp();
      APInt n;
      if (entryLoads.contains(free) &&
          equals.first(free->getOperand(0)) == stack &&
          matchPattern(free->getOperand(1), m_Zero()) &&
          matchPattern(stack, m_ConstantInt(&n))) {
        unsigned base = n.getZExtValue();
        Field count;
        count.term(op->getOperand(1), 1, equals, {});
        inputs[op->getParentOp()].push_back({op, base, count.offset});
      }
    }
  }

  auto record = [&](Operation *op, func::CallOp call) {
    Field field(op, equals, call);
    if (!field.valid || !field.base)
      return;
    stores[field.base].push_back({call ? call.getOperation() : op, field.index,
                                  field.offset, int(field.width)});
  };
  for (const auto &version : versions) {
    Operation *op = version.write;
    if (isa_and_present<Storew, Storeb>(op))
      record(op, {});
    if (auto call = dyn_cast_if_present<func::CallOp>(op)) {
      auto it = required.find(call.getCalleeAttr().getAttr());
      if (it != required.end())
        for (Operation *store : it->second)
          record(store, call);
    }
  }
}
