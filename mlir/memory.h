//===- memory.h - Reaching definitions of Z-machine fields -----*- C++ -*-===//

#ifndef Z_MEMORY_H
#define Z_MEMORY_H

#include "mlir/IR/BuiltinOps.h"
#include "mlir/IR/Dominance.h"

namespace z {
class Equals;

/// Memory versions numbered in dominator order, with zero for routine entry.
struct MemoryVersion {
  mlir::Operation *write;
  mlir::Block *merge;
  unsigned before;
};

class MemoryFlow {
public:
  struct Sources {
    unsigned width;
    llvm::SmallVector<mlir::Value, 2> values;
    /// A pull can read the free count itself when the word index wraps.
    mlir::Value pullIndex = {};
  };

  struct Write {
    mlir::Operation *op;
    mlir::Value index;
    int offset, width;
  };
  /// Stores through the same pointer, at displacements relative to value.
  void writesThrough(mlir::Value value, const Equals &equals,
                     llvm::function_ref<void(Write)> visit) const;
  mlir::Value copyOf(mlir::Value value) const { return copies.lookup(value); }

  /// A pull indexed relative to the free count at routine entry.
  struct Pull {
    mlir::Operation *load;
    unsigned base, displacement;
  };
  llvm::ArrayRef<Pull> pulls(mlir::Operation *fn) const {
    auto it = inputs.find(fn);
    return it == inputs.end() ? llvm::ArrayRef<Pull>() : it->second;
  }
  std::pair<mlir::Value, mlir::Value> pushed(mlir::Operation *call,
                                             Pull pull) const;

  void summarize(mlir::ModuleOp module, mlir::DominanceInfo &dominance);
  void resolve(const Equals &equals, mlir::DominanceInfo &dominance,
               llvm::ArrayRef<MemoryVersion> versions,
               const llvm::DenseMap<mlir::Block *, unsigned> &exits,
               llvm::ArrayRef<std::pair<mlir::Operation *, unsigned>> reads);
  /// The most recent dominating write before any merge, for bases
  /// which can be proved equal only after solving.
  mlir::Operation *previous(mlir::Operation *op) const {
    return candidates.lookup(op);
  }
  const Sources *sources(mlir::Operation *op) const {
    auto it = definitions.find(op);
    return it == definitions.end() ? nullptr : &it->second;
  }

private:
  /// A missing summary is a clobber. A null store preserves memory.
  struct Summary {
    mlir::Operation *store;
    mlir::Value result;
  };
  llvm::DenseMap<mlir::StringAttr, Summary> summaries;
  llvm::DenseMap<mlir::StringAttr, llvm::SmallVector<mlir::Operation *, 1>>
      required;
  llvm::DenseMap<mlir::Value, llvm::SmallVector<Write, 1>> stores;
  llvm::DenseMap<mlir::Value, mlir::Value> copies;
  llvm::DenseMap<mlir::Operation *, Sources> definitions;
  llvm::DenseMap<mlir::Operation *, mlir::Operation *> candidates;
  struct Stack {
    unsigned base;
    mlir::Value free;
    llvm::DenseMap<unsigned, mlir::Value> slots;
  };
  llvm::DenseMap<mlir::Operation *, Stack> stacks;
  llvm::DenseMap<mlir::Operation *, llvm::SmallVector<Pull, 1>> inputs;
};
} // namespace z

#endif
