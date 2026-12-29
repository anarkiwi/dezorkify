//===- any.h - What a value can be ------------------------------*- C++ -*-===//
//
// Sets of 16-bit numbers as docs/pcode.md describes them: a few numbers, a
// range with a stride, or many numbers from the file. Each set exists once, so
// that equal sets are the same pointer. The null pointer is the empty set.
//
//===----------------------------------------------------------------------===//

#ifndef Z_ANY_H
#define Z_ANY_H

#include "llvm/ADT/ArrayRef.h"
#include "llvm/ADT/DenseMap.h"
#include "llvm/ADT/DenseSet.h"
#include "llvm/ADT/FoldingSet.h"
#include "llvm/ADT/SmallVector.h"
#include "llvm/Support/Allocator.h"

namespace z {

struct Numbers : llvm::FoldingSetNode {
  /// The least and the greatest number, which all others are a multiple of the
  /// stride from. The stride of one number is 0.
  int low, high, stride;
  /// Congruence apart from the false and true sentinels.
  int payload = 0;
  bool one = false;
  /// All numbers in order if they are few.
  llvm::ArrayRef<int> few;
  /// All numbers in order if they are more, and known. Arithmetic takes the
  /// range.
  llvm::ArrayRef<int> many;
  /// The addresses that the numbers were computed from by adding to them, as a
  /// set of a few. One that is `DataOf` plus a number is any address of the
  /// data of the properties with that number. Null if there is none, as for a
  /// count, and `anywhere` if they are not known.
  const Numbers *from = nullptr;

  void Profile(llvm::FoldingSetNodeID &id) const { profile(id, *this); }
  static void profile(llvm::FoldingSetNodeID &id, const Numbers &n);
  bool contains(int number) const;
  /// All numbers, or none if only the range is known.
  llvm::ArrayRef<int> all() const { return few.empty() ? many : few; }
};
using Any = const Numbers *;

constexpr int Least = INT16_MIN, Most = INT16_MAX, DataOf = 1 << 16;

class Sets {
public:
  /// Arithmetic enumerates up to this many numbers per operand.
  static constexpr size_t Few = 16;

  Sets()
      : anywhere(range(Least, Most, 1)), all(range(Least, Most, 1, anywhere)),
        truth(of({0, 1})) {}
  /// The packed addresses of routines and the addresses of properties.
  void setAddresses(llvm::DenseSet<int> all) { addresses = std::move(all); }
  /// An address in memory that cannot change, which a loop was run to.
  void addAddress(int number) { addresses.insert(number); }
  /// Numbers that are addresses themselves, if they can be.
  Any of(llvm::ArrayRef<int> numbers);
  Any of(llvm::ArrayRef<int> numbers, Any from, bool exact = false);
  /// Preserve a finite list obtained from the story file.
  Any listed(llvm::ArrayRef<int> numbers);
  Any range(int low, int high, int stride, Any from = nullptr);
  /// The same numbers, computed from other addresses.
  Any with(Any a, Any from);
  /// The addresses of both.
  Any joinFrom(Any a, Any b);
  Any join(Any a, Any b) {
    if (a == b || !b)
      return a;
    return a ? combine(a, b) : b;
  }
  Any meet(Any a, Any b);
  /// The range from one bound to the other, with the numbers of `a` in it.
  Any clamp(Any a, int low, int high);
  Any addressesOnly(Any a);
  Any without(Any a, int number);
  /// What the low bytes of the numbers can be, one or both.
  Any low(Any a, int bytes);
  /// What the high bytes of the numbers can be.
  Any high(Any a);
  /// Both sets, with each of the two bounds that `after` moves at the next
  /// limit if it is one that widens. The limits are in order.
  Any widen(Any before, Any after, llvm::ArrayRef<int> limits, bool down,
            bool up);

private:
  Any ordered(llvm::ArrayRef<int> sorted, Any from, bool exact);
  Any combine(Any a, Any b);
  Any unique(Numbers numbers);
  Any origins(llvm::ArrayRef<int> numbers);

  llvm::DenseSet<int> addresses;
  llvm::BumpPtrAllocator memory;
  llvm::FoldingSet<Numbers> sets;
  llvm::DenseMap<std::pair<Any, Any>, Any> joins;
  llvm::DenseMap<std::pair<Any, int>, Any> exclusions;

public:
  const Any anywhere, all, truth;
};

} // namespace z

#endif
