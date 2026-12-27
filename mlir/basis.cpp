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

/// Whether a dispatch goes to no other routines than it does in another run.
static bool isWithin(Dispatch part, Dispatch whole) {
  ArrayRef<Attribute> all = whole.getTargets().getValue();
  return part.getComplete() &&
         llvm::all_of(part.getTargets(), [&](Attribute target) {
           return llvm::is_contained(all, target);
         });
}

namespace {

/// The facts of a block in one run.
struct Place {
  Block::iterator op;
  int8_t bit;
  /// Whether a run of the story comes here.
  bool live = true;
};

/// The needs of the facts of one operation, whose places are in all runs.
struct Needs {
  MutableArrayRef<Place> places;
  /// What a fact can need that `FOUND` is enough for.
  int8_t least;
  SmallVector<int8_t> all;

  void add(function_ref<bool(Place &)> holds) {
    int8_t missing = 0;
    for (Place &place : places)
      // No value is there where no run comes.
      if (place.live && !holds(place))
        missing |= place.bit;
    all.push_back(missing & Proven ? missing ^ Proven
                                   : Proven | (missing & least));
  }

  /// Facts in a list, which is absent if all are anything.
  void addList(Operation &op, StringRef name, size_t count) {
    auto facts = op.getAttrOfType<ArrayAttr>(name);
    for (size_t n = 0; n < count; ++n)
      add([&](Place &place) {
        auto other = place.op->getAttrOfType<ArrayAttr>(name);
        return !facts || isa<UnitAttr>(facts[n]) ||
               (other && isWithin(other[n], facts[n]));
      });
  }

  void write(Operation &op, StringRef name) {
    op.setAttr(name, DenseI8ArrayAttr::get(op.getContext(), all));
    all.clear();
  }
};

} // namespace

static void compare(Block &block, MutableArrayRef<Place> places, int8_t least) {
  Needs needs{places, least, {}};
  for (Operation &op : block) {
    for (Place &place : places)
      place.live &= !place.op->hasAttr("z.never");
    if (auto facts = op.getAttrOfType<ArrayAttr>("z.globals")) {
      needs.addList(op, "z.globals", facts.size());
      needs.write(op, "z.needs_globals");
    }
    if (op.hasAttr("z.never")) {
      needs.add([](Place &) { return false; });
      needs.write(op, "z.needs");
      return;
    }
    auto dispatch = dyn_cast<Dispatch>(op);
    if (op.hasAttr("z.in") || op.hasAttr("z.out") ||
        (dispatch && dispatch.getComplete())) {
      needs.addList(op, "z.in", op.getNumOperands());
      needs.addList(op, "z.out", op.getNumResults());
      if (dispatch)
        needs.add([&](Place &place) {
          return !dispatch.getComplete() ||
                 isWithin(cast<Dispatch>(*place.op), dispatch);
        });
      needs.write(op, "z.needs");
    }
    for (Place &place : places)
      ++place.op;
  }
}

void z::writeNeeds(ModuleOp module, ArrayRef<Without> runs, bool found) {
  SmallVector<Block *> blocks;
  module.walk<WalkOrder::PreOrder>([&](func::FuncOp function) {
    for (Block &block : function.getBody())
      blocks.push_back(&block);
  });
  std::vector<SmallVector<Place>> places(blocks.size());
  for (Without run : runs) {
    size_t number = 0;
    run.module.walk<WalkOrder::PreOrder>([&](func::FuncOp function) {
      for (Block &block : function.getBody())
        places[number++].push_back({block.begin(), run.bit});
    });
  }
  for (auto [block, all] : llvm::zip_equal(blocks, places))
    compare(*block, all, found ? Found : 0);
}
