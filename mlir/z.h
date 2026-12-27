//===- z.h - The dialect of the Z-machine -----------------------*- C++ -*-===//

#ifndef Z_H
#define Z_H

#include "mlir/Dialect/Arith/IR/Arith.h"
#include "mlir/Dialect/Func/IR/FuncOps.h"
#include "mlir/IR/BuiltinOps.h"
#include "mlir/IR/DialectImplementation.h"
#include "mlir/IR/SymbolTable.h"
#include "mlir/Interfaces/InferIntRangeInterface.h"
#include "mlir/Interfaces/SideEffectInterfaces.h"

namespace z {
template <typename Derived>
using Resource = mlir::SideEffects::Resource::Base<Derived>;
#define RESOURCE(NAME)                                                         \
  struct NAME : Resource<NAME> {                                               \
    mlir::StringRef getName() final { return #NAME; }                          \
  };
RESOURCE(Memory)
RESOURCE(Globals)
RESOURCE(Attributes)
RESOURCE(Links)
RESOURCE(Properties)
RESOURCE(Frame)
RESOURCE(Random)
RESOURCE(Input)
RESOURCE(Output)
#undef RESOURCE

/// Make the analysis known to the driver (docs/pcode.md).
void registerAnalysis();
} // namespace z

#include "ZDialect.h.inc"
#include "ZEnums.h.inc"

#define GET_ATTRDEF_CLASSES
#include "ZAttrs.h.inc"

#define GET_OP_CLASSES
#include "Z.h.inc"

#endif
