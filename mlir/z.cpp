//===- z.cpp - The dialect of the Z-machine as a plugin of mlir-opt -------===//

#include "z.h"
#include "mlir/IR/Builders.h"
#include "mlir/IR/OpImplementation.h"
#include "mlir/Tools/Plugins/DialectPlugin.h"
#include "mlir/Tools/Plugins/PassPlugin.h"
#include "llvm/ADT/TypeSwitch.h"
#include "llvm/Config/llvm-config.h"

using namespace mlir;

#include "ZDialect.cpp.inc"
#include "ZEnums.cpp.inc"

#define GET_ATTRDEF_CLASSES
#include "ZAttrs.cpp.inc"

#define GET_OP_CLASSES
#include "Z.cpp.inc"

void z::ZDialect::initialize() {
  addAttributes<
#define GET_ATTRDEF_LIST
#include "ZAttrs.cpp.inc"
      >();
  addOperations<
#define GET_OP_LIST
#include "Z.cpp.inc"
      >();
}

//===----------------------------------------------------------------------===//
// Attributes of modules and functions
//===----------------------------------------------------------------------===//

static constexpr StringLiteral Version = "z.version";

LogicalResult z::ZDialect::verifyOperationAttribute(Operation *op,
                                                    NamedAttribute attr) {
  StringRef name = attr.getName();
  auto number = dyn_cast<IntegerAttr>(attr.getValue());
  auto within = [&](int64_t low, int64_t high) -> LogicalResult {
    if (number && low <= number.getInt() && number.getInt() <= high)
      return success();
    return op->emitOpError()
           << "needs '" << name << "' from " << low << " to " << high;
  };
  // What the analysis finds.
  auto isFact = [](Attribute fact) {
    return isa<z::NumbersAttr, z::RangeAttr, UnitAttr>(fact);
  };
  auto list = dyn_cast<ArrayAttr>(attr.getValue());
  if (name == "z.in" || name == "z.out") {
    size_t count = name == "z.in" ? op->getNumOperands() : op->getNumResults();
    if (list && list.size() == count && llvm::all_of(list, isFact))
      return success();
    return op->emitOpError()
           << "needs " << count << " facts in '" << name << "'";
  }
  if (name == "z.never") {
    if (isa<UnitAttr>(attr.getValue()))
      return success();
    return op->emitOpError() << "needs no value in '" << name << "'";
  }
  if (name == "z.needs" || name == "z.needs_globals") {
    size_t count = 240;
    if (name == "z.needs")
      count =
          op->hasAttr("z.never")
              ? 1
              : op->getNumOperands() + op->getNumResults() + isa<Dispatch>(op);
    auto needs = dyn_cast<DenseI8ArrayAttr>(attr.getValue());
    if (needs && size_t(needs.size()) == count)
      return success();
    return op->emitOpError()
           << "needs " << count << " bytes in '" << name << "'";
  }
  if (name == "z.from" || name == "z.apart") {
    if (list && llvm::all_of(list, isFact))
      return success();
    return op->emitOpError() << "needs facts in '" << name << "'";
  }
  if (name == "z.start_address" && isa<Loadb, Loadw, Storeb, Storew>(op))
    return within(0, UINT16_MAX - isa<Loadw, Storew>(op));
  if (name == "z.ends") {
    if (list && llvm::all_of(list, llvm::IsaPred<EndAttr>))
      return success();
    return op->emitOpError() << "needs ends in '" << name << "'";
  }
  if (name == "z.assumes") {
    if (list && llvm::all_of(list, llvm::IsaPred<StringAttr>))
      return success();
    return op->emitOpError() << "needs names in '" << name << "'";
  }
  if (name == "z.globals") {
    if (list && list.size() == 240 && llvm::all_of(list, isFact))
      return success();
    return op->emitOpError() << "needs 240 facts in '" << name << "'";
  }
  if (isa<ModuleOp>(op)) {
    if (name == Version)
      return within(3, 8);
    if (name == "z.without") {
      if (isa<DictionaryAttr>(attr.getValue()))
        return success();
      return op->emitOpError() << "needs lists of names in '" << name << "'";
    }
    if (name == "z.dynamic_end" || name == "z.static_end")
      return within(0, 1 << 16);
    if (name == "z.entry") {
      auto entry = dyn_cast<FlatSymbolRefAttr>(attr.getValue());
      if (entry && SymbolTable::lookupSymbolIn(op, entry))
        return success();
      return op->emitOpError() << "needs a function in '" << name << "'";
    }
    if (name == "z.dezorkify" || name == "z.sha256") {
      if (isa<StringAttr>(attr.getValue()))
        return success();
      return op->emitOpError() << "needs a string in '" << name << "'";
    }
    if (name == "z.bytes") {
      auto bytes = dyn_cast<DenseIntElementsAttr>(attr.getValue());
      if (bytes && bytes.getType().getRank() == 1 &&
          bytes.getElementType().isInteger(8))
        return success();
      return op->emitOpError() << "needs a row of bytes in '" << name << "'";
    }
  }
  if (isa<func::FuncOp>(op)) {
    if ((name == "z.source" || name == "z.frame") &&
        isa<DenseI32ArrayAttr>(attr.getValue()))
      return success();
    if (name == "z.address")
      return within(0, INT32_MAX);
    if (name == "z.basis" || name == "z.explicit") {
      if (isa<StringAttr>(attr.getValue()))
        return success();
      return op->emitOpError() << "needs a string in '" << name << "'";
    }
  }
  if (isa<arith::ConstantOp>(op) && name == "z.operand")
    return within(0, 7);
  if (isa<func::CallOp>(op) && name == "z.given")
    return within(0, 7);
  return op->emitOpError() << "has no attribute '" << name << "'";
}

