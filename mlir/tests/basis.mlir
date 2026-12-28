// RUN: mlir-opt --split-input-file --pass-pipeline='builtin.module(z-analyze{basis=true})' | FileCheck

// In `z.needs`, 1 is TABLES, 2 BOUNDS, 4 NAMED, 8 INTERRUPT, 16 REFERRED and
// 32 FOUND, 64 is NEXT, and -128 is a fact that FOUND is enough for. Each story
// has its globals at 256, and all bytes that are not here are 0.

// A global stays as it is if a store through any address misses it. That is
// true of the block that needs another value, and of the targets of a dispatch.
// CHECK: module attributes {{.*}}z.without = {ALL = ["LEGAL", "FOUND"], NAMED = ["LEGAL", "REFERRED"]}}
module attributes {z.version = 3 : i32, z.entry = @start,
    z.bytes = dense<[3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0]> : tensor<14xi8>} {
func.func @start() -> i16 {
  %zero = arith.constant 0 : i16
  %one = arith.constant 1 : i16
  %five = arith.constant 5 : i16
  %routine = arith.constant 1000 : i16
  z.set 16, %five
  z.set 17, %routine
  %most = arith.constant 32767 : i16
  %any = z.random %most
  %twice = arith.muli %any, %any : i16
  z.storew %one, %twice[%zero]
  // CHECK: z.get 16 {z.needs = array<i8: 4>, z.out = [#z.numbers<5>]}
  %0 = z.get 16
  // CHECK: arith.addi{{.*}}z.needs = array<i8: 4, -128, 4>, z.out = [#z.numbers<6>]}
  %1 = arith.addi %0, %one : i16
  // CHECK: arith.addi{{.*}}z.needs = array<i8: -128, -128, -128>, z.out = [#z.numbers<6>]}
  %2 = arith.addi %five, %one : i16
  %3 = z.get 17
  // CHECK: z.dispatch{{.*}} [@named] complete {z.in = [#z.numbers<1000>], z.needs = array<i8: 4, 4, 4>, z.out = [#z.numbers<9>]}
  %4 = z.dispatch %3() []
  %5 = arith.cmpi eq, %0, %five : i16
  cf.cond_br %5, ^end, ^other
^other:
  // CHECK: z.set 16{{.*}}{z.needs = array<i8: 4>, z.never}
  z.set 16, %zero
  return %one : i16
^end:
  return %4 : i16
}
func.func @named() -> i16 attributes {z.address = 2000 : i32} {
  %nine = arith.constant 9 : i16
  return %nine : i16
}
}

// -----

// Object 1 has 1000 as property 5. A store through that address misses a global,
// and is assumed to if nothing is known of properties. So either is enough.
// CHECK: module attributes {{.*}}z.without = {ALL = ["LEGAL"], TABLES = ["LEGAL", "NAMED"]}}
module attributes {z.version = 3 : i32, z.entry = @start,
    z.bytes = dense<"0x030000000000000000000040010000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000087002503E800"> : tensor<140xi8>} {
func.func @start() -> i16 {
  %zero = arith.constant 0 : i16
  %one = arith.constant 1 : i16
  %five = arith.constant 5 : i16
  z.set 16, %five
  // CHECK: z.prop{{.*}}z.needs = array<i8: -128, -128, 1>, z.out = [#z.numbers<1000>]}
  %base = z.prop %one[%five]
  z.storew %one, %base[%zero]
  // CHECK: z.get 16 {z.needs = array<i8: 0>, z.out = [#z.numbers<5>]}
  %0 = z.get 16
  return %0 : i16
}
}

// -----

// A routine that the interpreter calls at a new line. Nothing is known if it can
// come at any point.
// CHECK: module attributes {{.*}}z.without = {ALL = [], INTERRUPT = []}}
module attributes {z.version = 3 : i32, z.entry = @start,
    z.bytes = dense<[3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0]> : tensor<14xi8>} {
func.func @start() -> i16 {
  %zero = arith.constant 0 : i16
  %eight = arith.constant 8 : i16
  %routine = arith.constant 1000 : i16
  z.sys "put_wind_prop"(%zero, %eight, %routine)
  // CHECK: arith.addi{{.*}}z.needs = array<i8: 8, 8, 8>, z.out = [#z.numbers<16>]}
  %0 = arith.addi %eight, %eight : i16
  return %0 : i16
}
func.func @line() -> i16 attributes {z.address = 2000 : i32} {
  %nine = arith.constant 9 : i16
  return %nine : i16
}
}

