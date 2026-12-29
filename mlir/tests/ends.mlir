// RUN: mlir-opt --split-input-file --pass-pipeline='builtin.module(z-analyze)' | FileCheck
// RUN: mlir-opt --split-input-file --pass-pipeline='builtin.module(z-analyze{assume=TABLES,BOUNDS,NAMED,INTERRUPT,REFERRED,FOUND})' | FileCheck --check-prefix=WITHOUT

// Without `NEXT` no table has an end.
// WITHOUT-NOT: z.ends

// Each story has its globals at 256, and all bytes that are not here are 0. A
// word of the header can be anything.

// A table ends where the next one starts.
// CHECK: module attributes {z.assumes = ["LEGAL", "NEXT"],
module attributes {z.version = 3 : i32, z.entry = @start,
    z.bytes = dense<[3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0]> : tensor<14xi8>} {
func.func @start() -> i16 {
  %zero = arith.constant 0 : i16
  %two = arith.constant 2 : i16
  %a = arith.constant 1000 : i16
  %b = arith.constant 1010 : i16
  %c = arith.constant 1020 : i16
  %any0 = z.loadw %zero[%zero]
  // CHECK: z.loadw{{.*}}z.assumes = ["NEXT"], z.ends = [#z.end<next 1000 to 1010, 1004 to 65536>], {{.*}}<1000>, #z.numbers<-32768, -32767, -32766, -32765, -32764, 0, 1, 2, 3, 4>
  // WITHOUT: z.loadw{{.*}}z.in = [#z.numbers<1000>, unit]
  // WITHOUT-NOT: z.ends
  %0 = z.loadw %a[%any0]
  %any1 = z.loadw %zero[%zero]
  // CHECK: z.storeb{{.*}}z.assumes = ["NEXT"], z.ends = [#z.end<next 1010 to 1020, 1012 to 65536>], z.in = [#z.numbers<0>, #z.numbers<1010>, #z.numbers<0, 1, 2, 3, 4, 5, 6, 7, 8, 9>]}
  z.storeb %zero, %b[%any1]
  // An index with a bound stays in the table by itself.
  // CHECK: z.loadw{{.*}} {z.from = [#z.numbers<1020>, unit], z.in = [#z.numbers<1020>, #z.numbers<2>]
  %1 = z.loadw %c[%two]
  return %zero : i16
}
}

// -----

// A pointer that is stepped through a table starts no other, whether all of its
// numbers are known or not.
// CHECK: module attributes {z.assumes = ["LEGAL", "NEXT"],
module attributes {z.version = 3 : i32, z.entry = @start,
    z.bytes = dense<[3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0]> : tensor<14xi8>} {
func.func @start() -> i16 {
  %zero = arith.constant 0 : i16
  %two = arith.constant 2 : i16
  %a = arith.constant 1000 : i16
  %b = arith.constant 1100 : i16
  %c = arith.constant 1200 : i16
  %last = arith.constant 1004 : i16
  cf.br ^few(%a : i16)
^few(%p: i16):
  %any0 = z.loadw %zero[%zero]
  // CHECK: z.loadw{{.*}}z.ends = [#z.end<next 1000 to 1100, 1006 to 65536>], {{.*}}<1000, 1002, 1004>, #z.numbers<-32768, {{.*}}-2, -1, 0, 1, {{.*}}49, 32766, 32767>
  %0 = z.loadw %p[%any0]
  %1 = arith.addi %p, %two : i16
  %2 = arith.cmpi sle, %1, %last : i16
  cf.cond_br %2, ^few(%1 : i16), ^many(%b : i16)
^many(%q: i16):
  // CHECK: z.loadb{{.*}}z.ends = [#z.end<next 1100 to 1200, 1100 to 65536>], {{.*}}#z.range<1100 to 1198 by 2>, #z.numbers<0>
  %3 = z.loadb %q[%zero]
  %4 = arith.addi %q, %two : i16
  %5 = arith.cmpi eq, %3, %zero : i16
  cf.cond_br %5, ^many(%4 : i16), ^end
^end:
  %6 = z.loadb %c[%zero]
  return %zero : i16
}
}

// -----

