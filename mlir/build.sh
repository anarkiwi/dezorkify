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
jobs=
for part in any objects basis ends equal memory roles facts loops analyze z; do
    "${CXX:-g++}" -std=c++17 -O3 -DNDEBUG -Wall -Wextra -Wno-unused-parameter -fno-rtti -fno-exceptions -fPIC \
        -isystem "$llvm/include" -I "$out" -c "$here/$part.cpp" -o "$out/$part.o" &
    jobs="$jobs $!"
done
for job in $jobs; do
    wait "$job"
done
"${CXX:-g++}" -shared "$out/any.o" "$out/objects.o" "$out/basis.o" "$out/ends.o" "$out/equal.o" "$out/memory.o" "$out/roles.o" "$out/facts.o" "$out/loops.o" "$out/analyze.o" "$out/z.o" -o "$out/z.so" \
    -L"$llvm/lib" -lMLIR -lLLVM -Wl,--no-undefined
irbridge resolve --major 22 --directory "$llvm/bin" --tool mlir-opt --plugin "$out/z.so" > "$out/z.json"
