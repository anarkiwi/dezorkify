//===- any.cpp - What a value can be --------------------------------------===//

#include "any.h"
#include <numeric>

using namespace llvm;
using namespace z;

void Numbers::profile(FoldingSetNodeID &id, const Numbers &n) {
  id.AddInteger(n.low);
  id.AddInteger(n.high);
  id.AddInteger(n.stride);
  id.AddPointer(n.from);
  id.AddInteger(n.payload);
  id.AddBoolean(n.one);
  for (int number : n.all())
    id.AddInteger(number);
}

bool Numbers::contains(int number) const {
  if (!all().empty())
    return llvm::binary_search(all(), number);
  return low <= number && number <= high && (number - low) % stride == 0;
}

Any Sets::unique(Numbers numbers) {
  FoldingSetNodeID id;
  Numbers::profile(id, numbers);
  void *place;
  if (Any found = sets.FindNodeOrInsertPos(id, place))
    return found;
  numbers.few = numbers.few.copy(memory);
  numbers.many = numbers.many.copy(memory);
  auto *made = new (memory) Numbers(numbers);
  sets.InsertNode(made, place);
  return made;
}

Any Sets::origins(ArrayRef<int> numbers) {
  // The header is no table (S 11).
  SmallVector<int> tables(make_filter_range(
      numbers, [](int number) { return number < 0 || number >= 64; }));
  llvm::sort(tables);
  tables.erase(llvm::unique(tables), tables.end());
  return tables.size() > Few ? anywhere : ordered(tables, nullptr, true);
}

Any Sets::of(ArrayRef<int> numbers) { return of(numbers, origins(numbers)); }

Any Sets::with(Any a, Any from) {
  if (!a || a->from == from)
    return a;
  Numbers made = *a;
  made.from = from;
  return unique(made);
}

Any Sets::joinFrom(Any a, Any b) {
  if (a == b || !b)
    return a;
  if (!a)
    return b;
  if (a == anywhere || b == anywhere)
    return anywhere;
  SmallVector<int> both(a->few);
  both.append(b->few.begin(), b->few.end());
  Any made = of(both, nullptr);
  return made->few.empty() ? anywhere : made;
}

Any Sets::listed(ArrayRef<int> numbers) {
  return of(numbers, origins(numbers), true);
}

Any Sets::of(ArrayRef<int> numbers, Any from, bool exact) {
  if (numbers.empty())
    return nullptr;
  SmallVector<int> sorted(numbers);
  llvm::sort(sorted);
  sorted.erase(llvm::unique(sorted), sorted.end());
  return ordered(sorted, from, exact);
}

/// Intern a sorted set without sorting its elements again.
Any Sets::ordered(ArrayRef<int> sorted, Any from, bool exact) {
  if (sorted.empty())
    return nullptr;
  Numbers made;
  made.low = sorted.front();
  made.high = sorted.back();
  made.stride = 0;
  for (int number : sorted) {
    made.stride = std::gcd(made.stride, number - made.low);
    if (made.stride == 1)
      break;
  }
  if (sorted.size() <= Few)
    made.few = sorted;
  else if (exact || llvm::count_if(sorted, [&](int number) {
                      return !addresses.contains(number);
                    }) <= int(Few))
    made.many = sorted;
  made.from = from;
  return unique(made);
}

Any Sets::range(int low, int high, int stride, Any from) {
  if (low > high)
    return nullptr;
  stride = std::max(stride, 1);
  if ((high - low) / stride < int(Few)) {
    SmallVector<int> numbers;
    for (int number = low; number <= high; number += stride)
      numbers.push_back(number);
    return ordered(numbers, from, true);
  }
  Numbers made;
  made.low = low;
  made.high = high - (high - low) % stride;
  made.stride = stride;
  made.from = from;
  return unique(made);
}