// What lies in what is read through another base is a view of that table: the
// entries after a first word, and a field of a record.
// CHECK: module attributes {z.assumes = ["LEGAL", "NEXT"],
module attributes {z.version = 3 : i32, z.entry = @start,
    z.bytes = dense<[3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0]> : tensor<14xi8>} {
func.func @start() -> i16 {
  %zero = arith.constant 0 : i16
  %three = arith.constant 3 : i16
  %four = arith.constant 4 : i16
  %a = arith.constant 1000 : i16
  %rest = arith.constant 1002 : i16
  %b = arith.constant 1100 : i16
  %field = arith.constant 1106 : i16
  %c = arith.constant 1200 : i16
  %inside = arith.constant 1204 : i16
  %d = arith.constant 1300 : i16
  %any0 = z.loadw %zero[%zero]
  // CHECK: z.loadw{{.*}}z.ends = [#z.end<next 1000 to 1100, 1006 to 65536>], {{.*}}<1000>, unit
  %0 = z.loadw %a[%any0]
  %any1 = z.loadw %zero[%zero]
  // CHECK: z.loadw{{.*}}z.ends = [#z.end<next 1000 to 1100, 1006 to 65536>], {{.*}}<1002>, unit
  %1 = z.loadw %rest[%any1]
  %any2 = z.loadw %zero[%zero]
  %record = arith.muli %any2, %four : i16
  // CHECK: z.loadw{{.*}}z.ends = [#z.end<next 1100 to 1200, 1116 to 65536>], {{.*}}<1100>, unit
  %2 = z.loadw %b[%record]
  // CHECK: z.loadw{{.*}}z.ends = [#z.end<next 1100 to 1200, 1116 to 65536>], {{.*}}<1106>, unit
  %3 = z.loadw %field[%record]
  // CHECK: z.loadw{{.*}}z.in = [#z.numbers<1200>, #z.numbers<3>]
  %4 = z.loadw %c[%three]
  %any3 = z.loadw %zero[%zero]
  // CHECK: z.loadb{{.*}}z.ends = [#z.end<next 1200 to 1300, 1208 to 65536>], {{.*}}<1204>, unit
  %5 = z.loadb %inside[%any3]
  %6 = z.loadb %d[%zero]
  return %zero : i16
}
}

// -----

// A table that starts with its length, in memory that does not change, and code
// that uses it: a loop up to it, one down from it, and a search. Other accesses
// end there too. One whose first word is only read ends at the next.
// CHECK: module attributes {z.assumes = ["LEGAL", "NEXT"],
module attributes {z.version = 3 : i32, z.entry = @start, z.dynamic_end = 64 : i32,
    z.bytes = dense<"0x0300000000000000000000000100000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000030001000200030004000500000000000200080009000400000000000000000301020304000000000300100011001200130014000000000000000000000000000000000000000000000000"> : tensor<140xi8>} {
func.func @start(%x: i16) -> i16 {
  %zero = arith.constant 0 : i16
  %one = arith.constant 1 : i16
  %form = arith.constant 130 : i16
  %up = arith.constant 64 : i16
  %n = z.loadw %up[%zero]
  cf.br ^up(%one : i16)
^up(%i: i16):
  %0 = z.loadw %up[%i]
  %1 = arith.addi %i, %one : i16
  %2 = arith.cmpi sgt, %1, %n : i16
  cf.cond_br %2, ^search, ^up(%1 : i16)
^search:
  %any0 = z.loadw %zero[%zero]
  // CHECK: z.loadw{{.*}}z.ends = [#z.end<length 64 to 72, 72 to 256>], {{.*}}<64>, #z.numbers<-32768, -32767, -32766, -32765, 0, 1, 2, 3>], z.out = [#z.numbers<1, 2, 3>]
  %3 = z.loadw %up[%any0]
  %s = arith.constant 80 : i16
  %fields = arith.constant 82 : i16
  %count = z.loadw %s[%zero]
  %any1 = z.loadw %zero[%zero]
  %4 = z.scan %any1, %fields, %count, %form
  %any2 = z.loadw %zero[%zero]
  // CHECK: z.loadb{{.*}}z.ends = [#z.end<length 80 to 86, 86 to 256>], {{.*}}<80>, unit
  %5 = z.loadb %s[%any2]
  %d = arith.constant 96 : i16
  %m = z.loadb %d[%zero]
  cf.br ^down(%m : i16)
^down(%k: i16):
  %6 = z.loadb %d[%k]
  %7 = arith.subi %k, %one : i16
  %8 = arith.cmpi eq, %7, %zero : i16
  cf.cond_br %8, ^only, ^down(%7 : i16)
^only:
  %any3 = z.loadw %zero[%zero]
  // CHECK: z.loadb{{.*}}z.ends = [#z.end<length 96 to 100, 100 to 256>], {{.*}}<96>, unit
  %9 = z.loadb %d[%any3]
  %o = arith.constant 104 : i16
  %e = arith.constant 120 : i16
  %first = z.loadw %o[%zero]
  z.set 16, %first
  %any4 = z.loadw %zero[%zero]
  // CHECK: z.loadw{{.*}}z.ends = [#z.end<next 104 to 120, 108 to 256>], {{.*}}<104>, unit
  %10 = z.loadw %o[%any4]
  %11 = z.loadb %e[%zero]
  return %zero : i16
}
}

// -----

