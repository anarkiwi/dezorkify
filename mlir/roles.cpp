//===- roles.cpp - Backward requirements on SSA values --------------------===//

#include "roles.h"
#include "basis.h"
#include "mlir/Dialect/ControlFlow/IR/ControlFlowOps.h"
#include "mlir/IR/Matchers.h"
#include "objects.h"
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

  void visit(Operation *op) {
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
      if (dispatch.getComplete() && !dispatch.getTargets().empty()) {
        require(dispatch.getAddress(), Routine);
        for (auto target :
             dispatch.getTargets().getAsRange<FlatSymbolRefAttr>())
          call(op, target.getValue(), dispatch.getArguments());
        return;
      }
      if (!dispatch.getComplete())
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

Attribute fact(Operation *op, StringRef name, unsigned i) {
  auto list = op->getAttrOfType<ArrayAttr>(name);
  return list && i < list.size() ? list[i] : Attribute();
}

bool contains(Attribute attr, int16_t n) {
  if (auto set = dyn_cast_if_present<z::NumbersAttr>(attr))
    return llvm::binary_search(set.getNumbers(), n);
  if (auto range = dyn_cast_if_present<z::RangeAttr>(attr))
    return n >= range.getLow() && n <= range.getHigh() &&
           (n - range.getLow()) % range.getStride() == 0;
  return true;
}

/// Enumerate an exact set or strided range. An unknown index can be bounded
/// by z.ends only when each possible base starts one of those tables.
bool addresses(Operation *op, unsigned base, int width,
               function_ref<void(unsigned)> visit) {
  auto bases = dyn_cast_if_present<z::NumbersAttr>(fact(op, "z.in", base));
  if (!bases)
    return false;
  auto index = fact(op, "z.in", base + 1);
  auto indices = dyn_cast_if_present<z::NumbersAttr>(index);
  auto range = dyn_cast_if_present<z::RangeAttr>(index);
  auto ends = op->getAttrOfType<ArrayAttr>("z.ends");
  // A product larger than the whole address space is covered by the
  // enclosing span instead of visiting the same words repeatedly.
  uint64_t count = indices          ? indices.getNumbers().size()
                   : range && !ends ? 1 + (range.getHigh() - range.getLow()) /
                                              range.getStride()
                                    : 0;
  if (count * bases.getNumbers().size() > 65536)
    return false;
  for (uint16_t start : bases.getNumbers()) {
    if (indices) {
      for (int i : indices.getNumbers())
        visit(uint16_t(start + width * i));
    } else if (ends) {
      auto tables = ends.getAsRange<z::EndAttr>();
      auto table = llvm::find_if(
          tables, [&](auto end) { return end.getStart() == start; });
      if (table == tables.end())
        return false;
      for (int at = start; at + width <= (*table).getEnd(); at += width)
        if (contains(index, (at - start) / width))
          visit(at);
    } else if (range) {
      for (int i = range.getLow(); i <= range.getHigh(); i += range.getStride())
        visit(uint16_t(start + width * i));
    } else {
      return false;
    }
  }
  return true;
}

struct Reads {
  unsigned roles = 0;
  SmallVector<Operation *, 1> sources;
};

/// Stores of either width and overlapping unaligned reads bar relocation.
/// Readers that interpret an aligned word as a number are also blockers.
class MemoryUses {
  ArrayRef<char> bytes;
  const Requirements &requirements;
  unsigned dynamicEnd, globals;
  z::Objects objects;
  llvm::BitVector blocked{1 << 16};
  DenseMap<unsigned, Reads> reads;

  unsigned word(unsigned at) const {
    return uint8_t(bytes[at]) * 256 + uint8_t(bytes[at + 1]);
  }

  void block(unsigned at, unsigned width) {
    if (at < blocked.size())
      blocked.set(at, at + std::min(width, blocked.size() - at));
  }

  // Unknown offsets still stay inside the tables named by the forward
  // solver. A property owner denotes all data with that property number.
  void unknown(Operation *op, unsigned i, bool write) {
    auto ends = op->getAttrOfType<ArrayAttr>("z.ends");
    auto owners = dyn_cast_if_present<z::NumbersAttr>(
        fact(op, write ? "z.apart" : "z.from", i));
    if (owners && objects)
      for (int n : owners.getNumbers()) {
        if (n <= z::DataOf || n > z::DataOf + objects.numbers()) {
          if (!ends)
            return block(0, write ? dynamicEnd : blocked.size());
          continue;
        }
        for (auto part : objects.data(n - z::DataOf))
          block(part.address, part.size);
      }
    if (ends)
      for (auto end : ends.getAsRange<z::EndAttr>())
        block(end.getStart(), end.getEnd() - end.getStart());
    else if (!owners || !objects)
      block(0, write ? dynamicEnd : blocked.size());
  }

  void span(Operation *op, unsigned index, unsigned length, bool write,
            bool nullable = false) {
    if (!length)
      return;
    auto bases = dyn_cast_if_present<z::NumbersAttr>(fact(op, "z.in", index));
    if (!bases)
      return unknown(op, index, write);
    for (uint16_t start : bases.getNumbers())
      if ((start || !nullable) && (!write || start < dynamicEnd))
        block(start, write ? std::min(length, dynamicEnd - start) : length);
  }

  void load(Operation *op, unsigned at) {
    if (at < 64 || at + 1 >= bytes.size())
      return block(at, 2);
    unsigned value = word(at);
    if (value == 0 || value == 65535)
      return block(at, 2);
    unsigned roles = requirements.get(op->getResult(0));
    if (roles & Numeric)
      block(at, 2);
    if (!(roles & Address))
      return;
    Attribute out = fact(op, "z.out", 0);
    if (!out || isa<UnitAttr>(out) || !contains(out, value))
      roles |= Numeric;
    auto &entry = reads[at];
    entry.roles |= roles;
    if (entry.sources.empty() || entry.sources.back() != op)
      entry.sources.push_back(op);
  }

public:
  MemoryUses(ArrayRef<char> bytes, unsigned dynamicEnd,
             const Requirements &requirements)
      : bytes(bytes), requirements(requirements), dynamicEnd(dynamicEnd),
        globals(word(12)), objects(bytes, bytes.front()) {}

  void visit(Operation *op) {
    if (isa<z::Loadw, z::Loadb, z::Storew, z::Storeb>(op)) {
      bool write = isa<z::Storew, z::Storeb>(op);
      unsigned width = isa<z::Loadw, z::Storew>(op) ? 2 : 1;
      if (!addresses(op, write ? 1 : 0, width, [&](unsigned at) {
            if (write || width == 1)
              block(at, width);
            else
              load(op, at);
          }))
        unknown(op, write ? 1 : 0, write);
    } else if (auto get = dyn_cast<z::Get>(op)) {
      load(op, globals + 2 * (get.getVariable() - 16));
    } else if (auto set = dyn_cast<z::Set>(op)) {
      block(globals + 2 * (set.getVariable() - 16), 2);
    } else if (isa<z::Getvar, z::Setvar>(op)) {
      auto numbers = dyn_cast_if_present<z::NumbersAttr>(fact(op, "z.in", 0));
      if (!numbers)
        return block(globals, 480);
      for (uint8_t n : numbers.getNumbers())
        if (n >= 16)
          block(globals + (n - 16) * 2, 2);
    } else if (isa<z::Prop, z::Setprop>(op)) {
      if (!objects)
        return block(0, dynamicEnd);
      Attribute ids = fact(op, "z.in", 0), numbers = fact(op, "z.in", 1);
      for (auto cell : objects.within(0, bytes.size() - 1)) {
        if (!contains(numbers, cell.number) ||
            (cell.object && !contains(ids, cell.object)))
          continue;
        if (cell.size == 2 && isa<z::Prop>(op))
          load(op, cell.address);
        else
          block(cell.address, cell.size);
      }
    } else if (isa<z::Line>(op)) {
      // The one-byte lengths are mutable. A word of input takes four bytes.
      span(op, 0, 2 + UINT8_MAX, true);
      span(op, 1, 2 + 4 * UINT8_MAX, true, true);
    } else if (isa<z::Copy>(op)) {
      unsigned length = 1 << 15;
      Attribute sizes = fact(op, "z.in", 2);
      if (auto all = dyn_cast_if_present<z::NumbersAttr>(sizes))
        length = std::max(std::abs(all.getNumbers().front()),
                          std::abs(all.getNumbers().back()));
      else if (auto range = dyn_cast_if_present<z::RangeAttr>(sizes))
        length = std::max(std::abs(range.getLow()), std::abs(range.getHigh()));
      span(op, 0, length, false);
      span(op, 1, length, true, true);
    } else if (isa<z::Scan>(op)) {
      auto counts = dyn_cast_if_present<z::NumbersAttr>(fact(op, "z.in", 2));
      auto forms = dyn_cast_if_present<z::NumbersAttr>(fact(op, "z.in", 3));
      if (!counts || !forms)
        return unknown(op, 1, false);
      unsigned fields = 0, stride = 0;
      for (uint16_t n : counts.getNumbers())
        fields = std::max<unsigned>(fields, n);
      for (int n : forms.getNumbers())
        stride = std::max<unsigned>(stride, n & 127);
      if (fields)
        span(op, 1, (fields - 1) * stride + 2, false);
    } else if (auto sys = dyn_cast<z::Sys>(op); sys && sys.getWrites()) {
      StringRef name = sys.getName();
      if (name == "get_cursor" || name == "read_mouse")
        span(op, 0, name == "read_mouse" ? 8 : 4, true);
      else if (name == "picture_data")
        span(op, 1, 4, true);
      else if (name == "encode_text")
        span(op, 3, 6, true);
      else if (name == "tokenise")
        span(op, 1, 2 + 4 * UINT8_MAX, true);
      else if (name == "output_stream") {
        if (contains(fact(op, "z.in", 0), 3))
          span(op, 1, dynamicEnd, true);
      } else if (name != "save_undo" && name != "restore_undo" &&
                 name != "save")
        block(0, dynamicEnd);
    }
  }

  void emit(z::Roles &result) {
    for (auto &[at, uses] : reads) {
      StringRef role = "conflict";
      if (!blocked[at] && !blocked[at + 1] && !reads.count(at - 1) &&
          !reads.count(at + 1)) {
        if (uses.roles == Routine)
          role = "routine";
        if (uses.roles == Text)
          role = "text";
        if (uses.roles == Table)
          role = "table";
      }
      result.conflicts += role == "conflict";
      result.words[at] = {word(at), role, std::move(uses.sources)};
    }
  }
};

} // namespace

z::Roles::Roles(ModuleOp module) {
  auto data = module->getAttrOfType<DenseIntElementsAttr>("z.bytes");
  auto assumes = module->getAttrOfType<ArrayAttr>("z.assumes");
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
  SmallVector<Operation *> live;
  for (auto fn : module.getOps<func::FuncOp>())
    for (Block &block : fn.getBody())
      for (Operation &op : block) {
        if (op.hasAttr("z.never"))
          break;
        requirements.visit(&op);
        live.push_back(&op);
      }
  visits = requirements.solve();
  SmallVector<char> bytes;
  for (APInt byte : data.getValues<APInt>()) {
    bytes.push_back(byte.getZExtValue());
    if (bytes.size() == 65536)
      break;
  }
  auto dynamic = module->getAttrOfType<IntegerAttr>("z.dynamic_end");
  MemoryUses memory(bytes, dynamic ? dynamic.getInt() : bytes.size(),
                    requirements);
  for (Operation *op : live)
    memory.visit(op);
  memory.emit(*this);
}
