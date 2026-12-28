//===- basis.cpp - Which assumptions a fact needs -------------------------===//

#include "basis.h"
#include "z.h"

using namespace mlir;
using namespace z;

/// Whether all numbers that one fact has are in another.
static bool isWithin(Attribute part, Attribute whole) {
  if (part == whole || isa<UnitAttr>(whole))
    return true;
  if (isa<UnitAttr>(part))
    return false;
  auto in = [&](int number) {
    if (auto numbers = dyn_cast<NumbersAttr>(whole))
      return llvm::binary_search(numbers.getNumbers(), number);
    auto range = cast<RangeAttr>(whole);
    return range.getLow() <= number && number <= range.getHigh() &&
           (number - range.getLow()) % range.getStride() == 0;
  };
  if (auto numbers = dyn_cast<NumbersAttr>(part))
    return llvm::all_of(numbers.getNumbers(), in);
  auto range = cast<RangeAttr>(part);
  if (isa<RangeAttr>(whole))
    return in(range.getLow()) && in(range.getHigh()) &&
           in(range.getLow() + range.getStride());
  for (int n = range.getLow(); n <= range.getHigh(); n += range.getStride())
    if (!in(n))
      return false;
  return true;
}

/// Go to the facts of an operation in order: the list that each is in, or
/// "z.never" or "targets", its place there, and the fact if it is in a list.
/// Returns whether the block has more.
static bool eachFact(Operation &op,
                     function_ref<void(StringRef, unsigned, Attribute)> act) {
  auto list = [&](StringRef name, unsigned count) {
    auto facts = op.getAttrOfType<ArrayAttr>(name);
    for (unsigned n = 0; n < count; ++n)
      act(name, n, facts ? facts[n] : UnitAttr::get(op.getContext()));
  };
  if (auto globals = op.getAttrOfType<ArrayAttr>("z.globals"))
    list("z.globals", globals.size());
  if (op.hasAttr("z.never")) {
    act("z.never", 0, nullptr);
    return false;
  }
  auto dispatch = dyn_cast<Dispatch>(op);
  if (op.hasAttr("z.in") || op.hasAttr("z.out") ||
      (dispatch && dispatch.getComplete())) {
    list("z.in", op.getNumOperands());
    list("z.out", op.getNumResults());
    if (dispatch)
      act("targets", 0, nullptr);
  }
  return true;
}

/// Go through all blocks as far as they have facts.
static void eachBlock(ModuleOp module, function_ref<bool(Operation &)> act) {
  for (auto function : module.getOps<func::FuncOp>())
    for (Block &block : function.getBody())
      (void)llvm::all_of(block, act);
}

bool Needs::look(Operation &op, const Facts &found) {
  auto holds = [&](StringRef name, unsigned n, Attribute whole) {
    if (name == "z.never")
      return false;
    if (name == "targets") {
      auto dispatch = cast<Dispatch>(op);
      return !dispatch.getComplete() ||
             (found.complete && llvm::all_of(found.targets, [&](Attribute one) {
                return llvm::is_contained(dispatch.getTargets(), one);
              }));
    }
    ArrayRef<Attribute> part = name == "z.in"    ? found.in
                               : name == "z.out" ? found.out
                                                 : ArrayRef(found.globals);
    return isa<UnitAttr>(whole) ||
           (n < part.size() && isWithin(part[n], whole));
  };
  return eachFact(op, [&](StringRef name, unsigned n, Attribute whole) {
    if (at == missing.size())
      missing.push_back(0);
    // No value is there where no run comes.
    if (found.live && !holds(name, n, whole))
      missing[at] |= bit;
    ++at;
  });
}

void Needs::lookAtNothing() {
  eachBlock(module, [&](Operation &op) { return look(op, {}); });
}

void Needs::write(bool found) {
  // What a fact can need that `FOUND` is enough for.
  int8_t least = found ? Found : 0;
  at = 0;
  eachBlock(module, [&](Operation &op) {
    SmallVector<int8_t> globals, all;
    bool more = eachFact(op, [&](StringRef name, unsigned, Attribute) {
      int8_t lacks = missing[at++];
      (name == "z.globals" ? globals : all)
          .push_back(lacks & Proven ? lacks ^ Proven
                                    : Proven | (lacks & least));
    });
    for (auto [name, needs] :
         {std::pair("z.needs_globals", &globals), {"z.needs", &all}})
      if (!needs->empty())
        op.setAttr(name, DenseI8ArrayAttr::get(op.getContext(), *needs));
    return more;
  });
}