//===----------------------------------------------------------------------===//
// Verifiers and effects
//===----------------------------------------------------------------------===//

LogicalResult z::Dispatch::verify() {
  if (getArguments().size() > 7)
    return emitOpError("gives more than 7 arguments");
  return success();
}

LogicalResult z::Dispatch::verifySymbolUses(SymbolTableCollection &symbols) {
  for (auto target : getTargets().getAsRange<FlatSymbolRefAttr>())
    if (!symbols.lookupNearestSymbolFrom<func::FuncOp>(*this, target))
      return emitOpError() << "has the target " << target
                           << ", which is no function";
  return success();
}

LogicalResult z::Print::verify() {
  size_t count = 1;
  switch (getKind()) {
  case PrintKind::Text:
  case PrintKind::Line:
    count = 0;
    break;
  case PrintKind::Table:
    count = 4;
    break;
  default:
    break;
  }
  if (getValues().size() != count)
    return emitOpError() << "needs " << count << " operands for '"
                         << stringifyPrintKind(getKind()) << "'";
  if (getAt().has_value() != (getKind() == PrintKind::Text))
    return emitOpError("has an address if it prints 'text', and only then");
  return success();
}

void z::Sys::getEffects(
    SmallVectorImpl<SideEffects::EffectInstance<MemoryEffects::Effect>>
        &effects) {
  std::array<SideEffects::Resource *, 5> parts = {
      Memory::get(), Globals::get(), Attributes::get(), Links::get(),
      z::Properties::get()};
  auto all = [&](auto *effect) {
    for (auto *part : parts)
      effects.emplace_back(effect, part);
  };
  if (getReads())
    all(MemoryEffects::Read::get());
  if (getWrites())
    all(MemoryEffects::Write::get());
  effects.emplace_back(MemoryEffects::Read::get(), Output::get());
  effects.emplace_back(MemoryEffects::Write::get(), Output::get());
}

//===----------------------------------------------------------------------===//
// Ranges
//===----------------------------------------------------------------------===//

static ConstantIntRanges upTo(uint64_t last) {
  return ConstantIntRanges::fromUnsigned(APInt(16, 0), APInt(16, last));
}

