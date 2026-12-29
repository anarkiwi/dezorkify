//===- facts.h - The file of facts ------------------------------*- C++ -*-===//
//
// Export the solver results in the JSON format of docs/facts.md.
//
//===----------------------------------------------------------------------===//

#ifndef Z_FACTS_H
#define Z_FACTS_H

#include "mlir/IR/BuiltinOps.h"
#include "mlir/IR/Dominance.h"

namespace z {

class Equals;
struct Roles;
struct Solution;

/// What the analysis was told.
struct Told {
  llvm::SmallVector<llvm::StringRef> assumed;
  llvm::SmallVector<unsigned> open;
  bool globals, basis;
  const Roles *roles = nullptr;
  mlir::DominanceInfo *dominance = nullptr;
  const Equals *equals = nullptr;
};

/// Write the facts of a module to a file.
mlir::LogicalResult writeFacts(mlir::ModuleOp module, llvm::StringRef path,
                               const Told &told, const Solution &solution);

} // namespace z

#endif
