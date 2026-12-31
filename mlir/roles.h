//===- roles.h - Roles of words read from the story -------------*- C++ -*-===//

#ifndef Z_ROLES_H
#define Z_ROLES_H

#include "access.h"
#include "mlir/IR/BuiltinOps.h"
#include <map>

namespace mlir {
class AnalysisManager;
}
namespace z {
class Equals;

/// A module analysis of the solved SSA program. A role describes an
/// initializer at one byte address, not all occurrences of its value.
struct Roles {
  struct Read {
    mlir::Operation *op;
    Span span;
    unsigned demand;
  };
  struct Word {
    unsigned value;
    llvm::StringRef role;
    llvm::SmallVector<Read, 1> sources;
    llvm::SmallVector<llvm::StringRef, 2> reasons;
  };

  /// Literal sites sharing a formal, with admissible packed values from
  /// that formal and any formals to which it is forwarded unmodified.
  struct Callback {
    llvm::SmallVector<std::tuple<unsigned, unsigned, uint16_t>> sites;
    llvm::SmallVector<uint16_t> witnesses;
  };
  llvm::SmallVector<Callback, 0> callbacks;

  static const Equals &equalValues(mlir::AnalysisManager &manager);
  Roles(mlir::ModuleOp module, mlir::AnalysisManager &manager);
  std::map<unsigned, Word> words;
  /// Source roles indexed by location, storage and field. A missing index
  /// on a word table denotes an access with a variable subscript.
  std::map<std::tuple<llvm::StringRef, unsigned, int>, unsigned> types;
  unsigned needs = 0, conflicts = 0, visits = 0;
};

} // namespace z

#endif