// Tables that one value is an index of have as many entries as the shortest. A
// table that code reads further shares nothing, nor do records.
// CHECK: module attributes {z.assumes = ["LEGAL", "NEXT"],
module attributes {z.version = 3 : i32, z.entry = @start,
    z.bytes = dense<[3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0]> : tensor<14xi8>} {
func.func @start() -> i16 {
  %zero = arith.constant 0 : i16
  %one = arith.constant 1 : i16
  %six = arith.constant 6 : i16
  %i = z.loadw %zero[%zero]
  %j = z.loadw %zero[%zero]
  %a = arith.constant 1000 : i16
  %b = arith.constant 1010 : i16
  %c = arith.constant 1200 : i16
  %d = arith.constant 1300 : i16
  %e = arith.constant 1310 : i16
  %f = arith.constant 1500 : i16
  %g = arith.constant 1510 : i16
  %h = arith.constant 1600 : i16
  %last = arith.constant 1700 : i16
  // CHECK: z.loadw{{.*}}z.ends = [#z.end<next 1000 to 1010, 1004 to 65536>]
  %0 = z.loadw %a[%i]
  // CHECK: z.loadb{{.*}}z.ends = [#z.end<family 1010 to 1015, 1012 to 65536>]
  %1 = z.loadb %b[%i]
  // The same value and one more.
  %i1 = arith.addi %i, %one : i16
  // CHECK: z.loadw{{.*}}z.ends = [#z.end<family 1200 to 1212, 1204 to 65536>]
  %2 = z.loadw %c[%i1]
  // CHECK: z.loadw{{.*}}z.ends = [#z.end<next 1300 to 1310, 1304 to 65536>]
  %3 = z.loadw %d[%j]
  // CHECK: z.loadw{{.*}}z.ends = [#z.end<next 1310 to 1500, 1324 to 65536>]
  %4 = z.loadw %e[%j]
  // This one could end after as many entries as the one at 1300.
  // CHECK: z.loadb{{.*}}z.ends = [#z.end<next 1600 to 1700, 1602 to 65536>]
  %far = z.loadb %h[%j]
  %5 = z.loadw %e[%six]
  %k = arith.muli %i, %six : i16
  // CHECK: z.loadb{{.*}}z.ends = [#z.end<next 1500 to 1510, 1507 to 65536>]
  %6 = z.loadb %f[%k]
  // CHECK: z.loadb{{.*}}z.ends = [#z.end<next 1510 to 1600, 1517 to 65536>]
  %7 = z.loadb %g[%k]
  %8 = z.loadb %last[%zero]
  return %zero : i16
}
}

// -----

// A table ends where the globals start that code names, and starts none among
// them. What is read past the end of memory has no end.
// CHECK: module attributes {z.assumes = ["LEGAL", "TABLES", "NEXT"],
module attributes {z.version = 3 : i32, z.entry = @start,
    z.bytes = dense<[3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0]> : tensor<14xi8>} {
func.func @start() -> i16 {
  %zero = arith.constant 0 : i16
  %two = arith.constant 2 : i16
  %a = arith.constant 200 : i16
  %b = arith.constant 260 : i16
  %last = arith.constant -2 : i16
  %0 = z.get 20
  %any0 = z.loadw %zero[%zero]
  // CHECK: z.loadb{{.*}}z.assumes = ["TABLES", "NEXT"], z.ends = [#z.end<format 200 to 256, 202 to 256>]
  %1 = z.loadb %a[%any0]
  %any1 = z.loadw %zero[%zero]
  // CHECK: z.loadb{{.*}}z.ends = [#z.end<format 260 to 266, 262 to 266>]{{.*}}z.in = [#z.numbers<260>, #z.numbers<0, 1, 2, 3, 4, 5>]
  %2 = z.loadb %b[%any1]
  // CHECK: z.loadw{{.*}} {z.in = [#z.numbers<-2>, unit]}
  %3 = z.loadw %last[%any1]
  return %zero : i16
}
}

// -----

// In memory that can change a first word is no length, although the same code
// uses it as one.
// CHECK: module attributes
module attributes {z.version = 3 : i32, z.entry = @start, z.dynamic_end = 104 : i32,
    z.bytes = dense<"0x0300000000000000000000000100000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000030001000200030000000000000000000000000000000000000000000000000000000000000000"> : tensor<104xi8>} {
func.func @start() -> i16 {
  %zero = arith.constant 0 : i16
  %one = arith.constant 1 : i16
  %up = arith.constant 64 : i16
  %next = arith.constant 96 : i16
  %n = z.loadw %up[%zero]
  cf.br ^up(%one : i16)
^up(%i: i16):
  %0 = z.loadw %up[%i]
  %1 = arith.addi %i, %one : i16
  %2 = arith.cmpi sgt, %1, %n : i16
  cf.cond_br %2, ^end, ^up(%1 : i16)
^end:
  %any = z.loadw %zero[%zero]
  // CHECK: z.loadw{{.*}}z.ends = [#z.end<next 64 to 96, {{[0-9]+}} to 256>]
  %3 = z.loadw %up[%any]
  %4 = z.loadb %next[%zero]
  return %zero : i16
}
}

// -----