Any Sets::combine(Any a, Any b) {
  if (b < a)
    std::swap(a, b);
  if (Any made = joins.lookup({a, b}))
    return made;
  Any from = joinFrom(a->from, b->from);
  if (!a->all().empty() && !b->all().empty()) {
    ArrayRef<int> x = a->all(), y = b->all();
    SmallVector<int> both;
    both.reserve(x.size() + y.size());
    std::set_union(x.begin(), x.end(), y.begin(), y.end(),
                   std::back_inserter(both));
    Any result = both.size() == x.size()   ? with(a, from)
                 : both.size() == y.size() ? with(b, from)
                                           : ordered(both, from, true);
    return joins[{a, b}] = result;
  }
  int stride = std::gcd(std::gcd(a->stride, b->stride), a->low - b->low);
  Any result =
      range(std::min(a->low, b->low), std::max(a->high, b->high), stride, from);
  if (result->all().empty() && (result->contains(0) || result->contains(1))) {
    int residue =
        result->low <= 1 && result->low >= 0 ? result->high : result->low;
    int step = 0;
    bool one = false;
    for (Any part : {a, b}) {
      one |= part->payload ? part->one : part->contains(1);
      if (!part->all().empty()) {
        for (int n : part->all())
          if (n != 0 && n != 1)
            step = std::gcd(step, n - residue);
      } else {
        int n = part->low >= 0 && part->low <= 1 ? part->high : part->low;
        step = std::gcd(step, n - residue);
        step = std::gcd(step, part->payload ? part->payload : part->stride);
      }
    }
    if (step > stride) {
      Numbers made = *result;
      made.payload = step;
      made.one = one;
      result = unique(made);
    }
  }
  return joins[{a, b}] = result;
}

Any Sets::clamp(Any a, int low, int high) {
  if (!a || (low <= a->low && a->high <= high))
    return a;
  if (low > high || low > a->high || high < a->low)
    return nullptr;
  if (auto list = a->all(); !list.empty()) {
    auto begin = llvm::lower_bound(list, low),
         end = llvm::upper_bound(list, high);
    return ordered(ArrayRef<int>(begin, end), a->from, true);
  }
  if (low > a->low)
    low += (a->stride - (low - a->low) % a->stride) % a->stride;
  else
    low = a->low;
  return range(low, std::min(high, a->high), a->stride, a->from);
}

Any Sets::meet(Any a, Any b) {
  if (a == b || !a || !b)
    return a == b ? a : nullptr;
  Any from = a->from == anywhere ? b->from : a->from;
  if (a->all().empty() && !b->all().empty())
    std::swap(a, b);
  if (!a->all().empty())
    return ordered(to_vector(llvm::make_filter_range(
                       a->all(), [&](int n) { return b->contains(n); })),
                   from, true);
  if (a->stride < b->stride)
    std::swap(a, b);
  return with(clamp(a, b->low, b->high), from);
}

Any Sets::addressesOnly(Any a) {
  if (!a->payload)
    return a;
  int start = a->low;
  if (start == 0 || start == 1)
    start += (a->high - start) % a->payload;
  return range(start, a->high, a->payload, a->from);
}

Any Sets::without(Any a, int number) {
  if (!a || !a->contains(number))
    return a;
  if (!a->all().empty()) {
    auto [item, inserted] = exclusions.try_emplace({a, number});
    if (inserted)
      item->second = ordered(to_vector(llvm::make_filter_range(
                                 a->all(), [&](int n) { return n != number; })),
                             a->from, true);
    return item->second;
  }
  if (!number && a->payload) {
    Any rest = addressesOnly(a);
    return a->one ? join(rest, of(1, a->from)) : rest;
  }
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

Any Sets::high(Any a) {
  auto byte = [](int n) { return n >> 8 & UINT8_MAX; };
  if (a && !a->few.empty())
    return of(to_vector(map_range(a->few, byte)));
  if (!a || (a->low < 0 && a->high >= 0))
    return a ? range(0, UINT8_MAX, 1) : a;
  return range(byte(a->low), byte(a->high), 1);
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
  if (both->payload) {
    int step = both->payload;
    int residue = addressesOnly(both)->low;
    int start = low + ((residue - low) % step + step) % step;
    Any result = range(start, high, step, both->from);
    if (both->contains(0))
      result = join(result, of(0, nullptr));
    if (both->one)
      result = join(result, of(1, nullptr));
    return result;
  }
  low += (both->low - low) % both->stride;
  return range(low, high, both->stride, both->from);
}
