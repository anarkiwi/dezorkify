#!/bin/sh
# Build the plugin z.so into a directory with the tools of LLVM 22.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
out=${1:?usage: build.sh DIRECTORY}
llvm=${LLVM:-/usr/lib/llvm-22}
mkdir -p "$out"
for kind in op-decls:Z.h op-defs:Z.cpp dialect-decls:ZDialect.h dialect-defs:ZDialect.cpp \
    enum-decls:ZEnums.h enum-defs:ZEnums.cpp attrdef-decls:ZAttrs.h attrdef-defs:ZAttrs.cpp; do
    "$llvm/bin/mlir-tblgen" -I "$llvm/include" "-gen-${kind%:*}" -dialect=z "$here/Z.td" -o "$out/${kind#*:}.inc"
done
"${CXX:-g++}" -std=c++17 -O2 -Wall -Wextra -Wno-unused-parameter -fno-rtti -fno-exceptions -fPIC -shared \
    -isystem "$llvm/include" -I "$out" "$here/any.cpp" "$here/analyze.cpp" "$here/z.cpp" -o "$out/z.so" \
    -L"$llvm/lib" -lMLIR -lLLVM -Wl,--no-undefined