// A store whose index has a range that goes past the end writes only to its
// table, and not to the table and the globals after it.
// CHECK: module attributes {z.assumes = ["LEGAL", "NEXT"],
module attributes {z.version = 3 : i32, z.entry = @start,
    z.bytes = dense<[3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0]> : tensor<14xi8>} {
func.func @start() -> i16 {
  %zero = arith.constant 0 : i16
  %seven = arith.constant 7 : i16
  %mask = arith.constant 255 : i16
  %a = arith.constant 200 : i16
  %b = arith.constant 210 : i16
  z.set 16, %zero
  %any = z.loadw %zero[%zero]
  %index = arith.andi %any, %mask : i16
  // CHECK: z.storew{{.*}} {z.assumes = ["NEXT"], z.ends = [#z.end<next 200 to 210, 204 to 256>], z.in = [#z.numbers<7>, #z.numbers<200>, #z.numbers<0, 1, 2, 3, 4>]}
  z.storew %seven, %a[%index]
  // CHECK: z.loadw{{.*}}z.out = [#z.numbers<0, 7>]
  %0 = z.loadw %a[%zero]
  // CHECK: z.loadw{{.*}}z.out = [#z.numbers<0>]
  %1 = z.loadw %b[%zero]
  // CHECK: z.get 16 {z.out = [#z.numbers<0>]}
  %2 = z.get 16
  return %zero : i16
}
}

// -----

// A loop that stops before the length goes no further than the entry before that
// one. One up from the length has no bound that comes from it.
// CHECK: module attributes
module attributes {z.version = 3 : i32, z.entry = @start, z.dynamic_end = 64 : i32,
    z.bytes = dense<"0x030000000000000000000000010000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000004000100020003000400000000000000000000000000000000000000000000000000000004000500060007000800000000000000000000000000000000000000000000000000000000000000000000"> : tensor<144xi8>} {
func.func @start() -> i16 {
  %zero = arith.constant 0 : i16
  %one = arith.constant 1 : i16
  %two = arith.constant 2 : i16
  %a = arith.constant 64 : i16
  %b = arith.constant 100 : i16
  %c = arith.constant 140 : i16
  %n = z.loadw %a[%zero]
  cf.br ^up(%one : i16)
^up(%i: i16):
  %0 = z.loadw %a[%i]
  %1 = arith.addi %i, %one : i16
  %2 = arith.cmpi slt, %1, %n : i16
  cf.cond_br %2, ^up(%1 : i16), ^other
^other:
  %any0 = z.loadw %zero[%zero]
  // CHECK: z.loadw{{.*}}z.ends = [#z.end<length 64 to 72, 72 to 256>]
  %3 = z.loadw %a[%any0]
  %m = z.loadw %b[%zero]
  cf.br ^on(%m : i16)
^on(%j: i16):
  %4 = z.loadw %b[%j]
  %5 = arith.addi %j, %one : i16
  %more = z.loadw %zero[%zero]
  %6 = arith.cmpi ne, %more, %zero : i16
  cf.cond_br %6, ^on(%5 : i16), ^end
^end:
  %any1 = z.loadw %zero[%zero]
  // CHECK: z.loadw{{.*}}z.ends = [#z.end<next 100 to 140, {{[0-9]+}} to 256>]
  %7 = z.loadw %b[%any1]
  %8 = z.loadb %c[%zero]
  return %zero : i16
}
}

// -----

// With the end of the table at 64 the address there is known, and then what goes
// through it can be the routine that is called. So the facts are those without
// the end.
// CHECK: module attributes
module attributes {z.version = 3 : i32, z.entry = @start,
    z.bytes = dense<"0x0300000000000000000000000100000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000500050005A005A000000000000000003E800000000000000000064000000000000000000000000000000000000"> : tensor<110xi8>} {
func.func @start() -> i16 {
  %zero = arith.constant 0 : i16
  %a = arith.constant 64 : i16
  %b = arith.constant 68 : i16
  %d = arith.constant 80 : i16
  %any0 = z.loadw %zero[%zero]
  // CHECK: z.loadw{{.*}} {z.assumes = ["NEXT"], z.ends = [#z.end<next 64 to 68, 68 to 256>], z.in = [#z.numbers<64>, #z.numbers<-32768, -32767, 0, 1>]}
  %at = z.loadw %a[%any0]
  %any1 = z.loadw %zero[%zero]
  z.storew %any1, %at[%zero]
  %routine = z.loadw %d[%zero]
  // CHECK: z.dispatch{{.*}}[@first] complete
  %0 = z.dispatch %routine() []
  %1 = z.loadb %b[%zero]
  return %zero : i16
}
func.func @first() -> i16 attributes {z.address = 2000 : i32} {
  %zero = arith.constant 0 : i16
  return %zero : i16
}
}

// -----

// With the end of the table at 68 the word at 90 can be another address than the
// one that the end of the table at 100 is of. So that access has no end.
// CHECK: module attributes
module attributes {z.version = 3 : i32, z.entry = @start,
    z.bytes = dense<"0x0300000000000000000000000100000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000500050005A005A000000000000000003E800000000000000000064000000000000000000000000000000000000"> : tensor<110xi8>} {
func.func @start() -> i16 {
  %zero = arith.constant 0 : i16
  %b = arith.constant 68 : i16
  %d = arith.constant 80 : i16
  %c = arith.constant 90 : i16
  %other = arith.constant 64 : i16
  %any0 = z.loadw %zero[%zero]
  // CHECK: z.loadw{{.*}}z.ends = [#z.end<next 68 to 80, 72 to 256>]
  %at = z.loadw %b[%any0]
  z.storew %other, %at[%zero]
  %base = z.loadw %c[%zero]
  %any1 = z.loadw %zero[%zero]
  // CHECK: z.loadb{{.*}} {z.in = [#z.numbers<64, 100>, unit]
  %0 = z.loadb %base[%any1]
  %1 = z.loadb %d[%zero]
  return %zero : i16
}
}

