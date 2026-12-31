//===- solution.h - Forward solver results ---------------------*- C++ -*-===//

#ifndef Z_SOLUTION_H
#define Z_SOLUTION_H

#include "access.h"
#include "mlir/IR/BuiltinOps.h"
#include "llvm/ADT/DenseMap.h"
#include "llvm/ADT/DenseSet.h"

namespace z {

/// Solver outputs are independent of semantic operation attributes. A pass
/// changing the program must invalidate the solution and its consumers.
struct Solution {
  explicit Solution(mlir::ModuleOp module)
      : empty(mlir::DictionaryAttr::get(module.getContext())) {}

  using Key =
      std::tuple<llvm::SmallVector<std::string>, llvm::SmallVector<unsigned>,
                 bool, bool, bool, bool, std::string>;
  Key key;
  llvm::DenseSet<unsigned> packedRoutines;
  Accesses memory;

  /// Only a complete dispatch has a targets list, possibly empty.
  template <class T = mlir::Attribute>
  T get(mlir::Operation *op, llvm::StringRef name) const {
    if constexpr (std::is_same_v<T, mlir::Attribute>)
      return lookup(op).get(name);
    else
      return lookup(op).getAs<T>(name);
  }

  mlir::DictionaryAttr lookup(mlir::Operation *op) const {
    auto found = results.find(op);
    return found == results.end() ? empty : found->second;
  }

  void put(mlir::Operation *op, const mlir::NamedAttrList &attrs) {
    if (!attrs.empty())
      results[op] = attrs.getDictionary(op->getContext());
  }

  static bool owns(llvm::StringRef name) {
    return llvm::is_contained({"z.start_address", "z.in", "z.out", "z.globals",
                               "z.never", "z.from", "z.apart", "z.ends",
                               "z.assumes", "z.needs", "z.needs_globals",
                               "z.without"},
                              name);
  }

  /// Exclude solver outputs when comparing instructions or replacing results.
  static mlir::DictionaryAttr inputs(mlir::DictionaryAttr attrs) {
    auto generated = [](mlir::NamedAttribute attr) {
      return owns(attr.getName());
    };
    if (llvm::none_of(attrs, generated))
      return attrs;
    mlir::SmallVector<mlir::NamedAttribute> kept;
    llvm::copy_if(attrs, std::back_inserter(kept),
                  [&](auto attr) { return !generated(attr); });
    return mlir::DictionaryAttr::get(attrs.getContext(), kept);
  }

  /// Replace generated annotations and keep all semantic attributes.
  unsigned annotate(mlir::ModuleOp module) const;

private:
  mlir::DictionaryAttr empty;
  llvm::DenseMap<mlir::Operation *, mlir::DictionaryAttr> results;
};

} // namespace z

#endif
