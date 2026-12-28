//===- basis.cpp - Which assumptions a fact needs -------------------------===//

#include "basis.h"
#include "solution.h"
#include "z.h"

using namespace mlir;
using namespace z;

bool z::contains(Attribute whole, int number) {
  if (auto numbers = dyn_cast<NumbersAttr>(whole))
    return llvm::binary_search(numbers.getNumbers(), number);
  auto range = cast<RangeAttr>(whole);
  return range.getLow() <= number && number <= range.getHigh() &&
         (number - range.getLow()) % range.getStride() == 0;
}

/// Whether all numbers that one fact has are in another.
static bool isWithin(Attribute part, Attribute whole) {
  if (part == whole || isa<UnitAttr>(whole))
    return true;
  if (isa<UnitAttr>(part))
    return false;
  auto in = [&](int number) { return z::contains(whole, number); };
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
static bool eachFact(Operation &op, DictionaryAttr results,
                     function_ref<void(StringRef, unsigned, Attribute)> act) {
  auto list = [&](StringRef name, unsigned count) {
    auto facts = results.getAs<ArrayAttr>(name);
    for (unsigned n = 0; n < count; ++n)
      act(name, n, facts ? facts[n] : UnitAttr::get(op.getContext()));
  };
  if (auto globals = results.getAs<ArrayAttr>("z.globals"))
    list("z.globals", globals.size());
  if (results.contains("z.never")) {
    act("z.never", 0, nullptr);
    return false;
  }
  auto dispatch = dyn_cast<Dispatch>(op);
  if (results.contains("z.in") || results.contains("z.out") ||
      results.contains("targets")) {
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
  auto results = solution.lookup(&op);
  auto holds = [&](StringRef name, unsigned n, Attribute whole) {
    if (name == "z.never")
      return false;
    if (name == "targets") {
      auto targets = results.getAs<ArrayAttr>("targets");
      return !targets ||
             (found.complete && llvm::all_of(found.targets, [&](Attribute one) {
                return llvm::is_contained(targets, one);
              }));
    }
    ArrayRef<Attribute> part = name == "z.in"    ? found.in
                               : name == "z.out" ? found.out
                                                 : ArrayRef(found.globals);
    return isa<UnitAttr>(whole) ||
           (n < part.size() && isWithin(part[n], whole));
  };
  return eachFact(op, results,
                  [&](StringRef name, unsigned n, Attribute whole) {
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
    auto results = solution.lookup(&op);
    bool more = eachFact(op, results, [&](StringRef name, unsigned, Attribute) {
      int8_t lacks = missing[at++];
      (name == "z.globals" ? globals : all)
          .push_back(lacks & Proven ? lacks ^ Proven
                                    : Proven | (lacks & least));
    });
    NamedAttrList attrs(results);
    for (auto [name, needs] :
         {std::pair("z.needs_globals", &globals), {"z.needs", &all}})
      if (!needs->empty())
        attrs.append(name, DenseI8ArrayAttr::get(op.getContext(), *needs));
    solution.put(&op, attrs);
    return more;
  });
}