// -----

// Of two addresses one is null. The other one has all that a known index goes to,
// so that nothing is assumed. An index without a bound needs the end.
// CHECK: module attributes
module attributes {z.version = 3 : i32, z.entry = @start,
    z.bytes = dense<"0x0300000000000000000000000100000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000050000000000000000000000000000100020003000000000000000000000000000000000000000000000000"> : tensor<110xi8>} {
func.func @start() -> i16 {
  %zero = arith.constant 0 : i16
  %one = arith.constant 1 : i16
  %a = arith.constant 64 : i16
  %b = arith.constant 80 : i16
  %c = arith.constant 90 : i16
  %any = z.loadw %zero[%zero]
  %more = arith.cmpi ne, %any, %zero : i16
  cf.cond_br %more, ^at(%zero : i16), ^at(%b : i16)
^at(%at: i16):
  // CHECK: z.loadw{{.*}} {z.in = [#z.numbers<0, 80>, #z.numbers<1>]}
  %0 = z.loadw %at[%one]
  %1 = z.loadw %b[%zero]
  %2 = z.loadw %c[%zero]
  %3 = z.loadw %zero[%one]
  // CHECK: z.loadw{{.*}}z.assumes = ["NEXT"], z.ends = [#z.end<next 80 to 90, 84 to 256>]{{.*}}z.in = [#z.numbers<0, 80>, #z.numbers<-32768, -32767, -32766, -32765, -32764, -32728, -32727, -32726, -32725, -32724, 0, 1, 2, 3, 4, 40, 41, 42, 43, 44>]
  %4 = z.loadw %at[%3]
  return %zero : i16
}
}

// -----

// A base that can be in the header goes to more than the table that it also can
// be. A constant count is the size of the table that is searched, so what
// starts in it is no other one.
// CHECK: module attributes
module attributes {z.version = 3 : i32, z.entry = @start,
    z.bytes = dense<"0x030000000000000000000000010000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000"> : tensor<150xi8>} {
func.func @start() -> i16 {
  %zero = arith.constant 0 : i16
  %two = arith.constant 2 : i16
  %a = arith.constant 80 : i16
  %b = arith.constant 100 : i16
  %c = arith.constant 110 : i16
  %d = arith.constant 140 : i16
  %ten = arith.constant 10 : i16
  %form = arith.constant 130 : i16
  %any = z.loadw %zero[%zero]
  %more = arith.cmpi ne, %any, %zero : i16
  cf.cond_br %more, ^at(%two : i16), ^at(%a : i16)
^at(%at: i16):
  %index = z.loadw %zero[%two]
  %other = z.loadw %zero[%zero]
  // CHECK: z.loadw{{.*}} {z.in = [#z.numbers<2, 80>, unit]}
  %0 = z.loadw %at[%index]
  // CHECK: z.scan
  // CHECK-NOT: z.ends
  // CHECK: z.loadw
  %1 = z.scan %any, %b, %ten, %form
  %2 = z.loadw %c[%zero]
  %3 = z.loadw %d[%zero]
  // CHECK: z.loadw{{.*}}z.ends = [#z.end<next 100 to 140, 120 to 256>]
  %4 = z.loadw %b[%other]
  return %zero : i16
}
}

// -----

// A predecessor supplies the only nonzero table base.
module attributes {z.version = 3 : i32, z.entry = @start,
    z.bytes = dense<[3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0]> : tensor<14xi8>} {
func.func @start() -> i16 {
  %zero = arith.constant 0 : i16
  %two = arith.constant 2 : i16
  %a = arith.constant 1000 : i16
  %b = arith.constant 1010 : i16
  %any = z.loadw %zero[%zero]
  %coin = z.random %two
  %branch = arith.cmpi eq, %coin, %two : i16
  cf.cond_br %branch, ^read(%zero : i16), ^table
^read(%base: i16):
  // CHECK: z.loadw{{.*}}z.in = [#z.numbers<0, 1000>, #z.numbers<-32768, {{.*}}0, 1, 2, 3, 4, 500, 501, 502, 503, 504>], z.out = [#z.numbers<0>]
  %r = z.loadw %base[%any]
  return %r : i16
^table:
  %end = z.loadw %b[%zero]
  cf.br ^read(%a : i16)
}
}

// -----

