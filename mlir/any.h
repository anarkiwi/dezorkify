//===- any.h - What a value can be ------------------------------*- C++ -*-===//
//
// Sets of 16-bit numbers as docs/pcode.md describes them: a few numbers, or a
// range with a stride. Each set exists once, so that equal sets are the same
// pointer. The null pointer is the empty set.
//
//===----------------------------------------------------------------------===//

#ifndef Z_ANY_H
#define Z_ANY_H

#include "llvm/ADT/ArrayRef.h"
#include "llvm/ADT/DenseMap.h"
#include "llvm/ADT/FoldingSet.h"
#include "llvm/ADT/SmallVector.h"
#include "llvm/Support/Allocator.h"

namespace z {

struct Numbers : llvm::FoldingSetNode {
  /// The least and the greatest number, which all others are a multiple of the
  /// stride from. The stride of one number is 0.
  int low, high, stride;
  /// All numbers in order if they are few.
  llvm::ArrayRef<int> few;

  void Profile(llvm::FoldingSetNodeID &id) const { profile(id, *this); }
  static void profile(llvm::FoldingSetNodeID &id, const Numbers &n);
  bool contains(int number) const;
};
using Any = const Numbers *;

constexpr int Least = INT16_MIN, Most = INT16_MAX;

class Sets {
public:
  /// A set with more numbers than this is a range.
  static constexpr size_t Few = 16;

  Sets() : all(range(Least, Most, 1)), truth(of({0, 1})) {}
  Any of(llvm::ArrayRef<int> numbers);
  Any range(int low, int high, int stride);
  Any join(Any a, Any b);
  Any meet(Any a, Any b);
  /// The range from one bound to the other, with the numbers of `a` in it.
  Any clamp(Any a, int low, int high);
  Any without(Any a, int number);
  /// What the low bytes of the numbers can be, one or both.
  Any low(Any a, int bytes);
  /// Both sets, with each of the two bounds that `after` moves at the next
  /// limit if it is one that widens. The limits are in order.
  Any widen(Any before, Any after, llvm::ArrayRef<int> limits, bool down,
            bool up);

private:
  Any unique(Numbers numbers);

  llvm::BumpPtrAllocator memory;
  llvm::FoldingSet<Numbers> sets;
  llvm::DenseMap<std::pair<Any, Any>, Any> joins;

public:
  const Any all, truth;
};

} // namespace z

#endif
