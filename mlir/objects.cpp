//===- objects.cpp - The object tables of a story file --------------------===//

#include "objects.h"
#include "llvm/ADT/STLExtras.h"

using namespace llvm;
using namespace z;

Objects::Objects(ArrayRef<char> bytes, int version)
    : bytes(bytes), shape(1 << 16), entry(1 << 16), names(1 << 16) {
  if (!read(bytes, version)) {
    cells.clear();
    return;
  }
  llvm::sort(cells, [](const Cell &a, const Cell &b) {
    return a.address < b.address;
  });
  // Objects can share a table, but no other two properties the same bytes.
  for (size_t n = 1; n < cells.size(); ++n) {
    const Cell &a = cells[n - 1], &b = cells[n];
    bool same = a.address == b.address && a.size == b.size &&
                a.number == b.number && a.object && b.object;
    if (!same && a.address + a.size > b.address) {
      cells.clear();
      return;
    }
  }
  for (std::vector<Data> &all : parts) {
    llvm::sort(all, [](const Data &a, const Data &b) {
      return a.address < b.address;
    });
    all.erase(
        llvm::unique(all, [](const Data &a,
                             const Data &b) { return a.address == b.address; }),
        all.end());
  }
  provided.resize(count + 1);
  for (const Cell &cell : cells) {
    places[{cell.object, cell.number}] = &cell;
    if (cell.object)
      provided[cell.object] |= uint64_t(1) << cell.number;
  }
}

bool Objects::read(ArrayRef<char> bytes, int version) {
  auto byteAt = [&](int at) { return int(uint8_t(bytes[at])); };
  auto wordAt = [&](int at) { return byteAt(at) << 8 | byteAt(at + 1); };
  constexpr int Header = 64;
  bool old = version == 3;
  int base = wordAt(0x0a), size = old ? 9 : 14, end = bytes.size();
  defaults = old ? 31 : 63;
  parts.resize(defaults + 1);
  int first = base + 2 * defaults;
  if (base < Header || first >= end)
    return false;
  for (int number = 1; number <= defaults; ++number)
    cells.push_back({base + 2 * (number - 1), 2, 0, number});
  // The entries end where the first table of properties starts.
  int least = end;
  for (int entry = first; entry + size <= least; entry += size) {
    int name = entry + size - 2, at = wordAt(name);
    if (at < first || at >= end)
      return false;
    least = std::min(least, at);
    this->entry.set(entry, name);
    shape.set(name, name + 2);
    shape.set(at);
    int properties = at + 1 + 2 * byteAt(at);
    if (properties >= end)
      return false;
    names.set(at + 1, properties);
    at = properties;
    ++count;
    // The search for a property goes to 0 or to the first number that is not
    // greater. So one that comes after a lesser number is never found.
    for (int before = defaults + 1;;) {
      if (at + 2 >= end)
        return false;
      int byte = byteAt(at), number = byte & defaults;
      shape.set(at++);
      if (old ? byte == 0 : number == 0)
        break;
      if (number == 0)
        return false;
      int length = old ? (byte >> 5) + 1 : (byte >> 6) + 1;
      if (!old && byte & 0x80) {
        length = byteAt(at) & 63;
        length = length ? length : 64;
        shape.set(at++);
      }
      if (at + length >= end)
        return false;
      if (number < before) {
        cells.push_back({at, std::min(length, 2), count, number});
        parts[number].push_back({at, length});
        before = number;
      }
      at += length;
    }
  }
  return count > 0 && first + count * size <= least;
}

void Objects::each(Any objects, int number, bool useDefault,
                   function_ref<void(const Cell &)> act) {
  auto visit = [&](int object) {
    auto *cell = places.lookup({object, number});
    if (!cell && useDefault)
      cell = places.lookup({0, number});
    if (cell)
      act(*cell);
  };
  if (!objects->all().empty()) {
    for (int object : objects->all())
      if (object > 0 && object <= count)
        visit(object);
  } else {
    for (int object = 1; object <= count; ++object)
      if (objects->contains(object))
        visit(object);
  }
}