// Bounding the pointer vector reveals the base of the second indexed load.
// Its two cells are known only after finding the end of that newly reached table.
// CHECK: module attributes {z.assumes = ["LEGAL", "NEXT"],
module attributes {z.version = 3 : i32, z.entry = @start, z.dynamic_end = 64 : i32,
    z.bytes = dense<"0x030000000000000000000000010000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000048004800000000002A002F0000"> : tensor<78xi8>} {
func.func @start() -> i16 {
  %zero = arith.constant 0 : i16
  %one = arith.constant 1 : i16
  %pointers = arith.constant 64 : i16
  %afterPointers = arith.constant 68 : i16
  %afterValues = arith.constant 76 : i16
  %i = z.loadw %zero[%zero]
  %j = z.loadw %zero[%one]
  // CHECK: z.loadw{{.*}}z.ends = [#z.end<next 64 to 68, 68 to 256>]{{.*}}z.out = [#z.numbers<72>]
  %base = z.loadw %pointers[%i]
  // CHECK: z.loadw{{.*}}z.ends = [#z.end<next 72 to 76, 76 to 256>]{{.*}}z.out = [#z.numbers<42, 47>]
  %value = z.loadw %base[%j]
  %a = z.loadw %afterPointers[%zero]
  %b = z.loadw %afterValues[%zero]
  return %value : i16
}
}
// -----

// A pointer vector followed by counted byte records. A mismatched final
// pointer invalidates the entire partition.
module attributes {z.version = 3 : i32, z.entry = @start, z.dynamic_end = 64 : i32,
  z.bytes = dense<"0x03000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000006400660068006a006c006e00700072007400760078007a007c007e0080008200840086011101110111011101110111011101110111011101110111011101110111011101110111"> : tensor<136xi8>} {
func.func @start() -> i16 {
  %zero = arith.constant 0 : i16
  %one = arith.constant 1 : i16
  %table = arith.constant 64 : i16
  %index = z.loadw %zero[%zero]
  // CHECK: z.loadw{{.*}}#z.end<next 64 to 100
  %base = z.loadw %table[%index]
  %count = z.loadb %base[%zero]
  %first = arith.addi %base, %one : i16
  cf.br ^head(%count, %first : i16, i16)
^head(%left: i16, %ptr: i16):
  %value = z.loadb %ptr[%zero]
  %advance = arith.addi %ptr, %one : i16
  %decr = arith.subi %left, %one : i16
  %more = arith.cmpi sgt, %decr, %zero : i16
  cf.cond_br %more, ^head(%decr, %advance : i16, i16), ^end
^end:
  return %value : i16
}
}
// -----

module attributes {z.version = 3 : i32, z.entry = @start, z.dynamic_end = 64 : i32,
  z.bytes = dense<"0x03000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000006400660068006a006c006e00700072007400760078007a007c007e0080008200840087011101110111011101110111011101110111011101110111011101110111011101110111"> : tensor<136xi8>} {
func.func @start() -> i16 {
  %zero = arith.constant 0 : i16
  %one = arith.constant 1 : i16
  %table = arith.constant 64 : i16
  %index = z.loadw %zero[%zero]
  // CHECK-NOT: #z.end<next 64 to 100
  %base = z.loadw %table[%index]
  %count = z.loadb %base[%zero]
  %first = arith.addi %base, %one : i16
  cf.br ^head(%count, %first : i16, i16)
^head(%left: i16, %ptr: i16):
  %value = z.loadb %ptr[%zero]
  %advance = arith.addi %ptr, %one : i16
  %decr = arith.subi %left, %one : i16
  %more = arith.cmpi sgt, %decr, %zero : i16
  cf.cond_br %more, ^head(%decr, %advance : i16, i16), ^end
^end:
  return %value : i16
}
}
// -----

// The displacement of a successful access rules out both boolean values.
// A different displacement lets them reach the table and must preserve them.
module attributes {z.version = 3 : i32, z.entry = @cursor,
    z.bytes = dense<[3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0]> : tensor<14xi8>} {
func.func @cursor() -> i16 {
  %zero = arith.constant 0 : i16
  %one = arith.constant 1 : i16
  %four = arith.constant 4 : i16
  %base = arith.constant 1002 : i16
  %end = arith.constant 1022 : i16
  %i = z.loadw %zero[%zero]
  %offset = arith.muli %i, %four : i16
  %at = arith.addi %base, %offset : i16
  %next = z.loadw %end[%zero]
  %flag = arith.cmpi ne, %next, %i : i16
  cf.cond_br %flag, ^loop(%at : i16), ^other
^other:
  %empty = arith.cmpi eq, %i, %zero : i16
  cf.cond_br %empty, ^loop(%zero : i16), ^loop(%one : i16)
^loop(%ptr: i16):
  // CHECK: z.loadb{{.*}}#z.end<next 1002 to 1022
  %maybe = z.loadb %ptr[%base]
  // CHECK-NEXT: arith.addi{{.*}}#z.numbers<4>]} : i16
  %before = arith.addi %ptr, %four : i16
  // CHECK-NEXT: z.loadw{{.*}}#z.end<next 1002 to 1022
  %word = z.loadw %ptr[%zero]
  // CHECK-NEXT: arith.addi{{.*}}z.out = [#z.range<-32766 to 32766 by 4>]
  %after = arith.addi %ptr, %four : i16
  return %after : i16
}
}