// -----

// An address that is no routine. Without FOUND nothing is known.
// CHECK: module attributes {{.*}}z.without = {ALL = ["LEGAL", "FOUND"], FOUND = []}}
module attributes {z.version = 3 : i32, z.entry = @start,
    z.bytes = dense<[3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0]> : tensor<14xi8>} {
func.func @start() -> i16 {
  %eight = arith.constant 8 : i16
  %absent = arith.constant 1001 : i16
  // CHECK: arith.addi{{.*}}z.needs = array<i8: -96, -96, -96>, z.out = [#z.numbers<16>]}
  %0 = arith.addi %eight, %eight : i16
  // CHECK: z.dispatch{{.*}} [] complete {{.*}}z.needs = array<i8: -96, -128, -96>}
  %1 = z.dispatch %absent() []
  return %0 : i16
}
}

// -----

// A dispatch to any address. No run comes back from it if it only goes to
// routines that something names, as there is none.
// CHECK: module attributes {{.*}}z.without = {ALL = ["LEGAL", "FOUND"], REFERRED = ["LEGAL", "FOUND"]}}
module attributes {z.version = 3 : i32, z.entry = @start,
    z.bytes = dense<[3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0]> : tensor<14xi8>} {
func.func @start() -> i16 {
  %eight = arith.constant 8 : i16
  %most = arith.constant 32767 : i16
  %any = z.random %most
  %0 = z.dispatch %any() []
  // CHECK: z.get 16 {z.needs = array<i8: 16>, z.never}
  %1 = z.get 16
  %2 = arith.addi %eight, %eight : i16
  return %1 : i16
}
func.func @other() -> i16 attributes {z.address = 2000 : i32} {
  %nine = arith.constant 9 : i16
  z.set 16, %nine
  return %nine : i16
}
}

// -----

// If a store reaches the global, a block gives a range with a lesser stride, one
// that ends later, more numbers, and one more routine.
// CHECK: module attributes {{.*}}z.without = {ALL = ["LEGAL"], NAMED = ["LEGAL"]}}
module attributes {z.version = 3 : i32, z.entry = @start,
    z.bytes = dense<[3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0]> : tensor<14xi8>} {
func.func @start() -> i16 {
  %zero = arith.constant 0 : i16
  %one = arith.constant 1 : i16
  %two = arith.constant 2 : i16
  %five = arith.constant 5 : i16
  %fifty = arith.constant 50 : i16
  %first = arith.constant 1000 : i16
  %second = arith.constant 1010 : i16
  %most = arith.constant 32767 : i16
  %any = z.random %most
  %far = arith.muli %any, %any : i16
  z.set 16, %five
  z.storew %one, %far[%zero]
  %0 = z.get 16
  %1 = z.random %fifty
  %2 = arith.addi %1, %one : i16
  %3 = arith.muli %1, %two : i16
  %4 = arith.muli %2, %two : i16
  %5 = arith.cmpi eq, %0, %five : i16
  cf.cond_br %5, ^end(%3, %3, %two, %first, %4 : i16, i16, i16, i16, i16),
             ^other
^other:
  cf.br ^end(%2, %4, %3, %second, %4 : i16, i16, i16, i16, i16)
^end(%a: i16, %b: i16, %c: i16, %d: i16, %e: i16):
  // CHECK: arith.addi{{.*}}{z.in = [#z.range<2 to 100 by 2>, #z.range<2 to 100 by 2>], z.needs = array<i8: 4, 4, 4>
  %6 = arith.addi %a, %b : i16
  // CHECK: arith.addi{{.*}}{z.in = [#z.numbers<2>, #z.range<4 to 102 by 2>], z.needs = array<i8: 4, -128, 4>
  %7 = arith.addi %c, %e : i16
  // CHECK: z.dispatch{{.*}} [@first] complete {z.in = [#z.numbers<1000>], z.needs = array<i8: 4, 4, 4>
  %8 = z.dispatch %d() []
  return %8 : i16
}
func.func @first() -> i16 attributes {z.address = 2000 : i32} {
  %nine = arith.constant 9 : i16
  return %nine : i16
}
func.func @second() -> i16 attributes {z.address = 2020 : i32} {
  %ten = arith.constant 10 : i16
  return %ten : i16
}
}