void z::Loadb::inferResultRanges(ArrayRef<ConstantIntRanges>,
                                 SetIntRangeFn set) {
  set(getValue(), upTo(255));
}

/// The most that a number about objects can be in version 3, or in any.
static void upTo(Operation *op, SetIntRangeFn set, unsigned old,
                 unsigned most) {
  auto module = op->getParentOfType<ModuleOp>();
  auto version =
      module ? module->getAttrOfType<IntegerAttr>(Version) : IntegerAttr();
  set(op->getResult(0), upTo(version && version.getInt() == 3 ? old : most));
}

/// Object numbers are bytes in version 3 (S 12.3.1).
static void setObject(Operation *op, SetIntRangeFn set) {
  upTo(op, set, 255, 65535);
}

void z::Parent::inferResultRanges(ArrayRef<ConstantIntRanges>,
                                  SetIntRangeFn set) {
  setObject(*this, set);
}

void z::Sibling::inferResultRanges(ArrayRef<ConstantIntRanges>,
                                   SetIntRangeFn set) {
  setObject(*this, set);
}

void z::Child::inferResultRanges(ArrayRef<ConstantIntRanges>,
                                 SetIntRangeFn set) {
  setObject(*this, set);
}

/// A size byte of version 3 has 5 bits for the number and 3 for the size, and a
/// later one has 6 for each (S 12.4).
void z::Propnext::inferResultRanges(ArrayRef<ConstantIntRanges>,
                                    SetIntRangeFn set) {
  upTo(*this, set, 31, 63);
}

void z::Proplen::inferResultRanges(ArrayRef<ConstantIntRanges>,
                                   SetIntRangeFn set) {
  upTo(*this, set, 8, 64);
}

void z::Arguments::inferResultRanges(ArrayRef<ConstantIntRanges>,
                                     SetIntRangeFn set) {
  set(getCount(), upTo(7));
}

void z::Line::inferResultRanges(ArrayRef<ConstantIntRanges>,
                                SetIntRangeFn set) {
  set(getKey(), upTo(255));
  set(getLate(), ConstantIntRanges::maxRange(1));
}

void z::Key::inferResultRanges(ArrayRef<ConstantIntRanges>, SetIntRangeFn set) {
  set(getKey(), upTo(255));
  set(getLate(), ConstantIntRanges::maxRange(1));
}

void z::RandomOp::inferResultRanges(ArrayRef<ConstantIntRanges> in,
                                    SetIntRangeFn set) {
  APInt zero(16, 0), low(16, in[0].smin().isStrictlyPositive());
  set(getValue(), ConstantIntRanges::fromSigned(
                      low, llvm::APIntOps::smax(in[0].smax(), zero)));
}

/// Towards 0 as the divisor grows, and in order of the dividend, so that the
/// ends are at corners. A divisor that is 0 breaks a rule.
void z::Div::inferResultRanges(ArrayRef<ConstantIntRanges> in,
                               SetIntRangeFn set) {
  if (!in[1].smin().isStrictlyPositive())
    return set(getValue(), ConstantIntRanges::maxRange(16));
  APInt low = in[0].smin().sdiv(in[0].smin().isNegative() ? in[1].smin()
                                                          : in[1].smax());
  APInt high = in[0].smax().sdiv(in[0].smax().isNegative() ? in[1].smax()
                                                           : in[1].smin());
  set(getValue(), ConstantIntRanges::fromSigned(low, high));
}

/// The remainder is nearer to 0 than the divisor, no further than the dividend,
/// and on the same side as that.
void z::Rem::inferResultRanges(ArrayRef<ConstantIntRanges> in,
                               SetIntRangeFn set) {
  int64_t divisor = std::max(std::abs(in[1].smin().getSExtValue()),
                             std::abs(in[1].smax().getSExtValue()));
  int64_t most = std::max<int64_t>(divisor - 1, 0);
  int64_t low = std::clamp<int64_t>(in[0].smin().getSExtValue(), -most, 0);
  int64_t high = std::clamp<int64_t>(in[0].smax().getSExtValue(), 0, most);
  set(getValue(), ConstantIntRanges::fromSigned(APInt(16, low, true),
                                                APInt(16, high, true)));
}