// -----

// Counted blocks rounded to whole words, with the displacement first.
module attributes {z.version = 3 : i32, z.entry = @padded, z.dynamic_end = 64 : i32,
  z.bytes = dense<"0x0300000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000640068006c007000740078007c008000840088008c009000940098009c00a000a400a8010a0b00010b0c00010c0d00010d0e00010e0f00010f100001101100011112000112130001131400011415000115160001161700011718000118190001191a00011a1b00011b1c00"> : tensor<172xi8>} {
// CHECK-LABEL: func.func @padded
func.func @padded() -> i16 {
  %zero = arith.constant 0 : i16
  %one = arith.constant 1 : i16
  %table = arith.constant 64 : i16
  %index = z.loadw %zero[%zero]
  // CHECK: z.loadw{{.*}}#z.end<next 64 to 100
  %base = z.loadw %table[%index]
  %count = z.loadb %base[%zero]
  %first = arith.addi %one, %base : i16
  cf.br ^head(%count, %first : i16, i16)
^head(%left: i16, %ptr: i16):
  %value = z.loadb %ptr[%zero]
  %two = arith.constant 2 : i16
  %advance = arith.addi %two, %ptr : i16
  %decr = arith.subi %left, %one : i16
  %more = arith.cmpi sgt, %decr, %zero : i16
  cf.cond_br %more, ^head(%decr, %advance : i16, i16), ^end
^end:
  return %value : i16
}
}
// -----

// A nonzero trailing byte is not padding.
module attributes {z.version = 3 : i32, z.entry = @invalid, z.dynamic_end = 64 : i32,
  z.bytes = dense<"0x0300000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000640068006c007000740078007c008000840088008c009000940098009c00a000a400a8010a0b00010b0c00010c0d00010d0e00010e0f00010f100001101100011112000112130001131400011415000115160001161700011718000118190001191a00011a1b00011b1cff"> : tensor<172xi8>} {
// CHECK-LABEL: func.func @invalid
func.func @invalid() -> i16 {
  %zero = arith.constant 0 : i16
  %one = arith.constant 1 : i16
  %table = arith.constant 64 : i16
  %index = z.loadw %zero[%zero]
  // CHECK-NOT: z.loadw{{.*}}#z.end<next 64 to 100
  %base = z.loadw %table[%index]
  %count = z.loadb %base[%zero]
  %first = arith.addi %one, %base : i16
  cf.br ^head(%count, %first : i16, i16)
^head(%left: i16, %ptr: i16):
  %value = z.loadb %ptr[%zero]
  %two = arith.constant 2 : i16
  %advance = arith.addi %two, %ptr : i16
  %decr = arith.subi %left, %one : i16
  %more = arith.cmpi sgt, %decr, %zero : i16
  cf.cond_br %more, ^head(%decr, %advance : i16, i16), ^end
^end:
  return %value : i16
}
}

// -----

// A counted pointer vector names contiguous counted tables. A gap
// between the two records in the second vector invalidates its layout.
module attributes {z.version = 3 : i32, z.entry = @start, z.dynamic_end = 64 : i32,
    z.bytes = dense<"0x0300000000000000000000000100000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000010007000200080009000000000000000200400044000000000002004000460000"> : tensor<98xi8>} {
func.func @start() -> i16 {
  %zero = arith.constant 0 : i16
  %a = arith.constant 80 : i16
  %b = arith.constant 90 : i16
  %i = z.loadw %zero[%zero]
  %n = z.loadw %a[%zero]
  // CHECK: z.loadw{{.*}}z.ends = [#z.end<length 80 to 86, 86 to 256>{{.*}}z.out = [#z.numbers<2, 64, 68>]
  %p = z.loadw %a[%i]
  %m = z.loadw %b[%zero]
  // CHECK-NOT: #z.end<length 90
  %q = z.loadw %b[%i]
  return %p : i16
}
}

// -----

// Only the first traversal must dereference the cursor before advancing.
module attributes {z.version = 3 : i32, z.entry = @first,
    z.bytes = dense<[3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0]> : tensor<14xi8>} {
// CHECK-LABEL: func.func @first
func.func @first() -> i16 {
  %zero = arith.constant 0 : i16
  %one = arith.constant 1 : i16
  %four = arith.constant 4 : i16
  %base = arith.constant 1002 : i16
  %end = arith.constant 1022 : i16
  %i = z.loadw %zero[%zero]
  %offset = arith.muli %i, %four : i16
  %at = arith.addi %base, %offset : i16
  %next = z.loadw %end[%zero]
  %flag = arith.cmpi ne, %next, %i : i16
  cf.cond_br %flag, ^start(%at : i16), ^start(%zero : i16)
^start(%p: i16):
  cf.br ^head(%p, %zero : i16, i16)
^head(%ptr: i16, %state: i16):
  %first = arith.cmpi eq, %state, %zero : i16
  cf.cond_br %first, ^load, ^advance
^load:
  %word = z.loadw %ptr[%zero]
  // CHECK: z.loadb{{.*}}z.in = [#z.numbers<1002, 1006, 1010, 1014, 1018>, #z.numbers<1>]
  %other = z.loadb %ptr[%one]
  // CHECK: arith.addi{{.*}}z.out = [#z.range<-32766 to 32766 by 4>]
  %after = arith.addi %ptr, %four : i16
  %stop = arith.cmpi eq, %word, %one : i16
  cf.cond_br %stop, ^done, ^advance
^advance:
  %new = arith.addi %ptr, %four : i16
  cf.br ^head(%new, %one : i16, i16)
^done:
  return %after : i16
}
}

