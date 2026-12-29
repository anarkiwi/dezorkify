//===- loops.h - Loops whose turns can all be run ---------------*- C++ -*-===//
//
// The values at the header of a loop as a finite set of tuples, which keeps a
// pointer together with the count that belongs to it. Each run starts from one
// number of a value that the first tuple is computed from (docs/pcode.md).
//
//===----------------------------------------------------------------------===//

#ifndef Z_LOOPS_H
#define Z_LOOPS_H

#include "any.h"
#include "mlir/IR/Dominance.h"
#include "llvm/ADT/BitVector.h"

namespace z {

class Loop {
public:
  /// What the analysis says while it runs.
  struct Facts {
    /// What a value can be in any run. Null if no run came to it so far.
    llvm::function_ref<Any(mlir::Value)> known;
    /// What an operation gives for these operands. Null if only `known` tells.
    llvm::function_ref<Any(mlir::Operation *, llvm::ArrayRef<Any>)> compute;
  };
  /// A way from the end of a block to one that it goes to, by its number.
  using Edge = std::pair<mlir::Block *, unsigned>;

  Loop(mlir::Block *header, mlir::DominanceInfo &dominance);

  /// Whether the block is the header of a loop.
  explicit operator bool() const { return !back.empty(); }

  /// The values that the first tuples are computed from, or a null value if
  /// that is constants alone.
  llvm::ArrayRef<mlir::Value> roots() const { return starts; }

  struct Layout {
    mlir::Operation *count;
    unsigned argument;
    int first, stride;
  };
  std::optional<Layout> layout() const;

  /// Congruence of a cursor whose first advance requires a valid address.
  void cursors(Sets &sets, const Facts &facts,
               llvm::function_ref<bool(mlir::Operation *, Any)> excludesFlags,
               llvm::MutableArrayRef<std::optional<Any>> values) const;

  /// Linear induction variables advanced while a separate count is positive.
  void countdown(Sets &sets, const Facts &facts,
                 llvm::MutableArrayRef<std::optional<Any>> values) const;

  /// Addresses of records in a loop bounded by a count in fixed memory.
  std::optional<std::pair<unsigned, Any>> records(Sets &sets,
                                                  const Facts &facts) const;

  using Tuple = llvm::SmallVector<Any>;
  /// What the arguments of the header can be together if the loop is run from
  /// each number of a root. An argument that is not one number in each tuple
  /// becomes `open`, for good, and is null there.
  llvm::SmallVector<Tuple> run(mlir::Value root, Sets &sets, const Facts &facts,
                               llvm::BitVector &open) const;

private:
  mlir::Block *header;
  mlir::DominanceInfo &dominance;
  llvm::SmallVector<Edge, 2> in, back;
  llvm::SmallVector<mlir::Value, 1> starts;
};

} // namespace z

#endif
