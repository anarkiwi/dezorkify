//===- access.h - Memory effects of a solved module -------------*- C++ -*-===//

#ifndef Z_ACCESS_H
#define Z_ACCESS_H

#include "llvm/ADT/BitVector.h"
#include "llvm/ADT/SmallVector.h"
#include <tuple>

namespace mlir {
class Operation;
}

namespace z {

/// Cell starts run from low through high in steps of step, zero for a
/// singleton.
struct Span {
  int low, high, step, width;
  int last() const { return high + width - 1; }
  using Key = std::tuple<int, int, int, int>;
  Key key() const { return {low, high, step, width}; }
  void mark(llvm::BitVector &bytes) const {
    if (step <= width)
      bytes.set(low, last() + 1);
    else
      for (int at = low; at <= high; at += step)
        bytes.set(at, at + width);
  }
};

/// Word reads retain their SSA consumer. Writes and other reads make the
/// underlying bytes observable independently of that consumer.
struct Accesses {
  llvm::SmallVector<std::pair<mlir::Operation *, Span>> words;
  llvm::BitVector blocked{1 << 16};
};

} // namespace z
#endif
