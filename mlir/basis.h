//===- basis.h - Which assumptions a fact needs -----------------*- C++ -*-===//
//
// The basis of docs/pcode.md. A fact needs an assumption if the analysis does
// not find it, or more, without that.
//
//===----------------------------------------------------------------------===//

#ifndef Z_BASIS_H
#define Z_BASIS_H

#include "mlir/IR/BuiltinOps.h"

namespace z {

/// The assumptions that the analysis can go without. Each has the bit of its
/// place here in `z.needs` and `z.needs_globals`.
constexpr llvm::StringLiteral Assumptions[] = {
    "TABLES", "BOUNDS", "NAMED", "INTERRUPT", "REFERRED", "FOUND"};
constexpr int8_t Found = 1 << (std::size(Assumptions) - 1);
/// The bit of what is found without any of them but `FOUND`.
constexpr int8_t Proven = Found << 1;

/// The same module with the facts that were found without some assumptions.
struct Without {
  /// The bit of the one that was left out, or `Proven` if all but `FOUND` were.
  int8_t bit;
  mlir::ModuleOp module;
};

/// Write to the facts of a module which of the runs do not find them.
/// `found` says whether the one with only `FOUND` used it.
void writeNeeds(mlir::ModuleOp module, llvm::ArrayRef<Without> runs,
                bool found);

} // namespace z

#endif