// -----

// A loop runs to the number in a global, which a write is assumed to
// miss. Without that nothing says where the loop ends.
// CHECK: module attributes {{.*}}z.without = {ALL = ["LEGAL"], NAMED = ["LEGAL"]}
module attributes {z.version = 3 : i32, z.entry = @start,
    z.dynamic_end = 1000 : i32, z.static_end = 1006 : i32,
    z.bytes = dense<[3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0]> : tensor<14xi8>} {
func.func @start() -> i16 {
  %zero = arith.constant 0 : i16
  %two = arith.constant 2 : i16
  %first = arith.constant 1000 : i16
  %last = arith.constant 1006 : i16
  %most = arith.constant 32767 : i16
  %any = z.random %most
  %far = arith.muli %any, %any : i16
  z.set 16, %last
  z.storew %two, %far[%zero]
  cf.br ^turn(%first : i16)
^turn(%p: i16):
  // CHECK: z.loadw{{.*}}{z.in = [#z.numbers<1000, 1002, 1004>, #z.numbers<0>], z.needs = array<i8: 4, -128, 4>, z.out = [#z.numbers<0>]}
  %word = z.loadw %p[%zero]
  %next = arith.addi %p, %two : i16
  %end = z.get 16
  %more = arith.cmpi ne, %next, %end : i16
  cf.cond_br %more, ^turn(%next : i16), ^end
^end:
  return %word : i16
}
}

// -----

// A table ends where the next one starts, or it can have anything.
// CHECK: module attributes {{.*}}z.without = {ALL = ["LEGAL"], NEXT = ["LEGAL"]}}
module attributes {z.version = 3 : i32, z.entry = @start,
    z.bytes = dense<[3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0]> : tensor<14xi8>} {
func.func @start() -> i16 {
  %zero = arith.constant 0 : i16
  %one = arith.constant 1 : i16
  %table = arith.constant 1000 : i16
  %next = arith.constant 1010 : i16
  %any = z.loadw %zero[%zero]
  // CHECK: z.loadw{{.*}}z.needs = array<i8: -128, -128, 64>, z.out = [#z.numbers<0>]}
  %0 = z.loadw %table[%any]
  // CHECK: arith.addi{{.*}}z.needs = array<i8: 64, -128, 64>, z.out = [#z.numbers<1>]}
  %1 = arith.addi %0, %one : i16
  %2 = z.loadw %next[%zero]
  return %1 : i16
}
}

// -----

// Object 1 has 1000 as property 5, so no run comes to the store. If nothing is
// known of properties one does, and that is the first time that it is found to
// write a global.
// CHECK: module attributes {{.*}}z.without = {ALL = ["LEGAL"], TABLES = ["LEGAL"]}}
module attributes {z.version = 3 : i32, z.entry = @start,
    z.bytes = dense<"0x030000000000000000000040010000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000087002503E800"> : tensor<140xi8>} {
func.func @start() -> i16 {
  %zero = arith.constant 0 : i16
  %one = arith.constant 1 : i16
  %five = arith.constant 5 : i16
  %globals = arith.constant 256 : i16
  %routine = arith.constant 1000 : i16
  z.set 16, %five
  %0 = z.prop %one[%five]
  %1 = arith.cmpi eq, %0, %routine : i16
  cf.cond_br %1, ^end, ^other(%globals : i16)
^other(%base: i16):
  // CHECK: z.storew{{.*}}{z.needs = array<i8: 1>, z.never}
  z.storew %one, %base[%zero]
  cf.br ^end
^end:
  // CHECK: z.get 16 {z.needs = array<i8: 1>, z.out = [#z.numbers<5>]}
  %2 = z.get 16
  return %2 : i16
}
}
