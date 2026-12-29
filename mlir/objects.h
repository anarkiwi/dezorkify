//===- objects.h - The object tables of a story file ------------*- C++ -*-===//
//
// Where the properties of all objects are and what they have in the file
// (S 12). This holds for a run as long as nothing writes to the bytes that say
// how the tables are laid out.
//
//===----------------------------------------------------------------------===//

#ifndef Z_OBJECTS_H
#define Z_OBJECTS_H

#include "any.h"
#include "llvm/ADT/BitVector.h"

namespace z {

class Objects {
public:
  /// The first word of the data of a property, or its byte if it has only one.
  /// This is all that `z.prop` and `z.setprop` go to. The object of a default
  /// is 0.
  struct Cell {
    int address, size, object, number;
  };
  /// The data of a property.
  struct Data {
    int address, size;
  };

  Objects(llvm::ArrayRef<char> bytes, int version);

  /// Whether the file has tables that are well formed.
  explicit operator bool() const { return !cells.empty(); }
  /// The greatest number of a property.
  int numbers() const { return defaults; }

  /// What the file gives for a property of these objects.
  Any value(Sets &sets, Any objects, int number);
  /// The objects whose property can pass a test, if these numbers are written
  /// to it. That of 0 is always 0.
  Any where(Sets &sets, Any objects, int number, Any written,
            llvm::function_ref<bool(Any)> test);
  /// The address of its data, or 0 for an object that has none. It comes from
  /// the data of the property.
  Any address(Sets &sets, Any objects, int number);
  /// Project the nonzero property-address relation onto both operands.
  struct Present {
    Any objects, numbers, addresses;
  };
  Present present(Sets &sets, Any objects, Any numbers);
  /// The physical first cell of each selected object, using the default
  /// only for reads of absent properties.
  void each(Any objects, int number, bool useDefault,
            llvm::function_ref<void(const Cell &)> act);

  /// The data of all properties with a number, by address.
  llvm::ArrayRef<Data> data(int number) const { return parts[number]; }
  /// The data that starts at an address, or null.
  const Data *startingAt(int number, int address) const;
  /// Whether an address is in the data of a property with the number.
  bool isIn(int number, int address) const;

  /// Give where the tables, and in them the data of each property, start and
  /// end.
  void bounds(llvm::function_ref<void(int)> give) const;

  /// The cells that have a byte from one address to another.
  llvm::ArrayRef<Cell> within(int low, int high) const;
  /// Whether any of these bytes is one of the attributes or relatives of an
  /// object.
  bool isEntry(int low, int high) const {
    return entry.find_first_in(low, high + 1) >= 0;
  }
  /// Whether any of these bytes is of an object but not of the data of its
  /// properties: its entry, its name, or the layout.
  bool isOther(int low, int high) const {
    return isEntry(low, high) || isShape(low, high) ||
           names.find_first_in(low, high + 1) >= 0;
  }
  /// Whether any of these bytes says how the tables are laid out.
  bool isShape(int low, int high) const {
    return shape.find_first_in(low, high + 1) >= 0;
  }

private:
  bool read(llvm::ArrayRef<char> bytes, int version);

  int defaults = 0, count = 0;
  llvm::ArrayRef<char> bytes;
  /// By address.
  std::vector<Cell> cells;
  /// By number.
  std::vector<std::vector<Data>> parts;
  llvm::DenseMap<std::pair<int, int>, const Cell *> places;
  /// The property IDs searchable on each object, without defaults.
  std::vector<uint64_t> provided;
  llvm::BitVector shape, entry, names;
  llvm::DenseMap<std::pair<Any, int>, Any> values, addresses;
  llvm::DenseMap<std::pair<Any, Any>, Present> presentPairs;
};

} // namespace z

#endif