Any Objects::value(Sets &sets, Any objects, int number) {
  Any &made = values[{objects, number}];
  if (made)
    return made;
  SmallVector<int> all;
  if (objects->contains(0))
    all.push_back(0);
  each(objects, number, true, [&](const Cell &cell) {
    int first = uint8_t(bytes[cell.address]);
    all.push_back(cell.size == 1
                      ? first
                      : int16_t(first << 8 | uint8_t(bytes[cell.address + 1])));
  });
  return made = sets.listed(all);
}

Any Objects::where(Sets &sets, Any objects, int number, Any written,
                   function_ref<bool(Any)> test) {
  SmallVector<int> all;
  for (int object = 0; object <= count; ++object)
    if (objects->contains(object) &&
        test(sets.join(value(sets, sets.of(object), number),
                       object ? written : nullptr)))
      all.push_back(object);
  return sets.meet(objects, sets.listed(all));
}

Any Objects::address(Sets &sets, Any objects, int number) {
  Any &made = addresses[{objects, number}];
  if (made)
    return made;
  SmallVector<int> all;
  if (objects->contains(0))
    all.push_back(0);
  for (int object = 1; object <= count; ++object)
    if (objects->contains(object)) {
      auto *cell = places.lookup({object, number});
      all.push_back(cell ? int16_t(cell->address) : 0);
    }
  // No object has a property with another number, so that 0 comes from no data.
  bool exists = number > 0 && number <= defaults;
  return made =
             sets.of(all, exists ? sets.of(DataOf + number, nullptr) : nullptr);
}

const Objects::Data *Objects::startingAt(int number, int address) const {
  auto *found = llvm::partition_point(
      data(number), [&](const Data &data) { return data.address < address; });
  return found != data(number).end() && found->address == address ? found
                                                                  : nullptr;
}

bool Objects::isIn(int number, int address) const {
  auto *after = llvm::partition_point(
      data(number), [&](const Data &data) { return data.address <= address; });
  return after != data(number).begin() &&
         address < std::prev(after)->address + std::prev(after)->size;
}

Objects::Present Objects::present(Sets &sets, Any objects, Any numbers) {
  auto [it, fresh] = presentPairs.try_emplace({objects, numbers});
  if (!fresh)
    return it->second;
  uint64_t requested = 0, matched = 0;
  for (int n = 1; n <= defaults; ++n)
    if (numbers->contains(n))
      requested |= uint64_t(1) << n;
  SmallVector<int> ids, properties;
  for (int id = 1; id <= count; ++id)
    if ((provided[id] & requested) && objects->contains(id)) {
      ids.push_back(id);
      matched |= provided[id] & requested;
    }
  for (int n = 1; n <= defaults; ++n)
    if (matched & (uint64_t(1) << n))
      properties.push_back(n);
  Any found = nullptr;
  if (numbers->few.empty()) {
    // Absent properties return zero. An open selector still chooses from
    // the physical data of the selected objects.
    SmallVector<int> locations{0}, origins;
    for (int n : properties)
      origins.push_back(DataOf + n);
    for (const Cell &cell : cells)
      if (cell.object && objects->contains(cell.object) &&
          numbers->contains(cell.number))
        locations.push_back(int16_t(cell.address));
    found = sets.of(locations,
                    origins.size() > Sets::Few ? sets.anywhere
                                               : sets.of(origins, nullptr),
                    true);
  }
  return it->second = {sets.listed(ids), sets.listed(properties), found};
}

void Objects::bounds(function_ref<void(int)> give) const {
  give(cells.front().address);
  for (const BitVector *bytes : {&entry, &shape})
    for (int at = bytes->find_first(); at >= 0;) {
      int end = bytes->find_next_unset(at);
      give(at), give(end);
      at = bytes->find_next(end);
    }
}

ArrayRef<Objects::Cell> Objects::within(int low, int high) const {
  auto *first = llvm::partition_point(ArrayRef(cells), [&](const Cell &cell) {
    return cell.address + cell.size <= low;
  });
  auto *last = llvm::partition_point(
      ArrayRef(cells), [&](const Cell &cell) { return cell.address <= high; });
  return ArrayRef<Cell>(first, std::max(first, last));
}
