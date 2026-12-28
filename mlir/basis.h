//===- basis.h - Which assumptions a fact needs -----------------*- C++ -*-===//
//
// The basis of docs/pcode.md. A fact needs an assumption if the analysis does
// not find it, or more, without that.
//
//===----------------------------------------------------------------------===//

#ifndef Z_BASIS_H
#define Z_BASIS_H

#include "mlir/IR/BuiltinOps.h"
#include <vector>

namespace z {

struct Solution;

/// Membership in a known set or strided range.
bool contains(mlir::Attribute whole, int number);

/// The assumptions that the analysis can go without. Each has the bit of its
/// place here in `z.needs` and `z.needs_globals`.
constexpr llvm::StringLiteral Assumptions[] = {
    "TABLES", "BOUNDS", "NAMED", "INTERRUPT", "REFERRED", "FOUND", "NEXT"};
constexpr int8_t Found = 1 << 5;
/// The bit of what is found without any of them but `FOUND`. As a signed byte
/// it is negative.
constexpr int8_t Proven = int8_t(1 << std::size(Assumptions));

/// What a run finds of an operation. A list is empty if all of it can be
/// anything.
struct Facts {
  /// Whether a run of the story comes here.
  bool live = true;
  llvm::SmallVector<mlir::Attribute, 0> globals;
  llvm::SmallVector<mlir::Attribute> in, out;
  /// The routines that a dispatch goes to, and whether these are all.
  llvm::SmallVector<mlir::Attribute, 0> targets;
  bool complete = false;
};

/// Which facts of a module do not hold in runs without some assumptions.
class Needs {
public:
  Needs(mlir::ModuleOp module, Solution &solution)
      : module(module), solution(solution) {}

  /// Begin with another run. `bit` is that of the assumption that it is
  /// without, or `Proven` if that is all but `FOUND`.
  void start(int8_t bit) {
    this->bit = bit;
    at = 0;
  }
  /// Look at what the run finds of the next operation. Returns whether its
  /// block has more facts.
  bool look(mlir::Operation &op, const Facts &found);
  /// The run finds nothing.
  void lookAtNothing();
  /// Record the basis of each fact. `found` says whether the run with only
  /// `FOUND` used it.
  void write(bool found);

private:
  mlir::ModuleOp module;
  Solution &solution;
  int8_t bit = 0;
  size_t at = 0;
  /// For each fact in order the bits of the runs that lack it.
  std::vector<int8_t> missing;
};

} // namespace z

#endif
