//===- facts.h - The file of facts ------------------------------*- C++ -*-===//
//
// The facts that the analysis has written to a module, as the JSON of
// docs/facts.md.
//
//===----------------------------------------------------------------------===//

#ifndef Z_FACTS_H
#define Z_FACTS_H

#include "mlir/IR/BuiltinOps.h"

namespace z {

struct Roles;

/// What the analysis was told.
struct Told {
  llvm::SmallVector<llvm::StringRef> assumed;
  llvm::SmallVector<unsigned> open;
  bool globals, basis;
  const Roles *roles = nullptr;
};

/// Write the facts of a module to a file.
mlir::LogicalResult writeFacts(mlir::ModuleOp module, llvm::StringRef path,
                               const Told &told);

} // namespace z

#endif
