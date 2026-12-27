//===- any.cpp - What a value can be --------------------------------------===//

#include "any.h"
#include <numeric>

using namespace llvm;
using namespace z;

void Numbers::profile(FoldingSetNodeID &id, const Numbers &n) {
  id.AddInteger(n.low);
  id.AddInteger(n.high);
  id.AddInteger(n.stride);
  for (int number : n.few)
    id.AddInteger(number);
}

bool Numbers::contains(int number) const {
  if (!few.empty())
    return llvm::binary_search(few, number);
  return low <= number && number <= high && (number - low) % stride == 0;
}

Any Sets::unique(Numbers numbers) {
  FoldingSetNodeID id;
  Numbers::profile(id, numbers);
  void *place;
  if (Any found = sets.FindNodeOrInsertPos(id, place))
    return found;
  numbers.few = numbers.few.copy(memory);
  auto *made = new (memory) Numbers(numbers);
  sets.InsertNode(made, place);
  return made;
}

Any Sets::of(ArrayRef<int> numbers) {
  if (numbers.empty())
    return nullptr;
  SmallVector<int> sorted(numbers);
  llvm::sort(sorted);
  sorted.erase(llvm::unique(sorted), sorted.end());
  Numbers made;
  made.low = sorted.front();
  made.high = sorted.back();
  made.stride = 0;
  for (int number : sorted)
    made.stride = std::gcd(made.stride, number - made.low);
  if (sorted.size() <= Few)
    made.few = sorted;
  return unique(made);
}

Any Sets::range(int low, int high, int stride) {
  if (low > high)
    return nullptr;
  stride = std::max(stride, 1);
  if ((high - low) / stride < int(Few)) {
    SmallVector<int> numbers;
    for (int number = low; number <= high; number += stride)
      numbers.push_back(number);
    return of(numbers);
  }
  Numbers made;
  made.low = low;
  made.high = high - (high - low) % stride;
  made.stride = stride;
  return unique(made);
}

Any Sets::join(Any a, Any b) {
  if (a == b || !b)
    return a;
  if (!a)
    return b;
  if (b < a)
    std::swap(a, b);
  Any &made = joins[{a, b}];
  if (made)
    return made;
  if (!a->few.empty() && !b->few.empty()) {
    SmallVector<int> both(a->few);
    both.append(b->few.begin(), b->few.end());
    return made = of(both);
  }
  int stride = std::gcd(std::gcd(a->stride, b->stride), a->low - b->low);
  return made = range(std::min(a->low, b->low), std::max(a->high, b->high),
                      stride);
}

Any Sets::clamp(Any a, int low, int high) {
  if (!a || (low <= a->low && a->high <= high))
    return a;
  if (!a->few.empty())
    return of(to_vector(llvm::make_filter_range(
        a->few, [&](int n) { return low <= n && n <= high; })));
  if (low > a->low)
    low += (a->stride - (low - a->low) % a->stride) % a->stride;
  else
    low = a->low;
  return range(low, std::min(high, a->high), a->stride);
}

Any Sets::meet(Any a, Any b) {
  if (a == b || !a || !b)
    return a == b ? a : nullptr;
  if (a->few.empty() && !b->few.empty())
    std::swap(a, b);
  if (!a->few.empty())
    return of(to_vector(llvm::make_filter_range(
        a->few, [&](int n) { return b->contains(n); })));
  if (a->stride < b->stride)
    std::swap(a, b);
  return clamp(a, b->low, b->high);
}

Any Sets::without(Any a, int number) {
  if (!a || !a->contains(number))
    return a;
  if (!a->few.empty())
    return of(to_vector(
        llvm::make_filter_range(a->few, [&](int n) { return n != number; })));
  if (number == a->low)
    return clamp(a, a->low + 1, a->high);
  return number == a->high ? clamp(a, a->low, a->high - 1) : a;
}

Any Sets::low(Any a, int bytes) {
  if (bytes == 2 || !a || (a->low >= 0 && a->high <= UINT8_MAX))
    return a;
  return a->few.empty() ? range(0, UINT8_MAX, 1)
                        : of(to_vector(map_range(
                              a->few, [](int n) { return n & UINT8_MAX; })));
}

Any Sets::widen(Any before, Any after, ArrayRef<int> limits, bool down,
                bool up) {
  Any both = join(before, after);
  if (!before || both == before || !both->few.empty())
    return both;
  int low = both->low, high = both->high;
  if (down && low < before->low) {
    auto next = llvm::upper_bound(limits, low);
    low = next == limits.begin() ? Least : *std::prev(next);
  }
  if (up && high > before->high) {
    auto next = llvm::lower_bound(limits, high);
    high = next == limits.end() ? Most : *next;
  }
  low += (both->low - low) % both->stride;
  return range(low, high, both->stride);
}
