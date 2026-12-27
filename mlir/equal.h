//===- equal.h - Values that are always equal -------------------*- C++ -*-===//
//
// Two operations that only read, with the same operands and no write between
// them on any path, give the same (docs/pcode.md).
//
//===----------------------------------------------------------------------===//

#ifndef Z_EQUAL_H
#define Z_EQUAL_H

#include "mlir/IR/Dominance.h"

namespace z {

class Equals {
public:
  /// Find the equal values of a routine.
  void add(mlir::Region &body, mlir::DominanceInfo &dominance);

  /// The first of the values that are equal to this one. It dominates them.
  mlir::Value first(mlir::Value value) const {
    mlir::Value found = firsts.lookup(value);
    return found ? found : value;
  }

private:
  llvm::DenseMap<mlir::Value, mlir::Value> firsts;
};

} // namespace z

#endif