/// The places of a shift to the right by a constant, which keeps the order of
/// values.
static std::optional<unsigned> placesRight(const ConstantIntRanges &range) {
  auto places = range.getConstantValue();
  if (!places || places->isStrictlyPositive())
    return std::nullopt;
  return std::min<int64_t>(-places->getSExtValue(), 16);
}

void z::Lsh::inferResultRanges(ArrayRef<ConstantIntRanges> in,
                               SetIntRangeFn set) {
  if (auto n = placesRight(in[1]))
    set(getValue(), ConstantIntRanges::fromUnsigned(in[0].umin().lshr(*n),
                                                    in[0].umax().lshr(*n)));
  else
    set(getValue(), ConstantIntRanges::maxRange(16));
}

void z::Ash::inferResultRanges(ArrayRef<ConstantIntRanges> in,
                               SetIntRangeFn set) {
  if (auto n = placesRight(in[1]))
    set(getValue(), ConstantIntRanges::fromSigned(in[0].smin().ashr(*n),
                                                  in[0].smax().ashr(*n)));
  else
    set(getValue(), ConstantIntRanges::maxRange(16));
}

//===----------------------------------------------------------------------===//
// Constants
//===----------------------------------------------------------------------===//

Operation *z::ZDialect::materializeConstant(OpBuilder &builder, Attribute value,
                                            Type type, Location loc) {
  return arith::ConstantOp::materialize(builder, value, type, loc);
}

/// The value of an operation on two constants, if it has one.
static Attribute foldNumbers(Attribute lhs, Attribute rhs,
                             function_ref<std::optional<int>(int, int)> with) {
  auto a = dyn_cast_if_present<IntegerAttr>(lhs);
  auto b = dyn_cast_if_present<IntegerAttr>(rhs);
  if (!a || !b)
    return {};
  auto value = with(a.getInt(), b.getInt());
  return value ? IntegerAttr::get(a.getType(), int16_t(*value)) : Attribute();
}

OpFoldResult z::Div::fold(FoldAdaptor in) {
  return foldNumbers(in.getLhs(), in.getRhs(), [](int a, int b) {
    return b ? std::optional(a / b) : std::nullopt;
  });
}

OpFoldResult z::Rem::fold(FoldAdaptor in) {
  return foldNumbers(in.getLhs(), in.getRhs(), [](int a, int b) {
    return b ? std::optional(a % b) : std::nullopt;
  });
}

/// Shift by at most 16 places, after which no more changes.
static int shift(int value, int places) {
  return places < 0 ? value >> std::min(-places, 16)
                    : int(int64_t(value) << std::min(places, 16));
}

OpFoldResult z::Lsh::fold(FoldAdaptor in) {
  return foldNumbers(in.getLhs(), in.getRhs(), [](int a, int b) {
    return std::optional(shift(uint16_t(a), b));
  });
}

OpFoldResult z::Ash::fold(FoldAdaptor in) {
  return foldNumbers(in.getLhs(), in.getRhs(),
                     [](int a, int b) { return std::optional(shift(a, b)); });
}

extern "C" LLVM_ATTRIBUTE_WEAK DialectPluginLibraryInfo
mlirGetDialectPluginInfo() {
  return {MLIR_PLUGIN_API_VERSION, "z", LLVM_VERSION_STRING,
          [](DialectRegistry *registry) { registry->insert<z::ZDialect>(); }};
}

extern "C" LLVM_ATTRIBUTE_WEAK PassPluginLibraryInfo mlirGetPassPluginInfo() {
  return {MLIR_PLUGIN_API_VERSION, "z", LLVM_VERSION_STRING,
          z::registerAnalysis};
}