// -----

// A marker can advance before the first dereference.
module attributes {z.version = 3 : i32, z.entry = @later,
    z.bytes = dense<[3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0]> : tensor<14xi8>} {
// CHECK-LABEL: func.func @later
func.func @later() -> i16 {
  %zero = arith.constant 0 : i16
  %one = arith.constant 1 : i16
  %four = arith.constant 4 : i16
  %base = arith.constant 1002 : i16
  %end = arith.constant 1022 : i16
  %i = z.loadw %zero[%zero]
  %offset = arith.muli %i, %four : i16
  %at = arith.addi %base, %offset : i16
  %next = z.loadw %end[%zero]
  %flag = arith.cmpi ne, %next, %i : i16
  cf.cond_br %flag, ^start(%at : i16), ^start(%zero : i16)
^start(%p: i16):
  cf.br ^head(%p, %one : i16, i16)
^head(%ptr: i16, %state: i16):
  %first = arith.cmpi eq, %state, %zero : i16
  cf.cond_br %first, ^load, ^advance
^load:
  %word = z.loadw %ptr[%zero]
  // CHECK: arith.addi{{.*}}z.out = [#z.range<-32768 to 32766 by 2>]
  %after = arith.addi %ptr, %four : i16
  %stop = arith.cmpi eq, %word, %one : i16
  cf.cond_br %stop, ^done, ^advance
^advance:
  %new = arith.addi %ptr, %four : i16
  cf.br ^head(%new, %zero : i16, i16)
^done:
  return %after : i16
}
}

// -----

// Shared reduction records follow the dictionary at odd addresses.
module attributes {z.version = 6 : i32, z.entry = @reductions,
    z.dynamic_end = 64 : i32, z.static_end = 116 : i32,
    z.bytes = dense<"0x06000000007300000040000001000040000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000900010000000000000000000001002800000000000000030029000000000000004d0057005700000000000000000001006b00"> : tensor<116xi8>} {
// CHECK-LABEL: func.func @reductions
func.func @reductions() -> i16 {
  %zero = arith.constant 0 : i16
  %one = arith.constant 1 : i16
  %vector = arith.constant 97 : i16
  %states = arith.constant 111 : i16
  %i = z.loadw %zero[%one]
  %j = z.loadw %one[%one]
  // CHECK: z.loadw{{.*}}z.ends = [#z.end<next 97 to 103, 101 to 116>]{{.*}}, z.out = [#z.numbers<77, 87>]
  %ptr = z.loadw %vector[%i]
  %state = z.loadw %states[%j]
  %target = z.loadw %ptr[%one]
  %count = z.loadw %ptr[%zero]
  // CHECK: z.dispatch{{.*}} [@first_action, @second_action] complete
  %result = z.dispatch %target(%count) []
  return %result : i16
}
// CHECK-LABEL: func.func @first_action
func.func @first_action(%n: i16) -> i16 attributes {z.address = 160 : i32} {
  // CHECK: return {z.in = [#z.numbers<1>]}
  return %n : i16
}
// CHECK-LABEL: func.func @second_action
func.func @second_action(%n: i16) -> i16 attributes {z.address = 164 : i32} {
  // CHECK: return {z.in = [#z.numbers<3>]}
  return %n : i16
}
}

// -----

// A missing reduction routine leaves the ordinary next table as the bound.
module attributes {z.version = 6 : i32, z.entry = @invalid_routine,
    z.dynamic_end = 64 : i32, z.static_end = 116 : i32,
    z.bytes = dense<"0x06000000007300000040000001000040000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000900010000000000000000000000002800000000000000000029000000000000004d0057005700000000000000000001006b00"> : tensor<116xi8>} {
// CHECK-LABEL: func.func @invalid_routine
func.func @invalid_routine() -> i16 {
  %zero = arith.constant 0 : i16
  %one = arith.constant 1 : i16
  %vector = arith.constant 97 : i16
  %states = arith.constant 111 : i16
  %i = z.loadw %zero[%one]
  %j = z.loadw %one[%one]
  // CHECK: z.loadw{{.*}}z.ends = [#z.end<next 97 to 111, 101 to 116>]{{.*}}
  %ptr = z.loadw %vector[%i]
  %state = z.loadw %states[%j]
  return %ptr : i16
}
func.func @action() -> i16 attributes {z.address = 160 : i32} {
  %zero = arith.constant 0 : i16
  return %zero : i16
}
}
