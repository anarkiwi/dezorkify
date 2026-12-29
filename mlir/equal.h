//===- equal.h - Values that are always equal -------------------*- C++ -*-===//
//
// Two operations that only read, with the same operands and no write between
// them on any path, give the same (docs/pcode.md).
//
//===----------------------------------------------------------------------===//

#ifndef Z_EQUAL_H
#define Z_EQUAL_H

#include "memory.h"

namespace z {

/// A parameter that must be nonzero for a property update to change memory.
mlir::BlockArgument guardOf(mlir::Operation *op, llvm::ArrayRef<char> bytes);

bool writes(mlir::Operation &op);

/// Explicit frame reads and the definitions that reach them on every path.
llvm::SmallVector<std::pair<mlir::Value, mlir::Value>>
frameCopies(mlir::Region &body);

class Equals {
public:
  MemoryFlow memory;
  /// Find the equal values of a routine.
  void add(mlir::Region &body, mlir::DominanceInfo &dominance);

  /// The first of the values that are equal to this one. It dominates them.
  mlir::Value first(mlir::Value value) const {
    mlir::Value found = firsts.lookup(value);
    return found ? found : value;
  }

  /// Bit i admits operand i as an equivalent expression for the result.
  unsigned alternatives(mlir::Operation *op) const {
    return choices.lookup(op);
  }

private:
  llvm::DenseMap<mlir::Operation *, unsigned> choices;
  llvm::DenseMap<mlir::Value, mlir::Value> firsts;
};

} // namespace z

#endif
