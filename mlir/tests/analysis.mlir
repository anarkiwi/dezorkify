// RUN: mlir-opt --split-input-file --pass-pipeline='builtin.module(z-analyze{assume=TABLES,BOUNDS,NAMED,INTERRUPT,REFERRED,FOUND})' | FileCheck
// RUN: mlir-opt --split-input-file --pass-pipeline='builtin.module(z-analyze{assume=FOUND})' | FileCheck --check-prefix=PROVEN

// Each story has its globals at 256, and all bytes that are not here are 0.

// A counter that is stepped, used in a routine that is called, and only then tested.
// CHECK: module attributes {z.assumes = ["LEGAL"],
// PROVEN: module attributes {z.assumes = ["LEGAL"],
module attributes {z.version = 3 : i32, z.entry = @start,
    z.bytes = dense<[3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0]> : tensor<14xi8>} {
// CHECK-LABEL: func.func @start
// PROVEN-LABEL: func.func @start
func.func @start() -> i16 {
  %one = arith.constant 1 : i16
  %last = arith.constant 300 : i16
  cf.br ^step
^step:
  // CHECK: z.get 16{{.*}}{z.out = [#z.range<0 to 299 by 1>]}
  %0 = z.get 16
  // CHECK: arith.addi{{.*}}{z.in = [#z.range<0 to 299 by 1>, #z.numbers<1>], z.out = [#z.range<1 to 300 by 1>]}
  %1 = arith.addi %0, %one : i16
  z.set 16, %1
  // CHECK: call{{.*}}{z.out = [#z.numbers<0>]}
  %2 = func.call @use() : () -> i16
  // CHECK: z.get 16{{.*}}{z.out = [#z.range<1 to 300 by 1>]}
  %3 = z.get 16
  %4 = arith.cmpi slt, %3, %last : i16
  cf.cond_br %4, ^step, ^end
^end:
  // CHECK: z.get 16{{.*}}{z.out = [#z.numbers<300>]}
  %5 = z.get 16
  // CHECK: return{{.*}}{z.in = [#z.numbers<300>]}
  return %5 : i16
}
// CHECK-LABEL: func.func @use
// PROVEN-LABEL: func.func @use
func.func @use() -> i16 {
  %table = arith.constant 1000 : i16
  // CHECK: z.get 16{{.*}}{z.out = [#z.range<1 to 300 by 1>]}
  %0 = z.get 16
  // CHECK: z.loadb{{.*}}{z.from = [#z.numbers<1000>, unit], z.in = [#z.numbers<1000>, #z.range<1 to 300 by 1>], z.out = [#z.numbers<0>]}
  %1 = z.loadb %table[%0]
  // CHECK: return{{.*}}{z.in = [#z.numbers<0>]}
  return %1 : i16
}
}

// -----

// Recursion on an argument, with a depth in a global.
// CHECK: module attributes {z.assumes = ["LEGAL"],
// PROVEN: module attributes {z.assumes = ["LEGAL"],
module attributes {z.version = 3 : i32, z.entry = @start,
    z.bytes = dense<[3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0]> : tensor<14xi8>} {
// CHECK-LABEL: func.func @start
// PROVEN-LABEL: func.func @start
func.func @start() -> i16 {
  %n = arith.constant 100 : i16
  // CHECK: call{{.*}}{z.in = [#z.numbers<100>]}
  %0 = func.call @down(%n) : (i16) -> i16
  // CHECK: z.get 16{{.*}}{z.out = [#z.range<0 to 100 by 1>]}
  %1 = z.get 16
  // CHECK: return{{.*}}{z.in = [#z.range<0 to 100 by 1>]}
  return %1 : i16
}
// CHECK-LABEL: func.func @down
// PROVEN-LABEL: func.func @down
func.func @down(%n: i16) -> i16 {
  %zero = arith.constant 0 : i16
  %one = arith.constant 1 : i16
  %0 = arith.cmpi eq, %n, %zero : i16
  cf.cond_br %0, ^end, ^more
^more:
  z.set 16, %n
  // CHECK: arith.subi{{.*}}{z.in = [#z.range<1 to 100 by 1>, #z.numbers<1>], z.out = [#z.range<0 to 99 by 1>]}
  %1 = arith.subi %n, %one : i16
  // CHECK: call{{.*}}{z.in = [#z.range<0 to 99 by 1>]}
  %2 = func.call @down(%1) : (i16) -> i16
  // CHECK: arith.addi{{.*}}{z.in = [unit, #z.numbers<1>]}
  %3 = arith.addi %2, %one : i16
  // CHECK: return{{[^{]*$}}
  return %3 : i16
^end:
  // CHECK: return{{.*}}{z.in = [#z.numbers<0>]}
  return %zero : i16
}
}

// -----

// A loop to a constant that is far away, in steps of 3.
// CHECK: module attributes {z.assumes = ["LEGAL"],
// PROVEN: module attributes {z.assumes = ["LEGAL"],
module attributes {z.version = 3 : i32, z.entry = @start,
    z.bytes = dense<[3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0]> : tensor<14xi8>} {
// CHECK-LABEL: func.func @start
// PROVEN-LABEL: func.func @start
func.func @start() -> i16 {
  %zero = arith.constant 0 : i16
  %three = arith.constant 3 : i16
  %last = arith.constant 30000 : i16
  cf.br ^step(%zero : i16)
^step(%n: i16):
  // CHECK: z.loadb{{.*}}{z.in = [#z.range<0 to 29997 by 3>, #z.numbers<0>], z.out = [#z.range<0 to 255 by 1>]}
  %0 = z.loadb %n[%zero]
  // CHECK: arith.addi{{.*}}{z.in = [#z.range<0 to 29997 by 3>, #z.numbers<3>], z.out = [#z.range<3 to 30000 by 3>]}
  %1 = arith.addi %n, %three : i16
  %2 = arith.cmpi slt, %1, %last : i16
  cf.cond_br %2, ^step(%1 : i16), ^end
^end:
  // CHECK: return{{.*}}{z.in = [#z.numbers<30000>]}
  return %1 : i16
}
}

// -----

// Two loops up to a value that has its own bound, one of them without a test.
// CHECK: module attributes {z.assumes = ["LEGAL"],
// PROVEN: module attributes {z.assumes = ["LEGAL"],
module attributes {z.version = 3 : i32, z.entry = @start,
    z.bytes = dense<[3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0]> : tensor<14xi8>} {
// CHECK-LABEL: func.func @start
// PROVEN-LABEL: func.func @start
func.func @start() -> i16 {
  %k = arith.constant 12 : i16
  // CHECK: z.loadw{{.*}}{z.in = [#z.numbers<12>, #z.numbers<12>]}
  %a = z.loadw %k[%k]
  %zero = arith.constant 0 : i16
  %one = arith.constant 1 : i16
  // CHECK: z.loadb{{.*}}{z.in = [#z.numbers<0>, unit], z.out = [#z.range<0 to 255 by 1>]}
  %size = z.loadb %zero[%a]
  cf.br ^step(%zero : i16)
^step(%n: i16):
  // CHECK: arith.addi{{.*}}{z.in = [#z.range<0 to 255 by 1>, #z.numbers<1>], z.out = [#z.range<1 to 256 by 1>]}
  %0 = arith.addi %n, %one : i16
  %1 = arith.cmpi sgt, %0, %size : i16
  cf.cond_br %1, ^other(%zero : i16), ^step(%0 : i16)
^other(%m: i16):
  // CHECK: arith.addi{{.*}}{z.in = [unit, #z.numbers<1>]}
  %2 = arith.addi %m, %one : i16
  // CHECK: z.loadb{{.*}}{z.in = [#z.numbers<0>, unit], z.out = [#z.range<0 to 255 by 1>]}
  %3 = z.loadb %zero[%2]
  %4 = arith.cmpi eq, %3, %zero : i16
  cf.cond_br %4, ^end, ^other(%2 : i16)
^end:
  // CHECK: return{{[^{]*$}}
  return %2 : i16
}
}

// -----

// Stores that can go to a global.
// CHECK: module attributes {z.assumes = ["LEGAL", "BOUNDS", "NAMED"],
// PROVEN: module attributes {z.assumes = ["LEGAL"],
module attributes {z.version = 3 : i32, z.entry = @start,
    z.bytes = dense<[3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0]> : tensor<14xi8>} {
// CHECK-LABEL: func.func @start
// PROVEN-LABEL: func.func @start
func.func @start() -> i16 {
  %k = arith.constant 12 : i16
  // CHECK: z.loadw{{.*}}{z.in = [#z.numbers<12>, #z.numbers<12>]}
  %a = z.loadw %k[%k]
  %zero = arith.constant 0 : i16
  %five = arith.constant 5 : i16
  %seven = arith.constant 7 : i16
  %table = arith.constant 1000 : i16
  %words = arith.constant 254 : i16
  z.set 16, %five
  z.set 17, %five
  // CHECK: z.loadb{{.*}}{z.in = [#z.numbers<0>, unit], z.out = [#z.range<0 to 255 by 1>]}
  %n = z.loadb %zero[%a]
  %f = arith.andi %n, %seven : i16
  // Within a table that is known.
  z.storeb %seven, %table[%n]
  // CHECK: z.get 16{{.*}}{z.out = [#z.numbers<5>]}
  %0 = z.get 16
  // To one global.
  z.storew %seven, %words[%five]
  z.storew %seven, %words[%f]
  // CHECK: z.get 16{{.*}}{z.out = [#z.numbers<5, 7>]}
  %1 = z.get 16
  // CHECK: z.get 17{{.*}}{z.out = [#z.numbers<5, 7>]}
  %2 = z.get 17
  // Any distance from a table that is known.
  z.set 16, %five
  // CHECK: z.storew{{.*}}{z.apart = [unit, #z.numbers<1000>, unit], z.assumes = ["BOUNDS"], z.in = [#z.numbers<7>, #z.numbers<1000>, unit]}
  // PROVEN: z.storew{{.*}}{z.in = [#z.numbers<7>, #z.numbers<1000>, unit]}
  z.storew %seven, %table[%a]
  // CHECK: z.get 16{{.*}}{z.out = [#z.numbers<5>]}
  // PROVEN: z.get 16{{[^{]*$}}
  %3 = z.get 16
  // Any table.
  // CHECK: z.loadw{{.*}}{z.in = [#z.numbers<1000>, #z.numbers<0>]}
  %address = z.loadw %table[%zero]
  z.set 17, %five
  // CHECK: z.storew{{.*}}{z.apart = [unit, #z.range<-32768 to 32767 by 1>, unit], z.assumes = ["NAMED"], z.in = [#z.numbers<7>, unit, #z.numbers<0>]}
  // PROVEN: z.storew{{.*}}{z.in = [#z.numbers<7>, unit, #z.numbers<0>]}
  z.storew %seven, %address[%zero]
  // CHECK: z.get 17{{.*}}{z.out = [#z.numbers<5>]}
  // PROVEN: z.get 17{{[^{]*$}}
  %4 = z.get 17
  // CHECK: return{{.*}}{z.in = [#z.numbers<5>]}
  // PROVEN: return{{[^{]*$}}
  return %4 : i16
}
}

// -----

// A dispatch to an address from a table.
// CHECK: module attributes {z.assumes = ["LEGAL", "REFERRED"],
// PROVEN: module attributes {z.assumes = ["LEGAL", "FOUND"],
module attributes {z.version = 3 : i32, z.entry = @start,
    z.bytes = dense<[3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0]> : tensor<14xi8>} {
// CHECK-LABEL: func.func @start
// PROVEN-LABEL: func.func @start
func.func @start() -> i16 {
  %zero = arith.constant 0 : i16
  %five = arith.constant 5 : i16
  %named = arith.constant 1000 : i16
  z.set 16, %five
  %head = arith.constant 12 : i16
  // CHECK: z.loadw{{.*}}{z.in = [#z.numbers<12>, #z.numbers<12>]}
  %0 = z.loadw %head[%head]
  // CHECK: z.dispatch{{.*}} [] {z.assumes = ["REFERRED"], z.in = [unit, #z.numbers<5>], z.out = [#z.numbers<0, 5>]}
  // PROVEN: z.dispatch{{.*}}{z.assumes = ["FOUND"], z.in = [unit, #z.numbers<5>], z.out = [#z.numbers<0, 5>]}
  %1 = z.dispatch %0(%five) []
  // CHECK: z.get 16{{.*}}{z.out = [#z.numbers<5>]}
  %2 = z.get 16
  // CHECK: z.get 17{{.*}}{z.out = [#z.numbers<0, 9>]}
  %3 = z.get 17
  // The routine that is called with nothing, and 0.
  %4 = z.random %five
  %5 = arith.cmpi eq, %4, %five : i16
  cf.cond_br %5, ^call(%named : i16), ^call(%zero : i16)
^call(%6: i16):
  // CHECK: z.dispatch{{.*}} [@named] complete {z.in = [#z.numbers<0, 1000>], z.out = [#z.numbers<0, 5>]}
  %7 = z.dispatch %6() []
  // CHECK: return{{.*}}{z.in = [#z.numbers<0, 5>]}
  return %7 : i16
}
// CHECK-LABEL: func.func @named
// PROVEN-LABEL: func.func @named
func.func @named(%a: i16) -> i16 attributes {z.address = 2000 : i32} {
  %nine = arith.constant 9 : i16
  // CHECK: z.get 16{{.*}}{z.out = [#z.numbers<5>]}
  %0 = z.get 16
  z.set 17, %nine
  // CHECK: return{{.*}}{z.in = [#z.numbers<0, 5>]}
  return %a : i16
}
// CHECK-LABEL: func.func @other
// PROVEN-LABEL: func.func @other
func.func @other(%a: i16) -> i16 attributes {z.address = 3000 : i32} {
  // CHECK: z.set 16{{.*}}{z.never}
  // PROVEN: z.set 16{{.*}}{z.in = [#z.numbers<5>]}
  z.set 16, %a
  // CHECK: return{{[^{]*$}}
  // PROVEN: return{{.*}}{z.in = [#z.numbers<5>]}
  return %a : i16
}
}

// -----

// A dispatch to an address that no routine has.
// CHECK: module attributes {z.assumes = ["LEGAL", "FOUND"],
// PROVEN: module attributes {z.assumes = ["LEGAL", "FOUND"],
module attributes {z.version = 3 : i32, z.entry = @start,
    z.bytes = dense<[3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0]> : tensor<14xi8>} {
// CHECK-LABEL: func.func @start
// PROVEN-LABEL: func.func @start
func.func @start() -> i16 {
  %absent = arith.constant 1001 : i16
  // CHECK: z.dispatch{{.*}} [] complete {z.assumes = ["FOUND"], z.in = [#z.numbers<1001>]}
  %0 = z.dispatch %absent() []
  // CHECK: return{{.*}}{z.never}
  return %0 : i16
}
}

// -----

// A test limits a global until something writes there.
// CHECK: module attributes {z.assumes = ["LEGAL"],
// PROVEN: module attributes {z.assumes = ["LEGAL"],
module attributes {z.version = 3 : i32, z.entry = @start,
    z.bytes = dense<[3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0]> : tensor<14xi8>} {
// CHECK-LABEL: func.func @start
// PROVEN-LABEL: func.func @start
func.func @start() -> i16 {
  %k = arith.constant 12 : i16
  // CHECK: z.loadw{{.*}}{z.in = [#z.numbers<12>, #z.numbers<12>]}
  %a = z.loadw %k[%k]
  %ten = arith.constant 10 : i16
  %twenty = arith.constant 20 : i16
  z.set 16, %a
  // CHECK: z.get 16{{[^{]*$}}
  %0 = z.get 16
  %1 = arith.cmpi sgt, %0, %ten : i16
  %2 = arith.cmpi slt, %0, %twenty : i16
  %3 = arith.andi %1, %2 : i1
  cf.cond_br %3, ^in, ^out
^in:
  // CHECK: z.get 16{{.*}}{z.out = [#z.numbers<11, 12, 13, 14, 15, 16, 17, 18, 19>]}
  %4 = z.get 16
  // CHECK: call{{.*}}{z.out = [#z.numbers<1>]}
  %5 = func.call @quiet() : () -> i16
  // CHECK: z.get 16{{.*}}{z.out = [#z.numbers<11, 12, 13, 14, 15, 16, 17, 18, 19>]}
  %6 = z.get 16
  // CHECK: call{{.*}}{z.out = [#z.numbers<1>]}
  %7 = func.call @loud() : () -> i16
  // CHECK: z.get 16{{.*}}{z.out = [#z.numbers<1>]}
  %8 = z.get 16
  // CHECK: return{{.*}}{z.in = [#z.numbers<1>]}
  return %8 : i16
^out:
  // CHECK: z.get 16{{[^{]*$}}
  %9 = z.get 16
  // CHECK: return{{[^{]*$}}
  return %9 : i16
}
// CHECK-LABEL: func.func @quiet
// PROVEN-LABEL: func.func @quiet
func.func @quiet() -> i16 {
  %one = arith.constant 1 : i16
  // CHECK: z.get 16{{.*}}{z.out = [#z.numbers<11, 12, 13, 14, 15, 16, 17, 18, 19>]}
  %0 = z.get 16
  z.set 17, %one
  // CHECK: return{{.*}}{z.in = [#z.numbers<1>]}
  return %one : i16
}
// CHECK-LABEL: func.func @loud
// PROVEN-LABEL: func.func @loud
func.func @loud() -> i16 {
  %one = arith.constant 1 : i16
  z.set 16, %one
  // CHECK: return{{.*}}{z.in = [#z.numbers<1>]}
  return %one : i16
}
}

// -----

// A value that is thrown through a routine.
// CHECK: module attributes {z.assumes = ["LEGAL"],
// PROVEN: module attributes {z.assumes = ["LEGAL"],
module attributes {z.version = 3 : i32, z.entry = @start,
    z.bytes = dense<[3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0]> : tensor<14xi8>} {
// CHECK-LABEL: func.func @start
// PROVEN-LABEL: func.func @start
func.func @start() -> i16 {
  %one = arith.constant 1 : i16
  // CHECK: call{{.*}}{z.out = [#z.numbers<4>]}
  %0 = func.call @catches() : () -> i16
  // CHECK: z.get 16{{.*}}{z.out = [#z.numbers<3>]}
  %1 = z.get 16
  // CHECK: return{{.*}}{z.in = [#z.numbers<4>]}
  return %0 : i16
}
// CHECK-LABEL: func.func @catches
// PROVEN-LABEL: func.func @catches
func.func @catches() -> i16 {
  %two = arith.constant 2 : i16
  %frame = z.catch
  // CHECK: call{{[^{]*$}}
  %0 = func.call @between(%frame) : (i16) -> i16
  // CHECK: z.set 16{{.*}}{z.never}
  z.set 16, %two
  // CHECK: return{{[^{]*$}}
  return %two : i16
}
// CHECK-LABEL: func.func @between
// PROVEN-LABEL: func.func @between
func.func @between(%frame: i16) -> i16 {
  %three = arith.constant 3 : i16
  z.set 16, %three
  // CHECK: call{{[^{]*$}}
  %0 = func.call @throws(%frame) : (i16) -> i16
  // CHECK: return{{.*}}{z.never}
  return %0 : i16
}
// CHECK-LABEL: func.func @throws
// PROVEN-LABEL: func.func @throws
func.func @throws(%frame: i16) -> i16 {
  %four = arith.constant 4 : i16
  // CHECK: z.throw{{.*}}{z.in = [#z.numbers<4>, unit]}
  z.throw %four, %frame
}
}

// -----

// A routine that the interpreter calls at a new line.
// CHECK: module attributes {z.assumes = ["LEGAL", "INTERRUPT"],
// PROVEN: module attributes {z.assumes = [],
module attributes {z.version = 3 : i32, z.entry = @start,
    z.bytes = dense<[3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0]> : tensor<14xi8>} {
// CHECK-LABEL: func.func @start
// PROVEN-LABEL: func.func @start
func.func @start() -> i16 {
  %zero = arith.constant 0 : i16
  %eight = arith.constant 8 : i16
  %routine = arith.constant 1000 : i16
  // CHECK: z.set 16{{.*}}{z.in = [#z.numbers<8>]}
  // PROVEN: z.set 16{{[^{]*$}}
  z.set 16, %eight
  // CHECK: z.sys{{.*}}{z.assumes = ["INTERRUPT"], z.in = [#z.numbers<0>, #z.numbers<8>, #z.numbers<1000>]}
  // PROVEN: z.sys{{[^{]*$}}
  z.sys "put_wind_prop"(%zero, %eight, %routine)
  // CHECK: z.get 16{{.*}}{z.out = [#z.numbers<8>]}
  // PROVEN: z.get 16{{[^{]*$}}
  %0 = z.get 16
  // CHECK: return{{.*}}{z.in = [#z.numbers<8>]}
  // PROVEN: return{{[^{]*$}}
  return %0 : i16
}
// CHECK-LABEL: func.func @line
// PROVEN-LABEL: func.func @line
func.func @line(%a: i16) -> i16 attributes {z.address = 2000 : i32} {
  // CHECK: z.get 16{{[^{]*$}}
  %0 = z.get 16
  // CHECK: return{{.*}}{z.in = [#z.numbers<0>]}
  // PROVEN: return{{[^{]*$}}
  return %a : i16
}
}

// -----

// What is restored is the state of a save, but a table that is restored is written.
// CHECK: module attributes {z.assumes = ["LEGAL"],
// PROVEN: module attributes {z.assumes = ["LEGAL"],
module attributes {z.version = 3 : i32, z.entry = @start,
    z.bytes = dense<[3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0]> : tensor<14xi8>} {
// CHECK-LABEL: func.func @start
// PROVEN-LABEL: func.func @start
func.func @start() -> i16 {
  %five = arith.constant 5 : i16
  %globals = arith.constant 256 : i16
  z.set 16, %five
  // CHECK: z.sys{{[^{]*$}}
  %0 = z.sys "restore"() reads writes -> i16
  // CHECK: z.get 16{{.*}}{z.out = [#z.numbers<5>]}
  %1 = z.get 16
  // CHECK: z.sys{{.*}}{z.in = [#z.numbers<256>, #z.numbers<5>, #z.numbers<5>]}
  %2 = z.sys "restore"(%globals, %five, %five) reads writes -> i16
  // CHECK: z.get 16{{[^{]*$}}
  %3 = z.get 16
  // CHECK: return{{[^{]*$}}
  return %3 : i16
}
}

// -----

// An operation that can write anything to any global, before and after sets.
// CHECK: module attributes {z.assumes = ["LEGAL"],
// PROVEN: module attributes {z.assumes = ["LEGAL"],
module attributes {z.version = 3 : i32, z.entry = @start,
    z.bytes = dense<[3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0]> : tensor<14xi8>} {
// CHECK-LABEL: func.func @start
// PROVEN-LABEL: func.func @start
func.func @start() -> i16 {
  %three = arith.constant 3 : i16
  %five = arith.constant 5 : i16
  %named = arith.constant 1000 : i16
  z.set 16, %five
  // CHECK: z.get 16{{.*}}{z.out = [#z.numbers<5>]}
  %0 = z.get 16
  %1 = func.call @wild() : () -> i16
  // CHECK: z.get 16{{[^{]*$}}
  %2 = z.get 16
  // A routine that does not write it leaves it as it is at each call.
  %3 = func.call @quiet() : () -> i16
  // CHECK: z.get 16{{[^{]*$}}
  %4 = z.get 16
  z.set 16, %five
  %5 = func.call @quiet() : () -> i16
  // CHECK: z.get 16{{.*}}{z.out = [#z.numbers<5>]}
  %6 = z.get 16
  %7 = func.call @wild() : () -> i16
  %8 = func.call @reads() : () -> i16
  %9 = func.call @sets() : () -> i16
  // CHECK: z.get 16{{.*}}{z.out = [#z.numbers<3>]}
  %10 = z.get 16
  %11 = z.dispatch %named() []
  // CHECK: z.get 16{{[^{]*$}}
  %12 = z.get 16
  z.set 16, %five
  %13 = arith.cmpi eq, %4, %three : i16
  cf.cond_br %13, ^wild, ^end
^wild:
  %14 = func.call @wild() : () -> i16
  cf.br ^end
^end:
  // CHECK: z.get 16{{[^{]*$}}
  %15 = z.get 16
  %16 = arith.cmpi eq, %15, %five : i16
  cf.cond_br %16, ^same, ^other
^same:
  // CHECK: z.get 16{{.*}}{z.out = [#z.numbers<5>]}
  %17 = z.get 16
  return %17 : i16
^other:
  // CHECK: z.get 16{{[^{]*$}}
  %18 = z.get 16
  return %18 : i16
}
func.func @wild() -> i16 {
  %five = arith.constant 5 : i16
  %globals = arith.constant 256 : i16
  %0 = z.sys "restore"(%globals, %five, %five) reads writes -> i16
  return %five : i16
}
func.func @quiet() -> i16 {
  %one = arith.constant 1 : i16
  return %one : i16
}
// CHECK-LABEL: func.func @reads
func.func @reads() -> i16 {
  // CHECK: z.get 16{{[^{]*$}}
  %0 = z.get 16
  return %0 : i16
}
func.func @sets() -> i16 {
  %three = arith.constant 3 : i16
  z.set 16, %three
  return %three : i16
}
func.func @named() -> i16 attributes {z.address = 2000 : i32} {
  %0 = func.call @wild() : () -> i16
  return %0 : i16
}
}

// -----

// The same through blocks with one way in, and through a routine that may set it.
// CHECK: module attributes {z.assumes = ["LEGAL"],
// PROVEN: module attributes {z.assumes = ["LEGAL"],
module attributes {z.version = 3 : i32, z.entry = @start,
    z.bytes = dense<[3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0]> : tensor<14xi8>} {
// CHECK-LABEL: func.func @start
// PROVEN-LABEL: func.func @start
func.func @start() -> i16 {
  %five = arith.constant 5 : i16
  %0 = func.call @branches() : () -> i16
  z.set 16, %five
  // CHECK: z.get 16{{.*}}{z.out = [#z.numbers<5>]}
  %1 = z.get 16
  %2 = func.call @branches() : () -> i16
  // CHECK: z.get 16{{[^{]*$}}
  %3 = z.get 16
  %4 = func.call @may() : () -> i16
  // CHECK: z.get 16{{[^{]*$}}
  %5 = z.get 16
  return %5 : i16
}
// CHECK-LABEL: func.func @branches
func.func @branches() -> i16 {
  %five = arith.constant 5 : i16
  %globals = arith.constant 256 : i16
  %0 = z.random %five
  %1 = arith.cmpi eq, %0, %five : i16
  %2 = z.sys "restore"(%globals, %five, %five) reads writes -> i16
  cf.cond_br %1, ^one, ^other
^one:
  %3 = func.call @reads() : () -> i16
  return %3 : i16
^other:
  return %five : i16
}
func.func @reads() -> i16 {
  // CHECK: z.get 16{{[^{]*$}}
  %0 = z.get 16
  return %0 : i16
}
func.func @may() -> i16 {
  %five = arith.constant 5 : i16
  %0 = z.random %five
  %1 = arith.cmpi eq, %0, %five : i16
  cf.cond_br %1, ^one, ^other
^one:
  z.set 16, %five
  return %five : i16
^other:
  return %0 : i16
}
}

// -----

// The same through a dispatch to one of two, and another that sets it.
// CHECK: module attributes {z.assumes = ["LEGAL"],
// PROVEN: module attributes {z.assumes = ["LEGAL"],
module attributes {z.version = 3 : i32, z.entry = @start,
    z.bytes = dense<[3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0]> : tensor<14xi8>} {
// CHECK-LABEL: func.func @start
// PROVEN-LABEL: func.func @start
func.func @start() -> i16 {
  %five = arith.constant 5 : i16
  %wild = arith.constant 1000 : i16
  %quiet = arith.constant 1500 : i16
  %0 = z.random %five
  %1 = arith.cmpi eq, %0, %five : i16
  z.set 16, %five
  cf.cond_br %1, ^call(%wild : i16), ^call(%quiet : i16)
^call(%2: i16):
  // CHECK: z.dispatch{{.*}} [@wild, @quiet] complete
  %3 = z.dispatch %2() []
  // CHECK: z.get 16{{[^{]*$}}
  %4 = z.get 16
  return %4 : i16
}
func.func @wild() -> i16 attributes {z.address = 2000 : i32} {
  %five = arith.constant 5 : i16
  %globals = arith.constant 256 : i16
  %0 = z.sys "restore"(%globals, %five, %five) reads writes -> i16
  return %five : i16
}
func.func @quiet() -> i16 attributes {z.address = 3000 : i32} {
  %one = arith.constant 1 : i16
  return %one : i16
}
func.func @sets() -> i16 attributes {z.address = 4000 : i32} {
  %three = arith.constant 3 : i16
  z.set 16, %three
  return %three : i16
}
}

// -----

// The same through a dispatch to one of two that no text says anything of.
// CHECK: module attributes {z.assumes = ["LEGAL"],
// PROVEN: module attributes {z.assumes = ["LEGAL"],
module attributes {z.version = 3 : i32, z.entry = @start,
    z.bytes = dense<[3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0]> : tensor<14xi8>} {
// CHECK-LABEL: func.func @start
// PROVEN-LABEL: func.func @start
func.func @start() -> i16 {
  %five = arith.constant 5 : i16
  %wild = arith.constant 1000 : i16
  %quiet = arith.constant 1500 : i16
  %0 = z.random %five
  %1 = arith.cmpi eq, %0, %five : i16
  z.set 16, %five
  cf.cond_br %1, ^call(%wild : i16), ^call(%quiet : i16)
^call(%2: i16):
  // CHECK: z.dispatch{{.*}} [@wild, @quiet] complete
  %3 = z.dispatch %2() []
  // CHECK: z.get 16{{[^{]*$}}
  %4 = z.get 16
  return %4 : i16
}
func.func @wild() -> i16 attributes {z.address = 2000 : i32} {
  %five = arith.constant 5 : i16
  %globals = arith.constant 256 : i16
  %0 = z.sys "restore"(%globals, %five, %five) reads writes -> i16
  return %five : i16
}
func.func @quiet() -> i16 attributes {z.address = 3000 : i32} {
  %one = arith.constant 1 : i16
  return %one : i16
}
}

// -----

// The same at the end of a routine that sets it first, and in what is known of it where blocks start.
// CHECK: module attributes {z.assumes = ["LEGAL"],
// PROVEN: module attributes {z.assumes = ["LEGAL"],
// GLOBALS: module attributes {z.assumes = ["LEGAL"],
module attributes {z.version = 3 : i32, z.entry = @start,
    z.bytes = dense<[3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0]> : tensor<14xi8>} {
// GLOBALS-LABEL: func.func @silent
func.func @silent() -> i16 {
  // GLOBALS: arith.constant {{.*}}z.globals = [unit, unit,
  %one = arith.constant 1 : i16
  return %one : i16
}
// CHECK-LABEL: func.func @start
// PROVEN-LABEL: func.func @start
// GLOBALS-LABEL: func.func @start
func.func @start() -> i16 {
  // GLOBALS: arith.constant {{.*}}z.globals = [#z.numbers<0>, #z.numbers<0>,
  %five = arith.constant 5 : i16
  %0 = func.call @silent() : () -> i16
  %1 = func.call @both() : () -> i16
  %2 = func.call @last() : () -> i16
  // CHECK: z.get 16{{[^{]*$}}
  %3 = z.get 16
  // Only this says that a run reads it.
  // CHECK: z.get 17{{[^{]*$}}
  %4 = z.get 17
  return %3 : i16
}
func.func @last() -> i16 {
  %five = arith.constant 5 : i16
  %globals = arith.constant 256 : i16
  z.set 16, %five
  %0 = z.sys "restore"(%globals, %five, %five) reads writes -> i16
  return %five : i16
}
// GLOBALS-LABEL: func.func @both
func.func @both() -> i16 {
  // GLOBALS: arith.constant {{.*}}z.globals = [#z.numbers<0>, #z.numbers<0>,
  %five = arith.constant 5 : i16
  %globals = arith.constant 256 : i16
  z.set 16, %five
  %0 = z.sys "restore"(%globals, %five, %five) reads writes -> i16
  %1 = arith.cmpi eq, %0, %five : i16
  cf.cond_br %1, ^one, ^other
^one:
  // GLOBALS: call @silent() {{.*}}z.globals = [unit, unit,
  %2 = func.call @silent() : () -> i16
  return %2 : i16
^other:
  return %five : i16
}
}

// -----

// The same before a value is thrown through a routine.
// CHECK: module attributes {z.assumes = ["LEGAL"],
// PROVEN: module attributes {z.assumes = ["LEGAL"],
module attributes {z.version = 3 : i32, z.entry = @start,
    z.bytes = dense<[3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0]> : tensor<14xi8>} {
// CHECK-LABEL: func.func @start
// PROVEN-LABEL: func.func @start
func.func @start() -> i16 {
  %five = arith.constant 5 : i16
  z.set 16, %five
  %0 = func.call @catches() : () -> i16
  // CHECK: z.get 16{{[^{]*$}}
  %1 = z.get 16
  return %1 : i16
}
func.func @catches() -> i16 {
  %frame = z.catch
  %0 = func.call @throws(%frame) : (i16) -> i16
  return %0 : i16
}
func.func @throws(%frame: i16) -> i16 {
  %five = arith.constant 5 : i16
  %globals = arith.constant 256 : i16
  %0 = z.sys "restore"(%globals, %five, %five) reads writes -> i16
  z.throw %five, %frame
}
}

// -----

// A counter that a mask holds and no test.
// CHECK: module attributes {z.assumes = ["LEGAL"],
// PROVEN: module attributes {z.assumes = ["LEGAL"],
module attributes {z.version = 3 : i32, z.entry = @start,
    z.bytes = dense<[3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0]> : tensor<14xi8>} {
// CHECK-LABEL: func.func @start
// PROVEN-LABEL: func.func @start
func.func @start() -> i16 {
  %zero = arith.constant 0 : i16
  %one = arith.constant 1 : i16
  %mask = arith.constant 255 : i16
  cf.br ^step(%zero : i16)
^step(%n: i16):
  // CHECK: arith.addi{{.*}}{z.in = [#z.range<0 to 255 by 1>, #z.numbers<1>], z.out = [#z.range<1 to 256 by 1>]}
  %0 = arith.addi %n, %one : i16
  %1 = arith.andi %0, %mask : i16
  // CHECK: z.loadb{{.*}}{z.in = [#z.numbers<0>, #z.range<0 to 255 by 1>], z.out = [#z.range<0 to 255 by 1>]}
  %2 = z.loadb %zero[%1]
  %3 = arith.cmpi eq, %2, %one : i16
  cf.cond_br %3, ^end, ^step(%1 : i16)
^end:
  // CHECK: return{{.*}}{z.in = [#z.range<1 to 256 by 1>]}
  return %0 : i16
}
}

// -----

// A test of a value that a global had before it was written.
// CHECK: module attributes {z.assumes = ["LEGAL"],
// PROVEN: module attributes {z.assumes = ["LEGAL"],
module attributes {z.version = 3 : i32, z.entry = @start,
    z.bytes = dense<[3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0]> : tensor<14xi8>} {
// CHECK-LABEL: func.func @start
// PROVEN-LABEL: func.func @start
func.func @start() -> i16 {
  %k = arith.constant 12 : i16
  // CHECK: z.loadw{{.*}}{z.in = [#z.numbers<12>, #z.numbers<12>]}
  %a = z.loadw %k[%k]
  %ten = arith.constant 10 : i16
  z.set 16, %a
  // CHECK: z.get 16{{[^{]*$}}
  %0 = z.get 16
  // CHECK: call{{.*}}{z.out = [#z.numbers<20>]}
  %1 = func.call @loud() : () -> i16
  %3 = arith.cmpi slt, %0, %ten : i16
  cf.cond_br %3, ^less, ^more
^less:
  // CHECK: z.get 16{{[^{]*$}}
  %4 = z.get 16
  // CHECK: return{{[^{]*$}}
  return %4 : i16
^more:
  // CHECK: z.get 16{{[^{]*$}}
  %5 = z.get 16
  // CHECK: return{{[^{]*$}}
  return %5 : i16
}
// CHECK-LABEL: func.func @loud
// PROVEN-LABEL: func.func @loud
func.func @loud() -> i16 {
  %twenty = arith.constant 20 : i16
  %0 = z.random %twenty
  %1 = arith.cmpi eq, %0, %twenty : i16
  cf.cond_br %1, ^write, ^end
^write:
  z.set 16, %twenty
  cf.br ^end
^end:
  // CHECK: return{{.*}}{z.in = [#z.numbers<20>]}
  return %twenty : i16
}
}

// -----

// What is printed goes to a table that is not known.
// CHECK: module attributes {z.assumes = ["LEGAL", "NAMED"],
// PROVEN: module attributes {z.assumes = ["LEGAL"],
module attributes {z.version = 3 : i32, z.entry = @start,
    z.bytes = dense<[3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0]> : tensor<14xi8>} {
// CHECK-LABEL: func.func @start
// PROVEN-LABEL: func.func @start
func.func @start() -> i16 {
  %k = arith.constant 12 : i16
  // CHECK: z.loadw{{.*}}{z.in = [#z.numbers<12>, #z.numbers<12>]}
  %a = z.loadw %k[%k]
  %three = arith.constant 3 : i16
  z.set 16, %three
  // CHECK: z.sys{{.*}}{z.apart = [unit, #z.range<-32768 to 32767 by 1>], z.assumes = ["NAMED"], z.in = [#z.numbers<3>, unit]}
  // PROVEN: z.sys{{.*}}{z.in = [#z.numbers<3>, unit]}
  z.sys "output_stream"(%three, %a) reads writes
  z.print num(%three)
  %table = arith.constant 100 : i16
  // CHECK: z.loadw{{.*}}z.out = [#z.numbers<0>]}
  // PROVEN: z.loadw{{.*}}{z.in = [#z.numbers<100>, #z.numbers<3>]}
  %1 = z.loadw %table[%three]
  // CHECK: z.get 16{{.*}}{z.out = [#z.numbers<3>]}
  // PROVEN: z.get 16{{[^{]*$}}
  %0 = z.get 16
  // CHECK: return{{.*}}{z.in = [#z.numbers<3>]}
  // PROVEN: return{{[^{]*$}}
  return %0 : i16
}
}

// -----

// Bytes that nothing can write.
// CHECK: module attributes {z.assumes = ["LEGAL"],
// PROVEN: module attributes {z.assumes = ["LEGAL"],
module attributes {z.version = 3 : i32, z.entry = @start, z.dynamic_end = 6 : i32, z.static_end = 14 : i32,
    z.bytes = dense<[3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0]> : tensor<14xi8>} {
// CHECK-LABEL: func.func @start
// PROVEN-LABEL: func.func @start
func.func @start() -> i16 {
  %five = arith.constant 5 : i16
  %seven = arith.constant 7 : i16
  // CHECK: z.loadb{{.*}}{z.in = [#z.numbers<5>, #z.numbers<5>], z.out = [#z.numbers<0>]}
  %0 = z.loadb %five[%five]
  // CHECK: z.loadb{{.*}}{z.in = [#z.numbers<7>, #z.numbers<5>], z.out = [#z.numbers<1>]}
  %1 = z.loadb %seven[%five]
  // CHECK: z.loadw{{.*}}{z.in = [#z.numbers<7>, #z.numbers<5>]}
  %2 = z.loadw %seven[%five]
  // From 6 to 13.
  %zero = arith.constant 0 : i16
  // CHECK: z.loadb{{.*}}{z.in = [#z.numbers<0>, #z.numbers<5>], z.out = [#z.range<0 to 255 by 1>]}
  %a = z.loadb %zero[%five]
  %b = arith.andi %a, %seven : i16
  %six = arith.constant 6 : i16
  // CHECK: z.loadb{{.*}}{z.in = [#z.numbers<6>, #z.numbers<0, 1, 2, 3, 4, 5, 6, 7>], z.out = [#z.numbers<0, 1>]}
  %3 = z.loadb %six[%b]
  // CHECK: z.loadb{{.*}}{z.in = [#z.numbers<5>, #z.numbers<0, 1, 2, 3, 4, 5, 6, 7>], z.out = [#z.range<0 to 255 by 1>]}
  %4 = z.loadb %five[%b]
  // CHECK: return{{.*}}{z.in = [#z.numbers<0, 1>]}
  return %3 : i16
}
}

// -----

// What a routine always writes takes the place of what its caller wrote.
// CHECK: module attributes {z.assumes = ["LEGAL"],
// PROVEN: module attributes {z.assumes = ["LEGAL"],
module attributes {z.version = 3 : i32, z.entry = @start,
    z.bytes = dense<[3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0]> : tensor<14xi8>} {
// CHECK-LABEL: func.func @start
// PROVEN-LABEL: func.func @start
func.func @start() -> i16 {
  // CHECK: call{{.*}}{z.out = [#z.numbers<5>]}
  %0 = func.call @between() : () -> i16
  // CHECK: z.get 16{{.*}}{z.out = [#z.numbers<5>]}
  %1 = z.get 16
  // CHECK: return{{.*}}{z.in = [#z.numbers<5>]}
  return %1 : i16
}
// CHECK-LABEL: func.func @between
// PROVEN-LABEL: func.func @between
func.func @between() -> i16 {
  %seven = arith.constant 7 : i16
  z.set 16, %seven
  // CHECK: call{{.*}}{z.out = [#z.numbers<5>]}
  %0 = func.call @last() : () -> i16
  // CHECK: return{{.*}}{z.in = [#z.numbers<5>]}
  return %0 : i16
}
// CHECK-LABEL: func.func @last
// PROVEN-LABEL: func.func @last
func.func @last() -> i16 {
  %five = arith.constant 5 : i16
  z.set 16, %five
  // CHECK: return{{.*}}{z.in = [#z.numbers<5>]}
  return %five : i16
}
}

// -----

// An open dispatch without arguments. The local has the value of the file.
// CHECK: module attributes {z.assumes = ["LEGAL", "REFERRED"],
// PROVEN: module attributes {z.assumes = ["LEGAL", "FOUND"],
module attributes {z.version = 3 : i32, z.entry = @start,
    z.bytes = dense<[3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0]> : tensor<14xi8>} {
// CHECK-LABEL: func.func @start
// PROVEN-LABEL: func.func @start
func.func @start() -> i16 {
  %named = arith.constant 1000 : i16
  %head = arith.constant 12 : i16
  // CHECK: z.loadw{{.*}}{z.in = [#z.numbers<12>, #z.numbers<12>]}
  %0 = z.loadw %head[%head]
  // CHECK: z.dispatch{{.*}}{z.assumes = ["REFERRED"], z.out = [#z.numbers<0>]}
  // PROVEN: z.dispatch{{.*}}{z.assumes = ["FOUND"], z.out = [#z.numbers<0>]}
  %1 = z.dispatch %0() []
  // CHECK: return{{.*}}{z.in = [#z.numbers<0>]}
  return %1 : i16
}
// CHECK-LABEL: func.func @named
// PROVEN-LABEL: func.func @named
func.func @named(%a: i16) -> i16 attributes {z.address = 2000 : i32} {
  // CHECK: z.loadb{{.*}}{z.in = [#z.numbers<0>, #z.numbers<0>], z.out = [#z.range<0 to 255 by 1>]}
  %0 = z.loadb %a[%a]
  // CHECK: return{{.*}}{z.in = [#z.numbers<0>]}
  return %a : i16
}
}

// -----

// A test of a value that a global had before a store that can go there.
// CHECK: module attributes {z.assumes = ["LEGAL"],
// PROVEN: module attributes {z.assumes = ["LEGAL"],
module attributes {z.version = 3 : i32, z.entry = @start,
    z.bytes = dense<[3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0]> : tensor<14xi8>} {
// CHECK-LABEL: func.func @start
// PROVEN-LABEL: func.func @start
func.func @start() -> i16 {
  %k = arith.constant 12 : i16
  // CHECK: z.loadw{{.*}}{z.in = [#z.numbers<12>, #z.numbers<12>]}
  %a = z.loadw %k[%k]
  %one = arith.constant 1 : i16
  %ten = arith.constant 10 : i16
  %globals = arith.constant 256 : i16
  z.set 16, %a
  // CHECK: z.get 16{{[^{]*$}}
  %0 = z.get 16
  %b = arith.andi %a, %one : i16
  z.storew %ten, %globals[%b]
  %1 = arith.cmpi slt, %0, %ten : i16
  cf.cond_br %1, ^less, ^more
^less:
  // CHECK: z.get 16{{[^{]*$}}
  %2 = z.get 16
  // CHECK: return{{[^{]*$}}
  return %2 : i16
^more:
  // CHECK: z.get 17{{.*}}{z.out = [#z.numbers<0, 10>]}
  %3 = z.get 17
  // CHECK: return{{.*}}{z.in = [#z.numbers<0, 10>]}
  return %3 : i16
}
}

// -----

// A loop that later starts from less. It only steps up, so that start is its least value.
// CHECK: module attributes {z.assumes = ["LEGAL"],
// PROVEN: module attributes {z.assumes = ["LEGAL"],
module attributes {z.version = 3 : i32, z.entry = @start,
    z.bytes = dense<[3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0]> : tensor<14xi8>} {
// CHECK-LABEL: func.func @start
// PROVEN-LABEL: func.func @start
func.func @start() -> i16 {
  %ten = arith.constant 10 : i16
  %twenty = arith.constant 20 : i16
  // CHECK: call{{.*}}{z.in = [#z.numbers<20>], z.out = [#z.numbers<61>]}
  %0 = func.call @loop(%twenty) : (i16) -> i16
  %k = arith.constant 12 : i16
  %a = z.loadw %k[%k]
  %one = arith.constant 1 : i16
  %b = arith.andi %a, %one : i16
  %less = arith.addi %b, %ten : i16
  // CHECK: call{{.*}}{z.in = [#z.numbers<10, 11>], z.out = [#z.numbers<61>]}
  %1 = func.call @loop(%less) : (i16) -> i16
  // CHECK: return{{.*}}{z.in = [#z.numbers<61>]}
  return %1 : i16
}
// CHECK-LABEL: func.func @loop
// PROVEN-LABEL: func.func @loop
func.func @loop(%from: i16) -> i16 {
  %one = arith.constant 1 : i16
  %last = arith.constant 60 : i16
  cf.br ^step(%from : i16)
^step(%n: i16):
  // CHECK: arith.addi{{.*}}{z.in = [#z.range<10 to 60 by 1>, #z.numbers<1>], z.out = [#z.range<11 to 61 by 1>]}
  %0 = arith.addi %n, %one : i16
  %1 = arith.cmpi sgt, %0, %last : i16
  cf.cond_br %1, ^end, ^step(%0 : i16)
^end:
  // CHECK: return{{.*}}{z.in = [#z.numbers<61>]}
  return %0 : i16
}
}

// -----

// A value is equal to itself, but not to another one that can be the same numbers.
// CHECK: module attributes
// PROVEN: module attributes
module attributes {z.version = 5 : i32, z.entry = @start} {
// CHECK-LABEL: func.func @start
// PROVEN-LABEL: func.func @start
func.func @start() -> i16 {
  %two = arith.constant 2 : i16
  %0 = z.random %two
  %1 = z.random %two
  // CHECK: arith.cmpi eq{{.*}}z.out = [#z.numbers<1>]}
  %2 = arith.cmpi eq, %0, %0 : i16
  // CHECK: arith.cmpi eq{{.*}}z.out = [#z.numbers<0, 1>]}
  %3 = arith.cmpi eq, %0, %1 : i16
  // CHECK: arith.subi{{.*}}z.out = [#z.numbers<-1, 0, 1>]}
  %4 = arith.subi %0, %1 : i16
  // CHECK: arith.subi{{.*}}z.out = [#z.numbers<0>]}
  %5 = arith.subi %0, %0 : i16
  cf.cond_br %3, ^same, ^other
^same:
  return %4 : i16
^other:
  // CHECK: ^bb2
  // CHECK-NOT: z.never
  // CHECK: return
  return %5 : i16
}
}

// -----

// Object 1 has 3 as property 7 and 256 as property 5. Object 2 has 9 as
// property 5. The default of property 7 is 2.
// CHECK: module attributes {z.assumes = ["LEGAL", "TABLES"],
// PROVEN: module attributes {z.assumes = ["LEGAL"],
module attributes {z.version = 3 : i32, z.entry = @start,
    z.bytes = dense<[
        3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 64, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 144, 0, 0, 0,
        0, 0, 0, 0, 0, 151, 0, 7, 3, 37, 1, 0, 0, 0, 37, 0, 9, 0]> : tensor<156xi8>} {
// CHECK-LABEL: func.func @start
// PROVEN-LABEL: func.func @start
func.func @start() -> i16 {
  %one = arith.constant 1 : i16
  %two = arith.constant 2 : i16
  %five = arith.constant 5 : i16
  %seven = arith.constant 7 : i16
  %value = arith.constant 1000 : i16
  %any = z.random %two
  // CHECK: z.prop{{.*}}{z.assumes = ["TABLES"], z.in = [#z.numbers<1, 2>, #z.numbers<7>], z.out = [#z.numbers<2, 3>]}
  // PROVEN: z.prop{{.*}}{z.in = [#z.numbers<1, 2>, #z.numbers<7>]}
  %0 = z.prop %any[%seven]
  // CHECK: z.prop{{.*}}z.out = [#z.numbers<3>]}
  %1 = z.prop %one[%seven]
  %other = arith.subi %any, %one : i16
  // CHECK: z.prop{{.*}}z.out = [#z.numbers<0, 3>]}
  %2 = z.prop %other[%seven]
  // CHECK: z.propaddr{{.*}}z.out = [#z.numbers<0, 146>]}
  // PROVEN: z.propaddr{{.*}}{z.in = [#z.numbers<1, 2>, #z.numbers<7>]}
  %3 = z.propaddr %any[%seven]
  // CHECK: z.propaddr{{.*}}z.out = [#z.numbers<148, 153>]}
  %4 = z.propaddr %any[%five]
  // What is written later in the text is there too.
  // CHECK: z.prop{{.*}}z.out = [#z.numbers<9, 256, 1000>]}
  %5 = z.prop %any[%five]
  z.setprop %two[%five], %value
  // CHECK: z.prop{{.*}}z.out = [#z.numbers<256>]}
  %unchanged = z.prop %one[%five]
  // CHECK: z.prop{{.*}}z.out = [#z.numbers<9, 1000>]}
  %changed = z.prop %two[%five]
  return %5 : i16
}
}

// -----

// The nonzero-address edge selects object 1 and property 7 through a
// saved frame slot. The other object only has property 5.
module attributes {z.version = 3 : i32, z.entry = @present,
    z.bytes = dense<[
        3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 64, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 144, 0, 0, 0,
        0, 0, 0, 0, 0, 151, 0, 7, 3, 37, 1, 0, 0, 0, 37, 0, 9, 0]> : tensor<156xi8>} {
// CHECK-LABEL: func.func @present
// PROVEN-LABEL: func.func @present
func.func @present() -> i16 attributes {z.explicit = "name"} {
  %zero = arith.constant 0 : i16
  %one = arith.constant 1 : i16
  %two = arith.constant 2 : i16
  %five = arith.constant 5 : i16
  %any = z.random %two
  %max = arith.constant 31 : i16
  %selector = z.random %max
  // CHECK: z.propaddr {{.*}}z.out = [#z.numbers<0, 146, 148, 153>]}
  %dynamic = z.propaddr %any[%selector]
  %seven = arith.constant 7 : i16
  %number = z.random %seven
  z.set 16, %any
  z.set 17, %number
  %object = z.get 16
  %field = z.get 17
  %high = arith.cmpi sgt, %field, %five : i16
  cf.cond_br %high, ^lookup, ^absent
^lookup:
  %addr = z.propaddr %object[%field]
  z.setvar %one, %addr
  %copy = z.getvar %one
  %missing = arith.cmpi eq, %zero, %copy : i16
  cf.cond_br %missing, ^absent, ^found
^absent:
  return %zero : i16
^found:
  %again = z.get 16
  %which = z.get 17
  // CHECK: z.prop {{.*}}z.in = [#z.numbers<1>, #z.numbers<5>], z.out = [#z.numbers<256>]}
  // PROVEN: z.prop {{.*}}z.in = [#z.numbers<1, 2>, #z.numbers<5>]}
  %base = z.prop %again[%five]
  %index = arith.subi %which, %five : i16
  z.push %index
  // CHECK: z.pop {z.out = [#z.numbers<2>]}
  // PROVEN: z.pop {z.out = [#z.numbers<1, 2>]}
  %pop = z.pop
  %value = z.loadw %base[%pop]
  return %value : i16
}
}

// -----

// Object 1 has property 7 after property 5, where the search for it does not
// come. So it has the default.
// CHECK: module attributes {z.assumes = ["LEGAL", "TABLES"],
module attributes {z.version = 3 : i32, z.entry = @start,
    z.bytes = dense<[
        3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 64, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 144, 0, 0, 0,
        0, 0, 0, 0, 0, 151, 0, 37, 1, 0, 7, 3, 0, 0, 37, 0, 9, 0]> : tensor<156xi8>} {
// CHECK-LABEL: func.func @start
// PROVEN-LABEL: func.func @start
func.func @start() -> i16 {
  %one = arith.constant 1 : i16
  %five = arith.constant 5 : i16
  %seven = arith.constant 7 : i16
  // CHECK: z.prop{{.*}}z.out = [#z.numbers<2>]}
  // PROVEN: z.prop{{.*}}{z.in = [#z.numbers<1>, #z.numbers<7>]}
  %0 = z.prop %one[%seven]
  // CHECK: z.propaddr{{.*}}z.out = [#z.numbers<0>]}
  %1 = z.propaddr %one[%seven]
  // CHECK: z.prop{{.*}}z.out = [#z.numbers<256>]}
  %2 = z.prop %one[%five]
  return %2 : i16
}
}

// -----

// Writes to the bytes of properties. One that is a byte has the low byte.
// CHECK: module attributes {z.assumes = ["LEGAL", "TABLES"],
module attributes {z.version = 3 : i32, z.entry = @start,
    z.bytes = dense<[
        3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 64, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 144, 0, 0, 0,
        0, 0, 0, 0, 0, 151, 0, 7, 3, 37, 1, 0, 0, 0, 37, 0, 9, 0]> : tensor<156xi8>} {
// CHECK-LABEL: func.func @start
// PROVEN-LABEL: func.func @start
func.func @start() -> i16 {
  %zero = arith.constant 0 : i16
  %one = arith.constant 1 : i16
  %two = arith.constant 2 : i16
  %five = arith.constant 5 : i16
  %seven = arith.constant 7 : i16
  %value = arith.constant 1000 : i16
  %any = z.random %two
  %at = z.propaddr %any[%five]
  z.storew %value, %at[%zero]
  // CHECK: z.prop{{.*}}z.out = [#z.numbers<9, 256, 1000>]}
  %0 = z.prop %any[%five]
  z.setprop %one[%seven], %value
  // CHECK: z.prop{{.*}}z.out = [#z.numbers<3, 232>]}
  %1 = z.prop %one[%seven]
  return %0 : i16
}
}

// -----

// A byte of a word is written, and a byte after the property.
module attributes {z.version = 3 : i32, z.entry = @start,
    z.bytes = dense<[
        3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 64, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 144, 0, 0, 0,
        0, 0, 0, 0, 0, 151, 0, 7, 3, 37, 1, 0, 0, 0, 37, 0, 9, 0]> : tensor<156xi8>} {
// CHECK-LABEL: func.func @start
// PROVEN-LABEL: func.func @start
func.func @start() -> i16 {
  %zero = arith.constant 0 : i16
  %one = arith.constant 1 : i16
  %five = arith.constant 5 : i16
  %seven = arith.constant 7 : i16
  %low = arith.constant 149 : i16
  z.storeb %five, %low[%zero]
  // CHECK: z.prop{{.*}}{z.assumes = ["TABLES"], z.in = [#z.numbers<1>, #z.numbers<5>]}
  %0 = z.prop %one[%five]
  // CHECK: z.prop{{.*}}z.out = [#z.numbers<3>]}
  %1 = z.prop %one[%seven]
  return %0 : i16
}
}

// -----

// The size byte of a property is written, so nothing is known of any.
// CHECK: module attributes {z.assumes = ["LEGAL"],
module attributes {z.version = 3 : i32, z.entry = @start,
    z.bytes = dense<[
        3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 64, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 144, 0, 0, 0,
        0, 0, 0, 0, 0, 151, 0, 7, 3, 37, 1, 0, 0, 0, 37, 0, 9, 0]> : tensor<156xi8>} {
// CHECK-LABEL: func.func @start
// PROVEN-LABEL: func.func @start
func.func @start() -> i16 {
  %one = arith.constant 1 : i16
  %seven = arith.constant 7 : i16
  %size = arith.constant 144 : i16
  z.storeb %seven, %size[%one]
  // CHECK: z.prop{{.*}}{z.in = [#z.numbers<1>, #z.numbers<7>]}
  %0 = z.prop %one[%seven]
  // CHECK: z.propaddr{{.*}}{z.in = [#z.numbers<1>, #z.numbers<7>]}
  %1 = z.propaddr %one[%seven]
  return %0 : i16
}
}

// -----

// A write that can go too far, where only the address of a property is used.
// CHECK: module attributes {z.assumes = ["LEGAL", "BOUNDS", "TABLES"],
module attributes {z.version = 3 : i32, z.entry = @start,
    z.bytes = dense<[
        3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 64, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 144, 0, 0, 0,
        0, 0, 0, 0, 0, 151, 0, 7, 3, 37, 1, 0, 0, 0, 37, 0, 9, 0]> : tensor<156xi8>} {
// CHECK-LABEL: func.func @start
// PROVEN-LABEL: func.func @start
func.func @start() -> i16 {
  %one = arith.constant 1 : i16
  %seven = arith.constant 7 : i16
  %base = arith.constant 128 : i16
  %many = arith.constant 20 : i16
  %index = z.random %many
  // CHECK: z.storeb{{.*}}z.assumes = ["BOUNDS"]
  z.storeb %one, %base[%index]
  // CHECK: z.propaddr{{.*}}z.out = [#z.numbers<146>]}
  %0 = z.propaddr %one[%seven]
  return %0 : i16
}
}

// -----

// A property that is stepped has no end. The time does not depend on that.
module attributes {z.version = 3 : i32, z.entry = @start,
    z.bytes = dense<[
        3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 64, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 144, 0, 0, 0,
        0, 0, 0, 0, 0, 151, 0, 7, 3, 37, 1, 0, 0, 0, 37, 0, 9, 0]> : tensor<156xi8>} {
// CHECK-LABEL: func.func @start
// PROVEN-LABEL: func.func @start
func.func @start() -> i16 {
  %one = arith.constant 1 : i16
  %five = arith.constant 5 : i16
  cf.br ^step
^step:
  // CHECK: z.prop{{.*}}{z.assumes = ["TABLES"], z.in = [#z.numbers<1>, #z.numbers<5>]}
  %0 = z.prop %one[%five]
  %1 = arith.addi %0, %one : i16
  z.setprop %one[%five], %1
  cf.br ^step
}
}

// -----

// Bases that nothing bounds. What counts is the address that they start from. One
// that starts from a global can write to it, but to no other.
// CHECK: module attributes {z.assumes = ["LEGAL", "BOUNDS", "NAMED"],
// PROVEN: module attributes {z.assumes = ["LEGAL"],
module attributes {z.version = 3 : i32, z.entry = @start,
    z.bytes = dense<[3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0]> : tensor<14xi8>} {
// CHECK-LABEL: func.func @start
// PROVEN-LABEL: func.func @start
func.func @start() -> i16 {
  %zero = arith.constant 0 : i16
  %six = arith.constant 6 : i16
  %table = arith.constant 1000 : i16
  %global = arith.constant 256 : i16
  z.set 16, %six
  z.set 17, %six
  %head = arith.constant 12 : i16
  %any = z.loadw %head[%head]
  %offset = arith.muli %any, %six : i16
  %field = arith.addi %offset, %table : i16
  // CHECK: z.storew{{.*}}z.assumes = ["BOUNDS"]
  z.storew %zero, %field[%zero]
  // CHECK: z.storew{{.*}}z.assumes = ["NAMED"]
  z.storew %zero, %any[%zero]
  // CHECK: z.storew{{.*}}z.assumes = ["NAMED"]
  z.storew %zero, %offset[%zero]
  // CHECK: z.get 16{{.*}}{z.out = [#z.numbers<6>]}
  // PROVEN: z.get 16{{[^{]*$}}
  %0 = z.get 16
  %test = arith.cmpi eq, %any, %zero : i16
  %other = arith.addi %global, %offset : i16
  cf.cond_br %test, ^store(%field : i16), ^store(%other : i16)
^store(%base: i16):
  // One of the addresses is that of a global.
  // CHECK: z.storew{{.*}}{z.apart = [unit, #z.numbers<256, 1000>, unit], z.assumes = ["BOUNDS"]
  z.storew %zero, %base[%zero]
  // CHECK: z.get 16{{[^{]*$}}
  %1 = z.get 16
  // CHECK: z.get 17{{.*}}{z.out = [#z.numbers<6>]}
  // PROVEN: z.get 17{{[^{]*$}}
  %2 = z.get 17
  return %1 : i16
}
}

// -----

// What a table has in the file and what is written to it, as words and as bytes.
// CHECK: module attributes {z.assumes = ["LEGAL"],
// PROVEN: module attributes {z.assumes = ["LEGAL"],
module attributes {z.version = 3 : i32, z.entry = @start,
    z.bytes = dense<[
        3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 2, 0,
        3, 9, 200]> : tensor<72xi8>} {
// CHECK-LABEL: func.func @start
// PROVEN-LABEL: func.func @start
func.func @start() -> i16 {
  %zero = arith.constant 0 : i16
  %one = arith.constant 1 : i16
  %two = arith.constant 2 : i16
  %three = arith.constant 3 : i16
  %six = arith.constant 6 : i16
  %table = arith.constant 64 : i16
  %value = arith.constant 500 : i16
  // CHECK: z.loadw{{.*}}{z.from = [#z.numbers<64>, unit], z.in = [#z.numbers<64>, #z.numbers<0>], z.out = [#z.numbers<1>], z.start_address = 64 : i32}
  // PROVEN: z.loadw{{.*}}z.out = [#z.numbers<1>], z.start_address = 64 : i32}
  %0 = z.loadw %table[%zero]
  z.storew %value, %table[%one]
  // CHECK: z.loadw{{.*}}z.out = [#z.numbers<500>], z.start_address = 66 : i32}
  // PROVEN: z.loadw{{.*}}z.out = [#z.numbers<500>], z.start_address = 66 : i32}
  %1 = z.loadw %table[%one]
  %any = z.random %three
  %index = arith.subi %any, %one : i16
  // CHECK: z.loadw{{.*}}z.out = [#z.numbers<1, 2, 3, 500>]}
  %2 = z.loadw %table[%index]
  // The high byte of a word that is written, and the low one.
  // CHECK: z.loadb{{.*}}z.out = [#z.numbers<0, 1>]}
  %3 = z.loadb %table[%two]
  // CHECK: z.loadb{{.*}}z.out = [#z.numbers<2, 244>]}
  %4 = z.loadb %table[%three]
  z.storeb %value, %table[%six]
  // CHECK: z.loadb{{.*}}z.out = [#z.numbers<244>]}
  %5 = z.loadb %table[%six]
  // A word of which one byte is written.
  // CHECK: z.loadw{{.*}}{z.in = [#z.numbers<64>, #z.numbers<3>]}
  %6 = z.loadw %table[%three]
  %four = arith.constant 4 : i16
  %nine = arith.constant 9 : i16
  z.storeb %value, %table[%nine]
  // CHECK: z.loadw{{.*}}{z.in = [#z.numbers<64>, #z.numbers<4>]}
  %7 = z.loadw %table[%four]
  return %0 : i16
}
}

// -----

// A write that can go anywhere stays in the tables of the address that it starts
// from. The byte at 66 is read through two of them.
// CHECK: module attributes {z.assumes = ["LEGAL", "BOUNDS", "NAMED"],
// PROVEN: module attributes {z.assumes = ["LEGAL"],
module attributes {z.version = 3 : i32, z.entry = @start,
    z.bytes = dense<[
        3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 2, 0,
        3, 9, 200]> : tensor<72xi8>} {
// CHECK-LABEL: func.func @start
// PROVEN-LABEL: func.func @start
func.func @start() -> i16 {
  %zero = arith.constant 0 : i16
  %one = arith.constant 1 : i16
  %head = arith.constant 12 : i16
  %table = arith.constant 64 : i16
  %inner = arith.constant 66 : i16
  %other = arith.constant 68 : i16
  %last = arith.constant 70 : i16
  %a = z.loadw %head[%head]
  // CHECK: z.storew{{.*}}{z.apart = [unit, #z.numbers<64>, unit], z.assumes = ["BOUNDS"]
  // PROVEN: z.storew{{.*}}{z.in = [#z.numbers<1>, #z.numbers<64>, unit]}
  z.storew %one, %table[%a]
  %two = arith.constant 2 : i16
  %any = z.random %two
  %index = arith.subi %any, %one : i16
  // CHECK: z.loadw{{.*}}{z.from = [#z.numbers<64>, unit], z.in = [#z.numbers<64>, #z.numbers<0, 1>], z.out = [#z.numbers<1, 2>]}
  %0 = z.loadw %table[%index]
  // CHECK: z.loadb{{.*}}{z.from = [#z.numbers<66>, unit], z.in = [#z.numbers<66>, #z.numbers<0>], z.out = [#z.numbers<0>]}
  %1 = z.loadb %inner[%zero]
  // CHECK: z.loadw{{.*}}{z.from = [#z.numbers<68>, unit], z.in = [#z.numbers<68>, #z.numbers<0>], z.out = [#z.numbers<3>]}
  // PROVEN: z.loadw{{.*}}{z.in = [#z.numbers<68>, #z.numbers<0>]}
  %2 = z.loadw %other[%zero]
  %test = arith.cmpi eq, %a, %zero : i16
  cf.cond_br %test, ^both(%table : i16), ^both(%other : i16)
^both(%base: i16):
  // One base for two tables. Each is still apart from the other.
  // CHECK: z.loadw{{.*}}{z.from = [#z.numbers<64, 68>, unit], z.in = [#z.numbers<64, 68>, #z.numbers<0>], z.out = [#z.numbers<1, 3>]}
  %3 = z.loadw %base[%zero]
  // CHECK: z.loadw{{.*}}z.out = [#z.numbers<2504>]}
  %4 = z.loadw %last[%zero]
  // CHECK: z.storew{{.*}}{z.apart = [unit, #z.range<-32768 to 32767 by 1>, unit], z.assumes = ["NAMED"]
  z.storew %one, %a[%zero]
  return %2 : i16
}
}

// -----

// Globals as parts of a table. Only the first has its number in the text.
// CHECK: module attributes {z.assumes = ["LEGAL"],
// PROVEN: module attributes {z.assumes = ["LEGAL"],
module attributes {z.version = 3 : i32, z.entry = @start,
    z.bytes = dense<[
        3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0]> : tensor<72xi8>} {
// CHECK-LABEL: func.func @start
// PROVEN-LABEL: func.func @start
func.func @start() -> i16 {
  %zero = arith.constant 0 : i16
  %one = arith.constant 1 : i16
  %two = arith.constant 2 : i16
  %seven = arith.constant 7 : i16
  %globals = arith.constant 256 : i16
  z.set 16, %seven
  z.storew %seven, %globals[%one]
  // CHECK: z.loadw{{.*}}{z.in = [#z.numbers<256>, #z.numbers<1>], z.out = [#z.numbers<7>]}
  %0 = z.loadw %globals[%one]
  // CHECK: z.loadw{{.*}}{z.in = [#z.numbers<256>, #z.numbers<0>]}
  %1 = z.loadw %globals[%zero]
  %index = z.random %two
  // CHECK: z.loadw{{.*}}{z.from = [#z.numbers<256>, unit], z.in = [#z.numbers<256>, #z.numbers<1, 2>], z.out = [#z.numbers<0, 7>]}
  %2 = z.loadw %globals[%index]
  %below = arith.subi %index, %one : i16
  // CHECK: z.loadw{{.*}}{z.in = [#z.numbers<256>, #z.numbers<0, 1>]}
  %3 = z.loadw %globals[%below]
  return %0 : i16
}
}

// -----

// The interpreter writes to the extension of the header.
// CHECK: module attributes {z.assumes = ["LEGAL"],
// PROVEN: module attributes {z.assumes = ["LEGAL"],
module attributes {z.version = 5 : i32, z.entry = @start,
    z.bytes = dense<[
        5, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 70, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 2, 0,
        3, 0, 3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 5]> : tensor<82xi8>} {
// CHECK-LABEL: func.func @start
// PROVEN-LABEL: func.func @start
func.func @start() -> i16 {
  %zero = arith.constant 0 : i16
  %one = arith.constant 1 : i16
  %seven = arith.constant 7 : i16
  %table = arith.constant 64 : i16
  %extension = arith.constant 70 : i16
  // CHECK: z.loadw{{.*}}z.out = [#z.numbers<1>], z.start_address = 64 : i32}
  %0 = z.loadw %table[%zero]
  // CHECK: z.loadw{{.*}}{z.in = [#z.numbers<70>, #z.numbers<1>]}
  %1 = z.loadw %extension[%one]
  // CHECK: z.loadw{{.*}}z.out = [#z.numbers<0>]}
  %2 = z.loadw %extension[%seven]
  return %0 : i16
}
}

// -----

// Properties, a part of one and an attribute byte, all by their addresses. The last
// two bytes are in no property.
// CHECK: module attributes {z.assumes = ["LEGAL", "TABLES"],
// PROVEN: module attributes {z.assumes = ["LEGAL"],
module attributes {z.version = 3 : i32, z.entry = @start,
    z.bytes = dense<[
        3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 64, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 144, 0, 0, 0,
        0, 0, 0, 0, 0, 151, 0, 7, 3, 37, 1, 0, 0, 0, 37, 0, 9, 0]> : tensor<156xi8>} {
// CHECK-LABEL: func.func @start
// PROVEN-LABEL: func.func @start
func.func @start() -> i16 {
  %zero = arith.constant 0 : i16
  %two = arith.constant 2 : i16
  %five = arith.constant 5 : i16
  %value = arith.constant 1000 : i16
  %entry = arith.constant 126 : i16
  %property = arith.constant 148 : i16
  %inside = arith.constant 149 : i16
  %free = arith.constant 200 : i16
  z.setprop %two[%five], %value
  // CHECK: z.loadw{{.*}}{z.assumes = ["TABLES"], z.from = [#z.numbers<148>, unit], z.in = [#z.numbers<148>, #z.numbers<0>], z.out = [#z.numbers<256, 1000>]}
  // PROVEN: z.loadw{{.*}}{z.in = [#z.numbers<148>, #z.numbers<0>]}
  %0 = z.loadw %property[%zero]
  // CHECK: z.loadb{{.*}}{z.in = [#z.numbers<149>, #z.numbers<0>], z.out = [#z.range<0 to 255 by 1>]}
  %1 = z.loadb %inside[%zero]
  // CHECK: z.loadb{{.*}}{z.in = [#z.numbers<126>, #z.numbers<0>], z.out = [#z.range<0 to 255 by 1>]}
  %2 = z.loadb %entry[%zero]
  // CHECK: z.loadw{{.*}}z.out = [#z.numbers<0>]}
  %3 = z.loadw %free[%zero]
  return %0 : i16
}
}

// -----

// The size byte of a property is written, so z.setprop can write anywhere.
// CHECK: module attributes {z.assumes = ["LEGAL", "TABLES"],
// PROVEN: module attributes {z.assumes = ["LEGAL"],
module attributes {z.version = 3 : i32, z.entry = @start,
    z.bytes = dense<[
        3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 64, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 144, 0, 0, 0,
        0, 0, 0, 0, 0, 151, 0, 7, 3, 37, 1, 0, 0, 0, 37, 0, 9, 0]> : tensor<156xi8>} {
// CHECK-LABEL: func.func @start
// PROVEN-LABEL: func.func @start
func.func @start() -> i16 {
  %zero = arith.constant 0 : i16
  %one = arith.constant 1 : i16
  %five = arith.constant 5 : i16
  %size = arith.constant 147 : i16
  %free = arith.constant 200 : i16
  z.storeb %five, %size[%zero]
  // CHECK: z.loadw{{.*}}{z.in = [#z.numbers<200>, #z.numbers<0>]}
  %0 = z.loadw %free[%zero]
  z.setprop %one[%five], %one
  return %0 : i16
}
}

// -----

// Without objects in the file an attribute can be anywhere.
// CHECK: module attributes {z.assumes = ["LEGAL", "TABLES"],
// PROVEN: module attributes {z.assumes = ["LEGAL"],
module attributes {z.version = 3 : i32, z.entry = @start,
    z.bytes = dense<[
        3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 2, 0,
        3, 9, 200]> : tensor<72xi8>} {
// CHECK-LABEL: func.func @start
// PROVEN-LABEL: func.func @start
func.func @start() -> i16 {
  %zero = arith.constant 0 : i16
  %one = arith.constant 1 : i16
  %table = arith.constant 64 : i16
  // CHECK: z.loadw{{.*}}{z.in = [#z.numbers<64>, #z.numbers<0>], z.start_address = 64 : i32}
  %0 = z.loadw %table[%zero]
  z.setattr %one[%one], true
  return %0 : i16
}
}

// -----

// A single letter, a terminator and one token record.
// CHECK: module attributes {z.assumes = ["LEGAL"],
// PROVEN: module attributes {z.assumes = ["LEGAL"],
module attributes {z.version = 3 : i32, z.entry = @start,
    z.bytes = dense<[
        3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 2, 0, 0, 0, 7,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 8]> : tensor<91xi8>} {
// CHECK-LABEL: func.func @start
// PROVEN-LABEL: func.func @start
func.func @start() -> i16 {
  %zero = arith.constant 0 : i16
  %one = arith.constant 1 : i16
  %three = arith.constant 3 : i16
  %four = arith.constant 4 : i16
  %five = arith.constant 5 : i16
  %six = arith.constant 6 : i16
  %text = arith.constant 64 : i16
  %words = arith.constant 84 : i16
  %false = arith.constant false
  // CHECK: z.line{{.*}}{z.from = [#z.numbers<64>, #z.numbers<84>, unit, unit]
  %key, %late = z.line %text, %words, %zero, %false
  // CHECK: z.loadb{{.*}}{z.in = [#z.numbers<64>, #z.numbers<3>], z.out = [#z.range<0 to 255 by 1>]}
  %0 = z.loadb %text[%three]
  // CHECK: z.loadb{{.*}}z.out = [#z.numbers<7>]}
  // PROVEN: z.loadb{{.*}}z.out = [#z.numbers<7>]}
  %1 = z.loadb %text[%four]
  // CHECK: z.loadb{{.*}}z.out = [#z.numbers<0, 1>]}
  %2 = z.loadb %words[%five]
  // CHECK: z.loadb{{.*}}z.out = [#z.numbers<8>]}
  %3 = z.loadb %words[%six]
  return %1 : i16
}
}

// -----

// The size of the buffer is written, so the line is assumed to stay in its table.
// CHECK: module attributes {z.assumes = ["LEGAL", "BOUNDS"],
// PROVEN: module attributes {z.assumes = ["LEGAL"],
module attributes {z.version = 3 : i32, z.entry = @start,
    z.bytes = dense<[
        3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 2, 0, 0, 0, 7,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 8]> : tensor<91xi8>} {
// CHECK-LABEL: func.func @start
// PROVEN-LABEL: func.func @start
func.func @start() -> i16 {
  %zero = arith.constant 0 : i16
  %head = arith.constant 12 : i16
  %text = arith.constant 64 : i16
  %other = arith.constant 68 : i16
  %false = arith.constant false
  %a = z.loadw %head[%head]
  z.storeb %a, %text[%zero]
  // CHECK: z.line{{.*}}{z.apart = [#z.numbers<64>, unit, unit, unit], z.assumes = ["BOUNDS"]
  %key, %late = z.line %text, %zero, %zero, %false
  // CHECK: z.loadb{{.*}}z.out = [#z.numbers<7>]}
  // PROVEN: z.loadb{{.*}}{z.in = [#z.numbers<68>, #z.numbers<0>], z.out = [#z.range<0 to 255 by 1>]}
  %0 = z.loadb %other[%zero]
  return %0 : i16
}
}

// -----

// An index that grows without an end is no range that a write goes to on its way
// there. So the other table is apart.
// CHECK: module attributes {z.assumes = ["LEGAL", "BOUNDS"],
// PROVEN: module attributes {z.assumes = ["LEGAL"],
module attributes {z.version = 3 : i32, z.entry = @start,
    z.bytes = dense<[
        3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 2, 0, 0, 0, 7,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 8]> : tensor<91xi8>} {
// CHECK-LABEL: func.func @start
// PROVEN-LABEL: func.func @start
func.func @start() -> i16 {
  %zero = arith.constant 0 : i16
  %one = arith.constant 1 : i16
  %last = arith.constant 100 : i16
  %table = arith.constant 64 : i16
  %other = arith.constant 84 : i16
  cf.br ^step(%zero : i16)
^step(%n: i16):
  // CHECK: z.storeb{{.*}}{z.apart = [unit, #z.numbers<64>, unit], z.assumes = ["BOUNDS"]
  z.storeb %zero, %table[%n]
  %next = arith.addi %n, %one : i16
  // CHECK: z.loadb{{.*}}z.out = [#z.numbers<1>], z.start_address = 84 : i32}
  %0 = z.loadb %other[%zero]
  %test = arith.cmpi eq, %0, %last : i16
  %1 = arith.cmpi sgt, %next, %last : i16
  cf.cond_br %test, ^end, ^step(%next : i16)
^end:
  return %0 : i16
}
}

// -----

// Every other word is written, and the words between them are not.
// CHECK: module attributes {z.assumes = ["LEGAL"],
// PROVEN: module attributes {z.assumes = ["LEGAL"],
module attributes {z.version = 3 : i32, z.entry = @start,
    z.bytes = dense<[
        3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 2, 2, 3,
        3, 4, 4, 5, 5]> : tensor<74xi8>} {
// CHECK-LABEL: func.func @start
// PROVEN-LABEL: func.func @start
func.func @start() -> i16 {
  %zero = arith.constant 0 : i16
  %one = arith.constant 1 : i16
  %two = arith.constant 2 : i16
  %seven = arith.constant 7 : i16
  %forty = arith.constant 40 : i16
  %table = arith.constant 64 : i16
  %n = z.random %forty
  %even = arith.muli %n, %two : i16
  %odd = arith.addi %even, %one : i16
  z.storew %seven, %table[%even]
  // CHECK: z.loadw{{.*}}z.out = [#z.numbers<7>]}
  %0 = z.loadw %table[%even]
  // CHECK: z.loadw{{.*}}z.out = [#z.numbers<0, 1028>]}
  %1 = z.loadw %table[%odd]
  return %0 : i16
}
}

// -----

// A counter in a table. The test limits it, as in a global.
// CHECK: module attributes {z.assumes = ["LEGAL"],
// PROVEN: module attributes {z.assumes = ["LEGAL"],
module attributes {z.version = 3 : i32, z.entry = @start,
    z.bytes = dense<[
        3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]> : tensor<68xi8>} {
// CHECK-LABEL: func.func @start
// PROVEN-LABEL: func.func @start
func.func @start() -> i16 {
  %zero = arith.constant 0 : i16
  %one = arith.constant 1 : i16
  %last = arith.constant 1000 : i16
  %table = arith.constant 64 : i16
  z.storew %zero, %table[%zero]
  cf.br ^step
^step:
  // CHECK: z.loadw{{.*}}z.out = [#z.range<0 to 1000 by 1>], z.start_address = 64 : i32}
  %0 = z.loadw %table[%zero]
  %test = arith.cmpi slt, %0, %last : i16
  cf.cond_br %test, ^more, ^end
^more:
  %1 = arith.addi %0, %one : i16
  z.storew %1, %table[%zero]
  cf.br ^step
^end:
  // CHECK: return{{.*}}{z.in = [#z.numbers<1000>]}
  return %0 : i16
}
}

// -----

// What is printed goes to a table that is known, and to no other.
// CHECK: module attributes {z.assumes = ["LEGAL", "BOUNDS"],
// PROVEN: module attributes {z.assumes = ["LEGAL"],
module attributes {z.version = 3 : i32, z.entry = @start,
    z.bytes = dense<[
        3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 2, 0,
        3, 9, 200]> : tensor<72xi8>} {
// CHECK-LABEL: func.func @start
// PROVEN-LABEL: func.func @start
func.func @start() -> i16 {
  %zero = arith.constant 0 : i16
  %three = arith.constant 3 : i16
  %table = arith.constant 64 : i16
  %other = arith.constant 68 : i16
  // CHECK: z.sys{{.*}}{z.apart = [unit, #z.numbers<64>], z.assumes = ["BOUNDS"]
  z.sys "output_stream"(%three, %table) reads writes
  z.print num(%three)
  // CHECK: z.loadw{{.*}}{z.in = [#z.numbers<64>, #z.numbers<0>]}
  %0 = z.loadw %table[%zero]
  // CHECK: z.loadw{{.*}}z.out = [#z.numbers<3>]}
  // PROVEN: z.loadw{{.*}}{z.in = [#z.numbers<64>, #z.numbers<0>]}
  // PROVEN: z.loadw{{.*}}{z.in = [#z.numbers<68>, #z.numbers<0>]}
  %1 = z.loadw %other[%zero]
  return %1 : i16
}
}

// -----

// Nothing is printed, but the length of that is written.
// CHECK: module attributes {z.assumes = ["LEGAL", "BOUNDS"],
// PROVEN: module attributes {z.assumes = ["LEGAL"],
module attributes {z.version = 3 : i32, z.entry = @start,
    z.bytes = dense<[
        3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 2, 0,
        3, 9, 200]> : tensor<72xi8>} {
// CHECK-LABEL: func.func @start
// PROVEN-LABEL: func.func @start
func.func @start() -> i16 {
  %zero = arith.constant 0 : i16
  %three = arith.constant 3 : i16
  %end = arith.constant -3 : i16
  %table = arith.constant 64 : i16
  %other = arith.constant 68 : i16
  z.sys "output_stream"(%three, %table) reads writes
  z.sys "output_stream"(%end) reads writes
  // CHECK: z.loadw{{.*}}z.out = [#z.numbers<3>]}
  // PROVEN: z.loadw{{.*}}{z.in = [#z.numbers<68>, #z.numbers<0>]}
  %0 = z.loadw %other[%zero]
  return %0 : i16
}
}

// -----

// An attribute of any object. Without TABLES it can be anywhere.
// CHECK: module attributes {z.assumes = ["LEGAL", "TABLES"],
// PROVEN: module attributes {z.assumes = ["LEGAL"],
module attributes {z.version = 3 : i32, z.entry = @start,
    z.bytes = dense<[
        3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 64, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 144, 0, 0, 0,
        0, 0, 0, 0, 0, 151, 0, 7, 3, 37, 1, 0, 0, 0, 37, 0, 9, 0]> : tensor<156xi8>} {
// CHECK-LABEL: func.func @start
// PROVEN-LABEL: func.func @start
func.func @start() -> i16 {
  %zero = arith.constant 0 : i16
  %one = arith.constant 1 : i16
  %free = arith.constant 200 : i16
  // CHECK: z.loadw{{.*}}z.out = [#z.numbers<0>]}
  // PROVEN: z.loadw{{.*}}{z.in = [#z.numbers<200>, #z.numbers<0>]}
  %0 = z.loadw %free[%zero]
  z.setattr %one[%one], true
  return %0 : i16
}
}

// -----

// A write that starts from the data of a property can go to that property, and is
// assumed to go to no other.
// CHECK: module attributes {z.assumes = ["LEGAL", "BOUNDS", "TABLES"],
// PROVEN: module attributes {z.assumes = ["LEGAL"],
module attributes {z.version = 3 : i32, z.entry = @start,
    z.bytes = dense<[
        3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 64, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 144, 0, 0, 0,
        0, 0, 0, 0, 0, 151, 0, 7, 3, 37, 1, 0, 0, 0, 37, 0, 9, 0]> : tensor<156xi8>} {
// CHECK-LABEL: func.func @start
// PROVEN-LABEL: func.func @start
func.func @start() -> i16 {
  %one = arith.constant 1 : i16
  %five = arith.constant 5 : i16
  %seven = arith.constant 7 : i16
  %head = arith.constant 12 : i16
  %data = arith.constant 146 : i16
  %any = z.loadw %head[%head]
  // CHECK: z.storew{{.*}}{z.apart = [unit, #z.numbers<146>, unit], z.assumes = ["BOUNDS"]
  z.storew %one, %data[%any]
  // CHECK: z.prop{{.*}}{z.assumes = ["TABLES"], z.in = [#z.numbers<1>, #z.numbers<7>], z.out = [#z.range<0 to 255 by 1>]}
  %0 = z.prop %one[%seven]
  // CHECK: z.prop{{.*}}z.out = [#z.numbers<256>]}
  // PROVEN: z.prop{{.*}}{z.in = [#z.numbers<1>, #z.numbers<5>]}
  %1 = z.prop %one[%five]
  return %1 : i16
}
}

// -----

// A write near a global on its way to an index without an end.
// CHECK: module attributes {z.assumes = ["LEGAL", "BOUNDS"],
// PROVEN: module attributes {z.assumes = ["LEGAL"],
module attributes {z.version = 3 : i32, z.entry = @start,
    z.bytes = dense<[
        3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 2, 0, 0, 0, 7,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 8]> : tensor<91xi8>} {
// CHECK-LABEL: func.func @start
// PROVEN-LABEL: func.func @start
func.func @start() -> i16 {
  %zero = arith.constant 0 : i16
  %one = arith.constant 1 : i16
  %last = arith.constant 100 : i16
  %table = arith.constant 250 : i16
  z.set 16, %one
  cf.br ^step(%zero : i16)
^step(%n: i16):
  // CHECK: z.storeb{{.*}}{z.apart = [unit, #z.numbers<250>, unit], z.assumes = ["BOUNDS"]
  z.storeb %zero, %table[%n]
  %next = arith.addi %n, %one : i16
  // CHECK: z.get 16{{.*}}{z.out = [#z.numbers<1>]}
  // PROVEN: z.get 16{{[^{]*$}}
  %0 = z.get 16
  %test = arith.cmpi eq, %0, %last : i16
  %1 = arith.cmpi sgt, %next, %last : i16
  cf.cond_br %test, ^end, ^step(%next : i16)
^end:
  return %0 : i16
}
}

// -----

// Variables by a number that is not known. One with a range says which.
// CHECK: module attributes {z.assumes = ["LEGAL", "NAMED"],
// PROVEN: module attributes {z.assumes = ["LEGAL"],
module attributes {z.version = 3 : i32, z.entry = @start,
    z.bytes = dense<[3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0]> : tensor<14xi8>} {
// CHECK-LABEL: func.func @start
// PROVEN-LABEL: func.func @start
func.func @start() -> i16 {
  %zero = arith.constant 0 : i16
  %six = arith.constant 6 : i16
  %mask = arith.constant 31 : i16
  %head = arith.constant 12 : i16
  z.set 16, %six
  z.set 40, %six
  %any = z.loadw %head[%head]
  %some = arith.andi %any, %mask : i16
  // CHECK: z.setvar{{.*}}{z.in = [#z.range<0 to 31 by 1>, #z.numbers<0>]}
  z.setvar %some, %zero
  // CHECK: z.get 16{{.*}}{z.out = [#z.numbers<0, 6>]}
  // PROVEN: z.get 16{{.*}}{z.out = [#z.numbers<0, 6>]}
  %0 = z.get 16
  // CHECK: z.get 40{{.*}}{z.out = [#z.numbers<6>]}
  // PROVEN: z.get 40{{.*}}{z.out = [#z.numbers<6>]}
  %1 = z.get 40
  // CHECK: z.setvar{{.*}}{z.assumes = ["NAMED"]
  // PROVEN: z.setvar{{[^{]*$}}
  z.setvar %any, %any
  // CHECK: z.get 40{{.*}}{z.out = [#z.numbers<6>]}
  // PROVEN: z.get 40{{[^{]*$}}
  %2 = z.get 40
  return %2 : i16
}
}

// -----

// A copy of a size that is not known stays in its table.
// CHECK: module attributes {z.assumes = ["LEGAL", "BOUNDS"],
// PROVEN: module attributes {z.assumes = ["LEGAL"],
module attributes {z.version = 3 : i32, z.entry = @start,
    z.bytes = dense<[
        3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 2, 0, 0, 0, 7,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 8]> : tensor<91xi8>} {
// CHECK-LABEL: func.func @start
// PROVEN-LABEL: func.func @start
func.func @start() -> i16 {
  %zero = arith.constant 0 : i16
  %head = arith.constant 12 : i16
  %table = arith.constant 64 : i16
  %to = arith.constant 72 : i16
  %other = arith.constant 84 : i16
  %a = z.loadw %head[%head]
  // CHECK: z.copy{{.*}}{z.apart = [unit, #z.numbers<72>, unit], z.assumes = ["BOUNDS"]
  z.copy %table, %to, %a
  // CHECK: z.loadb{{.*}}z.out = [#z.numbers<1>]}
  // PROVEN: z.loadb{{.*}}{z.in = [#z.numbers<84>, #z.numbers<0>], z.out = [#z.range<0 to 255 by 1>]}
  %0 = z.loadb %other[%zero]
  // CHECK: z.loadb{{.*}}{z.in = [#z.numbers<72>, #z.numbers<0>], z.out = [#z.range<0 to 255 by 1>]}
  %1 = z.loadb %to[%zero]
  return %0 : i16
}
}

// -----

// A copy writes what its source can hold, and a clear writes 0. Both keep words
// whole if they have a whole number of them. A copy forwards can part them.
// CHECK: module attributes
// PROVEN: module attributes
module attributes {z.version = 3 : i32, z.entry = @start,
    z.dynamic_end = 136 : i32, z.static_end = 136 : i32,
    z.bytes = dense<[
        3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 120, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 2, 3, 4, 0, 0, 0,
        0, 0, 9, 0, 9, 0, 0, 0, 0, 7, 7, 7, 7, 0, 0, 0, 0, 0, 5, 0, 5, 0, 0, 0,
        0, 1, 2, 3, 4, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 6, 6, 0, 0, 0, 0, 0,
        0, 0, 11, 0, 12, 0, 13, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]> : tensor<136xi8>} {
// CHECK-LABEL: func.func @start
// PROVEN-LABEL: func.func @start
func.func @start() -> i16 {
  %zero = arith.constant 0 : i16
  %one = arith.constant 1 : i16
  %two = arith.constant 2 : i16
  %three = arith.constant 3 : i16
  %four = arith.constant 4 : i16
  %back = arith.constant -4 : i16
  %from = arith.constant 64 : i16
  %copied = arith.constant 72 : i16
  %odd = arith.constant 80 : i16
  %cleared = arith.constant 88 : i16
  %over = arith.constant 96 : i16
  %next = arith.constant 97 : i16
  %in = arith.constant 98 : i16
  %first = arith.constant 120 : i16
  %second = arith.constant 122 : i16
  %third = arith.constant 124 : i16
  z.copy %from, %copied, %four
  // CHECK: z.loadw{{.*}}z.out = [#z.numbers<9, 258, 772>]}
  %0 = z.loadw %copied[%one]
  // CHECK: z.loadb{{.*}}z.out = [#z.numbers<0, 1, 3>]}
  %1 = z.loadb %copied[%zero]
  // CHECK: z.loadb{{.*}}z.out = [#z.numbers<2, 4, 9>]}
  %2 = z.loadb %copied[%one]
  z.copy %odd, %zero, %three
  // CHECK: z.loadb{{.*}}z.out = [#z.numbers<0, 7>]}
  %3 = z.loadb %odd[%two]
  // CHECK: z.loadb{{.*}}z.out = [#z.numbers<7>]}
  %4 = z.loadb %odd[%three]
  // CHECK: z.loadw %{{[^ ]*}} {z.in = [#z.numbers<80>, #z.numbers<1>]}
  %5 = z.loadw %odd[%one]
  z.copy %cleared, %zero, %back
  // CHECK: z.loadw{{.*}}z.out = [#z.numbers<0, 5>]}
  %6 = z.loadw %cleared[%one]
  z.copy %over, %next, %back
  // CHECK: z.loadb{{.*}}z.out = [#z.numbers<1, 2, 3, 4>]}
  %7 = z.loadb %in[%zero]
  // CHECK: z.loadw %{{[^ ]*}} {z.in = [#z.numbers<98>, #z.numbers<0>]}
  %8 = z.loadw %in[%zero]
  z.copy %from, %first, %two
  // CHECK: z.get 16 {{{.*}}z.out = [#z.numbers<258>]}
  %9 = z.get 16
  %any = z.random %two
  %some = arith.subi %any, %one : i16
  %size = arith.muli %some, %two : i16
  z.copy %from, %second, %size
  // CHECK: z.get 17 {{{.*}}z.out = [#z.numbers<12, 258>]}
  %10 = z.get 17
  %to = arith.muli %some, %cleared : i16
  z.copy %third, %to, %two
  // CHECK: z.get 18 {{{.*}}z.out = [#z.numbers<0, 13>]}
  %11 = z.get 18
  return %zero : i16
}
}

// -----

// A few bytes from the address of a global on. Nothing is assumed of them.
// CHECK: module attributes {z.assumes = ["LEGAL"],
// PROVEN: module attributes {z.assumes = ["LEGAL"],
module attributes {z.version = 3 : i32, z.entry = @start,
    z.bytes = dense<[3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0]> : tensor<14xi8>} {
// CHECK-LABEL: func.func @start
// PROVEN-LABEL: func.func @start
func.func @start() -> i16 {
  %five = arith.constant 5 : i16
  %mask = arith.constant 31 : i16
  %head = arith.constant 12 : i16
  %global = arith.constant 256 : i16
  z.set 17, %five
  %any = z.loadw %head[%head]
  %index = arith.andi %any, %mask : i16
  // CHECK: z.storeb{{.*}}{z.in = [#z.numbers<5>, #z.numbers<256>, #z.range<0 to 31 by 1>]}
  z.storeb %five, %global[%index]
  %0 = z.get 16
  // CHECK: z.get 17{{[^{]*$}}
  // PROVEN: z.get 17{{[^{]*$}}
  %1 = z.get 17
  return %1 : i16
}
}

// -----

// Dispatches to more routines than a set has numbers of other kinds. Those to the
// same routines have the same facts, and one of numbers that are no routines is
// open.
// CHECK: module attributes {z.assumes = ["LEGAL", "REFERRED"],
// PROVEN: module attributes {z.assumes = ["LEGAL", "FOUND"],
module attributes {z.version = 3 : i32, z.entry = @start,
    z.dynamic_end = 64 : i32, z.static_end = 134 : i32,
    z.bytes = dense<[
        3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 3, 232, 3, 233,
        3, 234, 3, 235, 3, 236, 3, 237, 3, 238, 3, 239, 3, 240, 3, 241, 3,
        242, 3, 243, 3, 244, 3, 245, 3, 246, 3, 247, 3, 248, 0, 0, 11, 184,
        11, 191, 11, 212, 11, 247, 12, 40, 12, 103, 12, 180, 13, 15, 13, 120,
        13, 239, 14, 116, 15, 7, 15, 168, 16, 87, 17, 20, 17, 223, 18, 184]> : tensor<134xi8>} {
// CHECK-LABEL: func.func @start
// PROVEN-LABEL: func.func @start
func.func @start() -> i16 {
  %one = arith.constant 1 : i16
  %two = arith.constant 2 : i16
  %all = arith.constant 18 : i16
  %some = arith.constant 17 : i16
  %table = arith.constant 62 : i16
  %others = arith.constant 98 : i16
  %n = z.random %all
  // CHECK: z.loadw{{.*}}z.out = [#z.numbers<0, 1000, 1001, 1002, 1003, 1004, 1005, 1006, 1007, 1008, 1009, 1010, 1011, 1012, 1013, 1014, 1015, 1016>]}
  %0 = z.loadw %table[%n]
  // CHECK: z.dispatch{{.*}} [@r0, @r1, @r2, @r3, @r4, @r5, @r6, @r7, @r8, @r9, @r10, @r11, @r12, @r13, @r14, @r15, @r16] complete {z.in = [#z.numbers<0, 1000, 1001, 1002, 1003, 1004, 1005, 1006, 1007, 1008, 1009, 1010, 1011, 1012, 1013, 1014, 1015, 1016>, #z.numbers<1>], z.out = [#z.numbers<0, 1, 2, 9>]}
  %1 = z.dispatch %0(%one) []
  %m = z.random %all
  %2 = z.loadw %table[%m]
  // CHECK: z.dispatch{{.*}} complete {{{.*}}z.out = [#z.numbers<0, 1, 2, 9>]}
  %3 = z.dispatch %2(%two) []
  %k = z.random %two
  %4 = z.loadw %table[%k]
  // CHECK: z.dispatch{{.*}} [@r0, @r1] complete {{{.*}}z.out = [#z.numbers<1, 2>]}
  %5 = z.dispatch %4(%two) []
  %6 = arith.cmpi eq, %1, %3 : i16
  cf.cond_br %6, ^open, ^end
^open:
  %j = z.random %some
  %7 = z.loadw %others[%j]
  // CHECK: z.dispatch{{.*}} [] {z.assumes = ["REFERRED"]
  %8 = z.dispatch %7(%two) []
  return %8 : i16
^end:
  return %5 : i16
}
func.func @r0(%a: i16) -> i16 attributes {z.address = 2000 : i32} {
  return %a : i16
}
func.func @r1(%a: i16) -> i16 attributes {z.address = 2002 : i32} {
  return %a : i16
}
func.func @r2(%a: i16) -> i16 attributes {z.address = 2004 : i32} {
  return %a : i16
}
func.func @r3(%a: i16) -> i16 attributes {z.address = 2006 : i32} {
  return %a : i16
}
func.func @r4(%a: i16) -> i16 attributes {z.address = 2008 : i32} {
  return %a : i16
}
func.func @r5(%a: i16) -> i16 attributes {z.address = 2010 : i32} {
  return %a : i16
}
func.func @r6(%a: i16) -> i16 attributes {z.address = 2012 : i32} {
  return %a : i16
}
func.func @r7(%a: i16) -> i16 attributes {z.address = 2014 : i32} {
  return %a : i16
}
func.func @r8(%a: i16) -> i16 attributes {z.address = 2016 : i32} {
  return %a : i16
}
func.func @r9(%a: i16) -> i16 attributes {z.address = 2018 : i32} {
  return %a : i16
}
func.func @r10(%a: i16) -> i16 attributes {z.address = 2020 : i32} {
  return %a : i16
}
func.func @r11(%a: i16) -> i16 attributes {z.address = 2022 : i32} {
  return %a : i16
}
func.func @r12(%a: i16) -> i16 attributes {z.address = 2024 : i32} {
  return %a : i16
}
func.func @r13(%a: i16) -> i16 attributes {z.address = 2026 : i32} {
  return %a : i16
}
func.func @r14(%a: i16) -> i16 attributes {z.address = 2028 : i32} {
  return %a : i16
}
func.func @r15(%a: i16) -> i16 attributes {z.address = 2030 : i32} {
  return %a : i16
}
func.func @r16(%a: i16) -> i16 attributes {z.address = 2032 : i32} {
  %nine = arith.constant 9 : i16
  return %nine : i16
}
}

// -----

// A byte in a table grows with a sum of it, no further than a byte goes.
// CHECK: module attributes {z.assumes = ["LEGAL"],
// PROVEN: module attributes {z.assumes = ["LEGAL"],
module attributes {z.version = 3 : i32, z.entry = @start,
    z.bytes = dense<[3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0]> : tensor<14xi8>} {
// CHECK-LABEL: func.func @start
// PROVEN-LABEL: func.func @start
func.func @start() -> i16 {
  %zero = arith.constant 0 : i16
  %one = arith.constant 1 : i16
  %table = arith.constant 64 : i16
  cf.br ^step
^step:
  %0 = z.loadb %table[%zero]
  // CHECK: arith.addi{{.*}}z.out = [#z.range<1 to 256 by 1>]}
  // PROVEN: arith.addi{{.*}}z.out = [#z.range<1 to 256 by 1>]}
  %1 = arith.addi %0, %one : i16
  z.storeb %1, %table[%zero]
  %2 = arith.cmpi eq, %1, %zero : i16
  cf.cond_br %2, ^end, ^step
^end:
  return %1 : i16
}
}

// -----

// The data of a property of two objects, which has two words and one. An access
// stays in it.
// CHECK: module attributes {z.assumes = ["LEGAL", "TABLES", "BOUNDS"],
// PROVEN: module attributes {z.assumes = ["LEGAL"],
module attributes {z.version = 3 : i32, z.entry = @start,
    z.bytes = dense<[
        3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 64, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 144, 0, 0, 0,
        0, 0, 0, 0, 0, 151, 0, 101, 1, 2, 3, 4, 0, 0, 37, 0, 9, 0, 0, 40, 0,
        50]> : tensor<160xi8>} {
// CHECK-LABEL: func.func @start
// PROVEN-LABEL: func.func @start
func.func @start() -> i16 {
  %one = arith.constant 1 : i16
  %two = arith.constant 2 : i16
  %five = arith.constant 5 : i16
  %head = arith.constant 12 : i16
  %any = z.random %two
  %at = z.propaddr %any[%five]
  // CHECK: z.loadw{{.*}}{z.assumes = ["TABLES", "BOUNDS"], z.from = [#z.numbers<65541>, unit], {{.*}}z.out = [#z.numbers<772>]}
  // PROVEN: z.loadw{{.*}}, #z.numbers<1>]}
  %0 = z.loadw %at[%one]
  %index = z.loadw %head[%head]
  // CHECK: z.loadw{{.*}}z.in = [#z.numbers<146, 153>, unit], z.out = [#z.numbers<9, 258, 772>]}
  %1 = z.loadw %at[%index]
  // The data of the other object is at an odd distance, where no word is.
  %first = z.propaddr %one[%five]
  %inner = arith.addi %first, %two : i16
  // CHECK: z.loadw{{.*}}z.out = [#z.numbers<258, 772>]}
  %5 = z.loadw %inner[%index]
  %2 = arith.cmpi eq, %index, %one : i16
  cf.cond_br %2, ^short, ^end
^short:
  %3 = z.propaddr %two[%five]
  // CHECK: z.loadw{{.*}}z.from = [#z.numbers<65541>, unit], z.in = [#z.numbers<153>, #z.numbers<1>]}
  %4 = z.loadw %3[%one]
  // CHECK: return{{.*}}{z.never}
  return %4 : i16
^end:
  return %1 : i16
}
}

// -----

// A write there goes to all of the data and to nothing else.
// CHECK: module attributes {z.assumes = ["LEGAL", "TABLES", "BOUNDS"],
// PROVEN: module attributes {z.assumes = ["LEGAL"],
module attributes {z.version = 3 : i32, z.entry = @start,
    z.bytes = dense<[
        3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 64, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 144, 0, 0, 0,
        0, 0, 0, 0, 0, 151, 0, 101, 1, 2, 3, 4, 0, 0, 37, 0, 9, 0, 0, 40, 0,
        50]> : tensor<160xi8>} {
// CHECK-LABEL: func.func @start
// PROVEN-LABEL: func.func @start
func.func @start() -> i16 {
  %zero = arith.constant 0 : i16
  %one = arith.constant 1 : i16
  %two = arith.constant 2 : i16
  %five = arith.constant 5 : i16
  %seven = arith.constant 7 : i16
  %value = arith.constant 1000 : i16
  %table = arith.constant 156 : i16
  %head = arith.constant 12 : i16
  z.set 16, %seven
  %any = z.random %two
  %at = z.propaddr %any[%five]
  %index = z.loadw %head[%head]
  // CHECK: z.storew{{.*}}{z.apart = [unit, #z.numbers<65541>, unit], z.assumes = ["TABLES", "BOUNDS"]
  z.storew %value, %at[%index]
  // CHECK: z.loadw{{.*}}z.out = [#z.numbers<772, 1000>]}
  %0 = z.loadw %at[%one]
  // CHECK: z.prop{{.*}}z.out = [#z.numbers<258, 1000>]}
  %1 = z.prop %one[%five]
  // CHECK: z.loadw{{.*}}z.out = [#z.numbers<40>]}
  %2 = z.loadw %table[%zero]
  // CHECK: z.get{{.*}}z.out = [#z.numbers<7>]}
  %3 = z.get 16
  return %3 : i16
}
}

// -----

// Without a start that is known a write goes to each place of the data, and a
// value that is computed from two tables is in either.
// CHECK: module attributes {z.assumes = ["LEGAL", "TABLES", "BOUNDS"],
// PROVEN: module attributes {z.assumes = ["LEGAL"],
module attributes {z.version = 3 : i32, z.entry = @start,
    z.bytes = dense<[
        3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 64, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 144, 0, 0, 0,
        0, 0, 0, 0, 0, 151, 0, 101, 1, 2, 3, 4, 0, 0, 37, 0, 9, 0, 0, 40, 0,
        50]> : tensor<160xi8>} {
// CHECK-LABEL: func.func @start
// PROVEN-LABEL: func.func @start
func.func @start() -> i16 {
  %zero = arith.constant 0 : i16
  %one = arith.constant 1 : i16
  %two = arith.constant 2 : i16
  %five = arith.constant 5 : i16
  %value = arith.constant 1000 : i16
  %table = arith.constant 156 : i16
  %next = arith.constant 158 : i16
  %head = arith.constant 12 : i16
  %at = z.propaddr %one[%five]
  %index = z.loadw %head[%head]
  // A product is no address.
  %offset = arith.muli %index, %two : i16
  %moved = arith.addi %at, %offset : i16
  // CHECK: z.storew{{.*}}{z.apart = [unit, #z.numbers<65541>, unit], z.assumes = ["TABLES", "BOUNDS"]
  z.storew %value, %moved[%zero]
  // CHECK: z.loadw{{.*}}{z.assumes = ["TABLES"], z.from = [#z.numbers<65541>, unit], z.in = [#z.numbers<146>, #z.numbers<1>], z.out = [#z.numbers<772, 1000>]}
  %0 = z.loadw %at[%one]
  // CHECK: z.loadw{{.*}}z.out = [#z.numbers<40>]}
  %1 = z.loadw %table[%zero]
  %test = arith.cmpi eq, %index, %one : i16
  cf.cond_br %test, ^to(%next : i16), ^to(%at : i16)
^to(%base: i16):
  // CHECK: z.storew{{.*}}{z.apart = [unit, #z.numbers<158, 65541>, unit], z.assumes = ["BOUNDS"]
  z.storew %value, %base[%index]
  // CHECK: z.loadw{{.*}}z.out = [#z.numbers<40>]}
  %2 = z.loadw %table[%zero]
  // CHECK: z.loadw{{.*}}{z.from = [#z.numbers<158>, unit], z.in = [#z.numbers<158>, #z.numbers<0>], z.out = [#z.numbers<50, 1000>]}
  %3 = z.loadw %next[%zero]
  // CHECK: z.prop{{.*}}{z.assumes = ["TABLES"], z.in = [#z.numbers<2>, #z.numbers<5>], z.out = [#z.numbers<9>]}
  %4 = z.prop %two[%five]
  return %1 : i16
}
}

// -----

// A base that comes from the data of a property and from another table, without a
// start that is known. An address in the data is of the same table.
// CHECK: module attributes {z.assumes = ["LEGAL", "TABLES", "BOUNDS"],
// PROVEN: module attributes {z.assumes = ["LEGAL"],
module attributes {z.version = 3 : i32, z.entry = @start,
    z.bytes = dense<[
        3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 64, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 144, 0, 0, 0,
        0, 0, 0, 0, 0, 151, 0, 101, 1, 2, 3, 4, 0, 0, 37, 0, 9, 0, 0, 40, 0,
        50]> : tensor<160xi8>} {
// CHECK-LABEL: func.func @start
// PROVEN-LABEL: func.func @start
func.func @start() -> i16 {
  %zero = arith.constant 0 : i16
  %one = arith.constant 1 : i16
  %two = arith.constant 2 : i16
  %five = arith.constant 5 : i16
  %seven = arith.constant 7 : i16
  %value = arith.constant 1000 : i16
  %inside = arith.constant 148 : i16
  %table = arith.constant 156 : i16
  %next = arith.constant 158 : i16
  %head = arith.constant 12 : i16
  z.set 16, %seven
  %at = z.propaddr %one[%five]
  %index = z.loadw %head[%head]
  %offset = arith.muli %index, %two : i16
  %moved = arith.addi %at, %offset : i16
  %test = arith.cmpi eq, %index, %one : i16
  cf.cond_br %test, ^to(%next : i16), ^to(%moved : i16)
^to(%base: i16):
  // CHECK: z.storew{{.*}}{z.apart = [unit, #z.numbers<158, 65541>, unit], z.assumes = ["BOUNDS"]
  z.storew %value, %base[%zero]
  // CHECK: z.loadb{{.*}}z.out = [#z.range<0 to 255 by 1>]}
  %0 = z.loadb %inside[%zero]
  // CHECK: z.loadw{{.*}}z.out = [#z.numbers<40>]}
  %1 = z.loadw %table[%zero]
  // CHECK: z.prop{{.*}}{z.assumes = ["TABLES"], z.in = [#z.numbers<2>, #z.numbers<5>]}
  %2 = z.prop %two[%five]
  // CHECK: z.get{{.*}}z.out = [#z.numbers<7>]}
  %3 = z.get 16
  return %3 : i16
}
}

// -----

// The data of more objects than a set has other numbers. Each access is from the
// start of the data of one of them.
// CHECK: module attributes {z.assumes = ["LEGAL", "TABLES"],
// PROVEN: module attributes {z.assumes = ["LEGAL"],
module attributes {z.version = 3 : i32, z.entry = @start,
    z.bytes = dense<[
        3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 64, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 32, 0, 0, 0,
        0, 0, 0, 0, 1, 39, 0, 0, 0, 0, 0, 0, 0, 1, 46, 0, 0, 0, 0, 0, 0, 0, 1,
        53, 0, 0, 0, 0, 0, 0, 0, 1, 60, 0, 0, 0, 0, 0, 0, 0, 1, 67, 0, 0, 0,
        0, 0, 0, 0, 1, 74, 0, 0, 0, 0, 0, 0, 0, 1, 81, 0, 0, 0, 0, 0, 0, 0, 1,
        88, 0, 0, 0, 0, 0, 0, 0, 1, 95, 0, 0, 0, 0, 0, 0, 0, 1, 102, 0, 0, 0,
        0, 0, 0, 0, 1, 109, 0, 0, 0, 0, 0, 0, 0, 1, 116, 0, 0, 0, 0, 0, 0, 0,
        1, 123, 0, 0, 0, 0, 0, 0, 0, 1, 130, 0, 0, 0, 0, 0, 0, 0, 1, 137, 0,
        0, 0, 0, 0, 0, 0, 1, 144, 0, 0, 0, 0, 0, 0, 0, 1, 151, 0, 101, 0, 0,
        0, 7, 0, 0, 101, 0, 1, 0, 8, 0, 0, 101, 0, 2, 0, 7, 0, 0, 101, 0, 3,
        0, 8, 0, 0, 101, 0, 4, 0, 7, 0, 0, 101, 0, 5, 0, 8, 0, 0, 101, 0, 6,
        0, 7, 0, 0, 101, 0, 7, 0, 8, 0, 0, 101, 0, 8, 0, 7, 0, 0, 101, 0, 9,
        0, 8, 0, 0, 101, 0, 10, 0, 7, 0, 0, 101, 0, 11, 0, 8, 0, 0, 101, 0,
        12, 0, 7, 0, 0, 101, 0, 13, 0, 8, 0, 0, 101, 0, 14, 0, 7, 0, 0, 101,
        0, 15, 0, 8, 0, 0, 101, 0, 16, 0, 7, 0, 0, 101, 0, 17, 0, 8, 0]> : tensor<414xi8>} {
// CHECK-LABEL: func.func @start
// PROVEN-LABEL: func.func @start
func.func @start() -> i16 {
  %one = arith.constant 1 : i16
  %five = arith.constant 5 : i16
  %all = arith.constant 18 : i16
  %any = z.random %all
  %at = z.propaddr %any[%five]
  // CHECK: z.loadw{{.*}}z.out = [#z.numbers<7, 8>]}
  %0 = z.loadw %at[%one]
  return %0 : i16
}
}

// -----

// A number that is that of one of two variables. The other one stays, and what was read before says
// nothing of either.
// CHECK: module attributes {z.assumes = ["LEGAL"],
// PROVEN: module attributes {z.assumes = ["LEGAL"],
module attributes {z.version = 3 : i32, z.entry = @start,
    z.bytes = dense<[3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0]> : tensor<14xi8>} {
// CHECK-LABEL: func.func @start
// PROVEN-LABEL: func.func @start
func.func @start() -> i16 {
  %k = arith.constant 12 : i16
  // CHECK: z.loadw{{.*}}{z.in = [#z.numbers<12>, #z.numbers<12>]}
  %a = z.loadw %k[%k]
  %one = arith.constant 1 : i16
  %b = arith.andi %a, %one : i16
  %five = arith.constant 5 : i16
  %seven = arith.constant 7 : i16
  %first = arith.constant 16 : i16
  z.set 16, %a
  z.set 17, %five
  %0 = z.get 16
  %n = arith.addi %b, %first : i16
  // CHECK: z.setvar{{.*}}{z.in = [#z.numbers<16, 17>, #z.numbers<7>]}
  z.setvar %n, %seven
  // CHECK: z.get 17{{.*}}{z.out = [#z.numbers<5, 7>]}
  // PROVEN: z.get 17{{.*}}{z.out = [#z.numbers<5, 7>]}
  %1 = z.get 17
  %less = arith.cmpi slt, %0, %five : i16
  cf.cond_br %less, ^less, ^more
^less:
  // CHECK: z.get 16{{[^{]*$}}
  // PROVEN: z.get 16{{[^{]*$}}
  %2 = z.get 16
  return %2 : i16
^more:
  return %1 : i16
}
}

// -----

// A store to a global that gives another store the address of one.
// CHECK: module attributes {z.assumes = ["LEGAL"],
// PROVEN: module attributes {z.assumes = ["LEGAL"],
module attributes {z.version = 3 : i32, z.entry = @start,
    z.bytes = dense<[3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0]> : tensor<14xi8>} {
// CHECK-LABEL: func.func @start
// PROVEN-LABEL: func.func @start
func.func @start() -> i16 {
  %k = arith.constant 12 : i16
  // CHECK: z.loadw{{.*}}{z.in = [#z.numbers<12>, #z.numbers<12>]}
  %a = z.loadw %k[%k]
  %one = arith.constant 1 : i16
  %b = arith.andi %a, %one : i16
  %zero = arith.constant 0 : i16
  %nine = arith.constant 9 : i16
  %globals = arith.constant 256 : i16
  %table = arith.constant 1000 : i16
  %third = arith.constant 260 : i16
  z.set 16, %table
  z.set 18, %zero
  z.storew %third, %globals[%b]
  // CHECK: z.get 16{{.*}}{z.out = [#z.numbers<260, 1000>]}
  // PROVEN: z.get 16{{.*}}{z.out = [#z.numbers<260, 1000>]}
  %0 = z.get 16
  z.storew %nine, %0[%zero]
  // CHECK: z.get 18{{.*}}{z.out = [#z.numbers<0, 9>]}
  // PROVEN: z.get 18{{.*}}{z.out = [#z.numbers<0, 9>]}
  %1 = z.get 18
  return %1 : i16
}
}

// -----

// Two tables whose first byte is the number of their words. Each pointer goes with
// the count of its own table, so nothing after the end of one is read. It comes from the starts of both.
// CHECK: module attributes {z.assumes = ["LEGAL", "BOUNDS"],
// PROVEN: module attributes {z.assumes = ["LEGAL"],
module attributes {z.version = 3 : i32, z.entry = @start,
    z.dynamic_end = 64 : i32, z.static_end = 256 : i32,
    z.bytes = dense<[
        3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 7, 2, 0, 8, 0, 9,
        0, 99]> : tensor<74xi8>} {
// CHECK-LABEL: func.func @start
// PROVEN-LABEL: func.func @start
func.func @start() -> i16 {
  %zero = arith.constant 0 : i16
  %one = arith.constant 1 : i16
  %two = arith.constant 2 : i16
  %most = arith.constant 32767 : i16
  %a = arith.constant 64 : i16
  %b = arith.constant 67 : i16
  %any = z.random %most
  %any.is = arith.cmpi eq, %any, %one : i16
  cf.cond_br %any.is, ^enter(%a : i16), ^enter(%b : i16)
^enter(%table: i16):
  %count = z.loadb %table[%zero]
  %first = arith.addi %table, %one : i16
  cf.br ^turn(%first, %count : i16, i16)
^turn(%p: i16, %n: i16):
  // CHECK: z.loadw{{.*}}{z.in = [#z.numbers<65, 68, 70>, #z.numbers<0>], z.out = [#z.numbers<7, 8, 9>]}
  %word = z.loadw %p[%zero]
  %next = arith.addi %p, %two : i16
  %left = arith.subi %n, %one : i16
  %more = arith.cmpi sgt, %left, %zero : i16
  cf.cond_br %more, ^turn(%next, %left : i16, i16), ^end
^end:
  // CHECK: z.storew{{.*}}{z.apart = [unit, #z.numbers<64, 67>, unit], z.assumes = ["BOUNDS"]
  %far = arith.muli %any, %any : i16
  z.storew %one, %p[%far]
  return %p : i16
}
}

// -----

// The same where the tables can be written to.
// CHECK: module attributes {z.assumes = ["LEGAL"],
// PROVEN: module attributes {z.assumes = ["LEGAL"],
module attributes {z.version = 3 : i32, z.entry = @start,
    z.dynamic_end = 80 : i32, z.static_end = 256 : i32,
    z.bytes = dense<[
        3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 7, 2, 0, 8, 0, 9,
        0, 99]> : tensor<74xi8>} {
// CHECK-LABEL: func.func @start
// PROVEN-LABEL: func.func @start
func.func @start() -> i16 {
  %zero = arith.constant 0 : i16
  %one = arith.constant 1 : i16
  %two = arith.constant 2 : i16
  %most = arith.constant 32767 : i16
  %a = arith.constant 64 : i16
  %b = arith.constant 67 : i16
  %any = z.random %most
  %any.is = arith.cmpi eq, %any, %one : i16
  cf.cond_br %any.is, ^enter(%a : i16), ^enter(%b : i16)
^enter(%table: i16):
  %count = z.loadb %table[%zero]
  %first = arith.addi %table, %one : i16
  cf.br ^turn(%first, %count : i16, i16)
^turn(%p: i16, %n: i16):
  // CHECK: z.loadw{{.*}}{z.in = [#z.range<0 to 254 by 1>, #z.numbers<0>]}
  %word = z.loadw %p[%zero]
  %next = arith.addi %p, %two : i16
  %left = arith.subi %n, %one : i16
  %more = arith.cmpi sgt, %left, %zero : i16
  cf.cond_br %more, ^turn(%next, %left : i16, i16), ^end
^end:
  return %p : i16
}
}

// -----

// A start of 0 is for no table, which a test before the loop says. The loop has its
// own test at the top, and is left where a value is found of which nothing is known.
// CHECK: module attributes {z.assumes = ["LEGAL"],
// PROVEN: module attributes {z.assumes = ["LEGAL"],
module attributes {z.version = 3 : i32, z.entry = @start,
    z.dynamic_end = 64 : i32, z.static_end = 256 : i32,
    z.bytes = dense<[
        3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 7, 2, 0, 8, 0, 9,
        0, 99]> : tensor<74xi8>} {
// CHECK-LABEL: func.func @start
// PROVEN-LABEL: func.func @start
func.func @start() -> i16 {
  %zero = arith.constant 0 : i16
  %one = arith.constant 1 : i16
  %two = arith.constant 2 : i16
  %most = arith.constant 32767 : i16
  %a = arith.constant 64 : i16
  %b = arith.constant 67 : i16
  %any = z.random %most
  %first.is = arith.cmpi eq, %any, %one : i16
  cf.cond_br %first.is, ^enter(%a : i16), ^other
^other:
  %second.is = arith.cmpi eq, %any, %two : i16
  cf.cond_br %second.is, ^enter(%b : i16), ^enter(%zero : i16)
^enter(%table: i16):
  %none = arith.cmpi eq, %table, %zero : i16
  cf.cond_br %none, ^none, ^some
^none:
  return %zero : i16
^some:
  %count = z.loadb %table[%zero]
  %first = arith.addi %table, %one : i16
  cf.br ^turn(%first, %count : i16, i16)
^turn(%p: i16, %n: i16):
  // CHECK: arith.cmpi{{.*}}{z.in = [#z.numbers<0, 1, 2>, #z.numbers<0>]
  %done = arith.cmpi eq, %n, %zero : i16
  cf.cond_br %done, ^none, ^look
^look:
  // CHECK: z.loadw{{.*}}{z.in = [#z.numbers<65, 67, 68, 70, 72>, #z.numbers<0>]
  %word = z.loadw %p[%zero]
  %sought = z.random %most
  %found = arith.cmpi eq, %word, %sought : i16
  cf.cond_br %found, ^found, ^step
^found:
  // CHECK: return{{.*}}{z.in = [#z.numbers<65, 67, 68, 70, 72>]}
  return %p : i16
^step:
  %next = arith.addi %p, %two : i16
  %left = arith.subi %n, %one : i16
  cf.br ^turn(%next, %left : i16, i16)
}
}

// -----

// The edges to the loop have tests themselves, one of the start and one of the count
// that is read there. An unknown count is no count.
// CHECK: module attributes {z.assumes = ["LEGAL"],
// PROVEN: module attributes {z.assumes = ["LEGAL"],
module attributes {z.version = 3 : i32, z.entry = @start,
    z.dynamic_end = 64 : i32, z.static_end = 256 : i32,
    z.bytes = dense<[
        3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 7, 2, 0, 8, 0, 9,
        0, 0, 99]> : tensor<75xi8>} {
// CHECK-LABEL: func.func @start
// PROVEN-LABEL: func.func @start
func.func @start() -> i16 {
  %zero = arith.constant 0 : i16
  %one = arith.constant 1 : i16
  %two = arith.constant 2 : i16
  %most = arith.constant 32767 : i16
  %a = arith.constant 64 : i16
  %b = arith.constant 67 : i16
  %c = arith.constant 72 : i16
  %any = z.random %most
  %first.is = arith.cmpi eq, %any, %one : i16
  cf.cond_br %first.is, ^enter(%a : i16), ^other
^other:
  %second.is = arith.cmpi eq, %any, %two : i16
  cf.cond_br %second.is, ^enter(%b : i16), ^enter(%c : i16)
^enter(%table: i16):
  %count = z.loadb %table[%zero]
  %first = arith.addi %table, %one : i16
  %empty = arith.cmpi eq, %count, %zero : i16
  cf.cond_br %empty, ^unknown(%first, %any : i16, i16),
             ^turn(%first, %count : i16, i16)
^turn(%p: i16, %n: i16):
  // CHECK: z.loadw{{.*}}{z.in = [#z.numbers<65, 68, 70>, #z.numbers<0>], z.out = [#z.numbers<7, 8, 9>]}
  %word = z.loadw %p[%zero]
  %next = arith.addi %p, %two : i16
  %left = arith.subi %n, %one : i16
  %more = arith.cmpi sgt, %left, %zero : i16
  cf.cond_br %more, ^turn(%next, %left : i16, i16), ^end
^end:
  return %zero : i16
^unknown(%q: i16, %m: i16):
  // CHECK: z.loadw{{.*}}{z.in = [#z.range<0 to 254 by 1>, #z.numbers<0>]}
  %word.q = z.loadw %q[%zero]
  %next.q = arith.addi %q, %two : i16
  %left.m = arith.subi %m, %one : i16
  %more.m = arith.cmpi sgt, %left.m, %zero : i16
  cf.cond_br %more.m, ^unknown(%next.q, %left.m : i16, i16), ^tested(%first : i16)
^tested(%r: i16):
  // CHECK: z.loadw{{.*}}{z.in = [#z.range<0 to 254 by 1>, #z.numbers<0>]}
  %word.r = z.loadw %r[%zero]
  %next.r = arith.addi %r, %two : i16
  %stop = z.random %most
  %more.r = arith.cmpi sgt, %stop, %one : i16
  cf.cond_br %more.r, ^tested(%next.r : i16), ^end
}
}

// -----

// As many turns as a set has numbers, and one more.
// CHECK: module attributes {z.assumes = ["LEGAL"],
// PROVEN: module attributes {z.assumes = ["LEGAL"],
module attributes {z.version = 3 : i32, z.entry = @start,
    z.dynamic_end = 64 : i32, z.static_end = 256 : i32,
    z.bytes = dense<[
        3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]> : tensor<64xi8>} {
// CHECK-LABEL: func.func @start
// PROVEN-LABEL: func.func @start
func.func @start() -> i16 {
  %zero = arith.constant 0 : i16
  %one = arith.constant 1 : i16
  %two = arith.constant 2 : i16
  %most = arith.constant 16 : i16
  %over = arith.constant 17 : i16
  %a = arith.constant 64 : i16
  cf.br ^few(%a, %most : i16, i16)
^few(%few.p: i16, %few.n: i16):
  // CHECK: z.loadw{{.*}}{z.in = [#z.numbers<64, 66, 68, 70, 72, 74, 76, 78, 80, 82, 84, 86, 88, 90, 92, 94>, #z.numbers<0>]
  %few.word = z.loadw %few.p[%zero]
  %few.next = arith.addi %few.p, %two : i16
  %few.left = arith.subi %few.n, %one : i16
  %few.more = arith.cmpi sgt, %few.left, %zero : i16
  cf.cond_br %few.more, ^few(%few.next, %few.left : i16, i16), ^then
^then:
  cf.br ^many(%a, %over : i16, i16)
^many(%many.p: i16, %many.n: i16):
  // CHECK: z.loadw{{.*}}{z.in = [#z.range<0 to 254 by 2>, #z.numbers<0>]
  %many.word = z.loadw %many.p[%zero]
  %many.next = arith.addi %many.p, %two : i16
  %many.left = arith.subi %many.n, %one : i16
  %many.more = arith.cmpi sgt, %many.left, %zero : i16
  cf.cond_br %many.more, ^many(%many.next, %many.left : i16, i16), ^end
^end:
  return %zero : i16
}
}

// -----

// More pointers than a set has numbers. They are kept, as they are addresses in
// memory that cannot change. Numbers that are not are a range.
// CHECK: module attributes {z.assumes = ["LEGAL"],
// PROVEN: module attributes {z.assumes = ["LEGAL"],
module attributes {z.version = 3 : i32, z.entry = @start,
    z.dynamic_end = 64 : i32, z.static_end = 112 : i32,
    z.bytes = dense<[
        3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 6, 0, 5, 0, 5, 0, 5, 0,
        5, 0, 5, 0, 5, 99, 99, 99, 6, 0, 5, 0, 5, 0, 5, 0, 5, 0, 5, 0, 5, 99,
        99, 99, 6, 0, 5, 0, 5, 0, 5, 0, 5, 0, 5, 0, 5, 99, 99, 99]> : tensor<112xi8>} {
// CHECK-LABEL: func.func @start
// PROVEN-LABEL: func.func @start
func.func @start() -> i16 {
  %zero = arith.constant 0 : i16
  %one = arith.constant 1 : i16
  %two = arith.constant 2 : i16
  %three = arith.constant 3 : i16
  %most = arith.constant 32767 : i16
  %a = arith.constant 64 : i16
  %b = arith.constant 80 : i16
  %c = arith.constant 96 : i16
  %d = arith.constant 1000 : i16
  %e = arith.constant 2000 : i16
  %sixteen = arith.constant 16 : i16
  %any = z.random %most
  %first.is = arith.cmpi eq, %any, %one : i16
  cf.cond_br %first.is, ^enter(%a, %d : i16, i16), ^other
^other:
  %second.is = arith.cmpi eq, %any, %two : i16
  cf.cond_br %second.is, ^enter(%b, %d : i16, i16), ^enter(%c, %e : i16, i16)
^enter(%table: i16, %from: i16):
  %count = z.loadb %table[%zero]
  %first = arith.addi %table, %one : i16
  cf.br ^turn(%first, %count : i16, i16)
^turn(%p: i16, %n: i16):
  // CHECK: z.loadw{{.*}}{z.in = [#z.numbers<65, 67, 69, 71, 73, 75, 81, 83, 85, 87, 89, 91, 97, 99, 101, 103, 105, 107>, #z.numbers<0>], z.out = [#z.numbers<5>]}
  %word = z.loadw %p[%zero]
  %next = arith.addi %p, %two : i16
  %left = arith.subi %n, %one : i16
  %more = arith.cmpi sgt, %left, %zero : i16
  cf.cond_br %more, ^turn(%next, %left : i16, i16), ^then
^then:
  %to = arith.addi %from, %sixteen : i16
  cf.br ^step(%from : i16)
^step(%i: i16):
  // CHECK: arith.addi{{.*}}{z.in = [#z.numbers<1000, 1001, 1002, 1003, 1004, 1005, 1006, 1007, 1008, 1009, 1010, 1011, 1012, 1013, 1014, 1015, 2000, 2001, 2002, 2003, 2004, 2005, 2006, 2007, 2008, 2009, 2010, 2011, 2012, 2013, 2014, 2015>, #z.numbers<1>]
  %i.next = arith.addi %i, %one : i16
  %i.more = arith.cmpi ne, %i.next, %to : i16
  cf.cond_br %i.more, ^step(%i.next : i16), ^end
^end:
  return %p : i16
}
}

// -----

// What the first pointer starts from says nothing of the count, and what the others
// start from nothing of the first.
// CHECK: module attributes {z.assumes = ["LEGAL"],
// PROVEN: module attributes {z.assumes = ["LEGAL"],
module attributes {z.version = 3 : i32, z.entry = @start,
    z.dynamic_end = 64 : i32, z.static_end = 256 : i32,
    z.bytes = dense<[
        3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 7, 2, 0, 8, 0, 9,
        0, 99]> : tensor<74xi8>} {
// CHECK-LABEL: func.func @start
// PROVEN-LABEL: func.func @start
func.func @start() -> i16 {
  %zero = arith.constant 0 : i16
  %one = arith.constant 1 : i16
  %two = arith.constant 2 : i16
  %most = arith.constant 32767 : i16
  %a = arith.constant 64 : i16
  %b = arith.constant 67 : i16
  %c = arith.constant 70 : i16
  %any = z.random %most
  %any.is = arith.cmpi eq, %any, %one : i16
  cf.cond_br %any.is, ^other(%a : i16), ^other(%c : i16)
^other(%lone: i16):
  %some = z.random %most
  %some.is = arith.cmpi eq, %some, %one : i16
  cf.cond_br %some.is, ^enter(%a : i16), ^enter(%b : i16)
^enter(%table: i16):
  %count = z.loadb %table[%zero]
  %first = arith.addi %table, %one : i16
  cf.br ^turn(%lone, %first, %count : i16, i16, i16)
^turn(%q: i16, %p: i16, %n: i16):
  // CHECK: z.loadw{{.*}}{z.in = [#z.range<0 to 254 by 2>, #z.numbers<0>]}
  %0 = z.loadw %q[%zero]
  // CHECK: z.loadw{{.*}}{z.in = [#z.numbers<65, 68, 70>, #z.numbers<0>], z.out = [#z.numbers<7, 8, 9>]}
  %word = z.loadw %p[%zero]
  %next.q = arith.addi %q, %two : i16
  %next = arith.addi %p, %two : i16
  %left = arith.subi %n, %one : i16
  %more = arith.cmpi sgt, %left, %zero : i16
  cf.cond_br %more, ^turn(%next.q, %next, %left : i16, i16, i16), ^end
^end:
  return %p : i16
}
}

// -----

// An entry of a table has two bytes, or three if the first is 1. A loop in the turn
// counts to a number that is not told.
// CHECK: module attributes {z.assumes = ["LEGAL"],
// PROVEN: module attributes {z.assumes = ["LEGAL"],
module attributes {z.version = 3 : i32, z.entry = @start,
    z.dynamic_end = 64 : i32, z.static_end = 256 : i32,
    z.bytes = dense<[
        3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 3, 1, 10, 11, 0, 20, 1,
        30, 31, 99, 99, 99]> : tensor<76xi8>} {
// CHECK-LABEL: func.func @start
// PROVEN-LABEL: func.func @start
func.func @start() -> i16 {
  %zero = arith.constant 0 : i16
  %one = arith.constant 1 : i16
  %two = arith.constant 2 : i16
  %three = arith.constant 3 : i16
  %a = arith.constant 64 : i16
  %count = z.loadb %a[%zero]
  %first = arith.addi %a, %one : i16
  cf.br ^turn(%first, %count, %zero : i16, i16, i16)
^turn(%p: i16, %n: i16, %last: i16):
  // CHECK: z.loadb{{.*}}{z.in = [#z.numbers<65, 68, 70>, #z.numbers<0>], z.out = [#z.numbers<0, 1>], z.start_address = 65 : i32}
  %kind = z.loadb %p[%zero]
  // CHECK: z.loadb{{.*}}{z.in = [#z.numbers<65, 68, 70>, #z.numbers<1>], z.out = [#z.numbers<10, 20, 30>], z.start_address = 66 : i32}
  %value = z.loadb %p[%one]
  %long = arith.cmpi eq, %kind, %one : i16
  cf.cond_br %long, ^long, ^short
^long:
  %after = arith.addi %p, %three : i16
  cf.br ^step(%after : i16)
^short:
  %near = arith.addi %p, %two : i16
  cf.br ^step(%near : i16)
^step(%next: i16):
  cf.br ^inner(%zero : i16)
^inner(%k: i16):
  %k.next = arith.addi %k, %one : i16
  %k.more = arith.cmpi slt, %k.next, %three : i16
  cf.cond_br %k.more, ^inner(%k.next : i16), ^ends
^ends:
  %left = arith.subi %n, %one : i16
  %more = arith.cmpi sgt, %left, %zero : i16
  cf.cond_br %more, ^turn(%next, %left, %k.next : i16, i16, i16), ^end
^end:
  // CHECK: return{{.*}}{z.in = [#z.numbers<0, 3>]}
  return %last : i16
}
}

// -----

// The count is that of the table before, which the table of this time does not tell.
// CHECK: module attributes {z.assumes = ["LEGAL"],
// PROVEN: module attributes {z.assumes = ["LEGAL"],
module attributes {z.version = 3 : i32, z.entry = @start,
    z.dynamic_end = 64 : i32, z.static_end = 256 : i32,
    z.bytes = dense<[
        3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 2, 0, 7, 1, 0, 8, 0, 9,
        0, 99]> : tensor<74xi8>} {
// CHECK-LABEL: func.func @start
// PROVEN-LABEL: func.func @start
func.func @start() -> i16 {
  %zero = arith.constant 0 : i16
  %one = arith.constant 1 : i16
  %two = arith.constant 2 : i16
  %most = arith.constant 32767 : i16
  %a = arith.constant 64 : i16
  %b = arith.constant 67 : i16
  cf.br ^outer(%a : i16)
^outer(%before: i16):
  %any = z.random %most
  %any.is = arith.cmpi eq, %any, %one : i16
  cf.cond_br %any.is, ^enter(%a : i16), ^enter(%b : i16)
^enter(%table: i16):
  %count = z.loadb %before[%zero]
  %first = arith.addi %table, %one : i16
  cf.br ^turn(%first, %count : i16, i16)
^turn(%p: i16, %n: i16):
  // CHECK: z.loadw{{.*}}{z.in = [#z.range<0 to 254 by 1>, #z.numbers<0>]}
  %word = z.loadw %p[%zero]
  %next = arith.addi %p, %two : i16
  // CHECK: arith.subi{{.*}}{z.in = [#z.numbers<1, 2>, #z.numbers<1>]
  %left = arith.subi %n, %one : i16
  %more = arith.cmpi sgt, %left, %zero : i16
  cf.cond_br %more, ^turn(%next, %left : i16, i16), ^again
^again:
  cf.cond_br %any.is, ^outer(%table : i16), ^end
^end:
  return %p : i16
}
}

// -----

// No run comes over the edge with the first table, so nothing is known of its
// start. The loop starts with the other one.
// CHECK: module attributes {z.assumes = ["LEGAL"],
// PROVEN: module attributes {z.assumes = ["LEGAL"],
module attributes {z.version = 3 : i32, z.entry = @start,
    z.dynamic_end = 64 : i32, z.static_end = 256 : i32,
    z.bytes = dense<[
        3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 7, 2, 0, 8, 0, 9,
        0, 99]> : tensor<74xi8>} {
// CHECK-LABEL: func.func @start
// PROVEN-LABEL: func.func @start
func.func @start() -> i16 {
  %zero = arith.constant 0 : i16
  %one = arith.constant 1 : i16
  %two = arith.constant 2 : i16
  %most = arith.constant 32767 : i16
  %a = arith.constant 64 : i16
  %b = arith.constant 67 : i16
  %any = z.random %most
  %never = arith.cmpi eq, %zero, %one : i16
  cf.cond_br %never, ^other, ^some
^other:
  %none = z.random %b
  %none.count = z.loadb %none[%zero]
  cf.br ^turn(%none, %none.count : i16, i16)
^some:
  %count = z.loadb %b[%zero]
  %first = arith.addi %b, %one : i16
  cf.br ^turn(%first, %count : i16, i16)
^turn(%p: i16, %n: i16):
  // CHECK: z.loadw{{.*}}{z.in = [#z.numbers<68, 70>, #z.numbers<0>], z.out = [#z.numbers<8, 9>]}
  %word = z.loadw %p[%zero]
  %next = arith.addi %p, %two : i16
  %left = arith.subi %n, %one : i16
  %more = arith.cmpi sgt, %left, %zero : i16
  cf.cond_br %more, ^turn(%next, %left : i16, i16), ^end
^end:
  return %p : i16
}
}

// -----

// The end of the loop is in a global, which has a later one when the loop comes again.
// CHECK: module attributes {z.assumes = ["LEGAL"],
// PROVEN: module attributes {z.assumes = ["LEGAL"],
module attributes {z.version = 3 : i32, z.entry = @start,
    z.dynamic_end = 64 : i32, z.static_end = 256 : i32,
    z.bytes = dense<[
        3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 7, 0, 8, 0, 9, 0, 99]> : tensor<72xi8>} {
// CHECK-LABEL: func.func @start
// PROVEN-LABEL: func.func @start
func.func @start() -> i16 {
  %zero = arith.constant 0 : i16
  %two = arith.constant 2 : i16
  %a = arith.constant 64 : i16
  %b = arith.constant 66 : i16
  %c = arith.constant 70 : i16
  z.set 16, %b
  cf.br ^turn(%a : i16)
^turn(%p: i16):
  // CHECK: z.loadw{{.*}}{z.in = [#z.numbers<64, 66, 68>, #z.numbers<0>], z.out = [#z.numbers<7, 8, 9>]}
  %word = z.loadw %p[%zero]
  %next = arith.addi %p, %two : i16
  %end = z.get 16
  %more = arith.cmpi slt, %next, %end : i16
  cf.cond_br %more, ^turn(%next : i16), ^again
^again:
  z.set 16, %c
  cf.br ^turn(%a : i16)
}
}

// -----

// A test of a property says which objects a value can be, also through another
// read of the same parent, as long as nothing is written in between. The property
// is 7, none and 9 of the three objects.
// CHECK: module attributes {z.assumes = ["LEGAL", "TABLES"],
// PROVEN: module attributes {z.assumes = ["LEGAL"],
module attributes {z.version = 3 : i32, z.entry = @start,
    z.dynamic_end = 165 : i32, z.static_end = 256 : i32,
    z.bytes = dense<[
        3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 64, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, -103, 0, 0, 0, 0, 0, 0, 0, 0,
        -98, 0, 0, 0, 0, 0, 0, 0, 0, -96, 0, 37, 0, 7, 0, 0, 0, 0, 37, 0, 9, 0]> : tensor<165xi8>} {
// CHECK-LABEL: func.func @start
// PROVEN-LABEL: func.func @start
func.func @start(%x: i16) -> i16 {
  %zero = arith.constant 0 : i16
  %one = arith.constant 1 : i16
  %five = arith.constant 5 : i16
  %nine = arith.constant 9 : i16
  %any = z.random %five
  %is = arith.cmpi eq, %any, %one : i16
  %a = z.parent %one
  %has = z.prop %a[%five]
  %no = arith.cmpi eq, %has, %zero : i16
  cf.cond_br %no, ^none, ^some
^none:
  // CHECK: arith.addi {{.*}}{z.in = [#z.numbers<0, 2>,
  // PROVEN: arith.addi {{.*}}{z.in = [#z.range<0 to 255 by 1>,
  %none = arith.addi %a, %one : i16
  cf.br ^next
^some:
  // CHECK: arith.addi {{.*}}{z.in = [#z.numbers<1, 3>,
  // PROVEN: arith.addi {{.*}}{z.in = [#z.range<0 to 255 by 1>,
  %some = arith.addi %a, %one : i16
  %again.one = arith.constant 1 : i16
  %again = z.parent %again.one
  // CHECK: arith.subi {{.*}}{z.in = [#z.numbers<1, 3>,
  %b = arith.subi %again, %one : i16
  %sibling = z.sibling %one
  // CHECK: arith.subi {{.*}}{z.in = [#z.range<0 to 255 by 1>,
  %c = arith.subi %sibling, %one : i16
  %other = z.parent %five
  // CHECK: arith.subi {{.*}}{z.in = [#z.range<0 to 255 by 1>,
  %d = arith.subi %other, %one : i16
  cf.cond_br %no, ^next, ^side
^side:
  cf.cond_br %is, ^write, ^join
^write:
  // CHECK: z.insert
  z.insert %one, %five
  // The same parent as before, which is another one now.
  %moved = z.parent %one
  // CHECK: arith.subi {{.*}}{z.in = [#z.range<0 to 255 by 1>,
  %e = arith.subi %moved, %one : i16
  cf.br ^join
^join:
  %joined = z.parent %one
  // CHECK: arith.subi {{.*}}{z.in = [#z.range<0 to 255 by 1>,
  %f = arith.subi %joined, %one : i16
  cf.br ^next
^next:
  %is.nine = arith.cmpi eq, %nine, %has : i16
  cf.cond_br %is.nine, ^nine, ^end
^nine:
  // CHECK: arith.subi {{.*}}{z.in = [#z.numbers<3>,
  %g = arith.subi %a, %one : i16
  cf.br ^end
^end:
  return %zero : i16
}
}

// -----

// Without TABLES nothing is known of a property, nor of its object.
// CHECK: module attributes {z.assumes = ["LEGAL", "TABLES"],
// PROVEN: module attributes {z.assumes = ["LEGAL"],
module attributes {z.version = 3 : i32, z.entry = @start,
    z.dynamic_end = 165 : i32, z.static_end = 256 : i32,
    z.bytes = dense<[
        3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 64, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, -103, 0, 0, 0, 0, 0, 0, 0, 0,
        -98, 0, 0, 0, 0, 0, 0, 0, 0, -96, 0, 37, 0, 7, 0, 0, 0, 0, 37, 0, 9, 0]> : tensor<165xi8>} {
// CHECK-LABEL: func.func @start
// PROVEN-LABEL: func.func @start
func.func @start(%x: i16) -> i16 {
  %one = arith.constant 1 : i16
  %five = arith.constant 5 : i16
  %seven = arith.constant 7 : i16
  %a = z.parent %one
  %has = z.prop %a[%five]
  %is = arith.cmpi eq, %has, %seven : i16
  cf.cond_br %is, ^seven, ^end
^seven:
  // CHECK: arith.subi {{.*}}{z.in = [#z.numbers<1>,
  // PROVEN: arith.subi {{.*}}{z.in = [#z.range<0 to 255 by 1>,
  %b = arith.subi %a, %one : i16
  cf.br ^end
^end:
  return %one : i16
}
}

// -----

// The property that is tested is also written, which 0 does not have. A global keeps what
// its test says through a call that does not write it.
// CHECK: module attributes {z.assumes = ["LEGAL", "TABLES"],
// PROVEN: module attributes {z.assumes = ["LEGAL"],
module attributes {z.version = 3 : i32, z.entry = @start,
    z.dynamic_end = 165 : i32, z.static_end = 256 : i32,
    z.bytes = dense<[
        3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 64, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, -103, 0, 0, 0, 0, 0, 0, 0, 0,
        -98, 0, 0, 0, 0, 0, 0, 0, 0, -96, 0, 37, 0, 7, 0, 0, 0, 0, 37, 0, 9, 0]> : tensor<165xi8>} {
// CHECK-LABEL: func.func @start
// PROVEN-LABEL: func.func @start
func.func @start(%x: i16) -> i16 {
  %one = arith.constant 1 : i16
  %three = arith.constant 3 : i16
  %five = arith.constant 5 : i16
  %seven = arith.constant 7 : i16
  %parent = z.parent %one
  z.set 16, %parent
  %a = z.get 16
  %has = z.prop %a[%five]
  %is = arith.cmpi eq, %has, %seven : i16
  cf.cond_br %is, ^seven, ^end
^seven:
  %none = func.call @writes(%three) : (i16) -> i16
  %b = z.get 16
  // CHECK: arith.subi {{.*}}{z.in = [#z.numbers<1, 2, 3>,
  %c = arith.subi %b, %one : i16
  cf.br ^end
^end:
  return %one : i16
}
func.func @writes(%object: i16) -> i16 {
  %five = arith.constant 5 : i16
  %seven = arith.constant 7 : i16
  z.setprop %object[%five], %seven
  return %five : i16
}
}

// -----

// The address of a routine in the data of a property names it, and the same bytes in
// the name of an object do not.
// CHECK: module attributes {z.assumes = ["LEGAL", "REFERRED"],
// PROVEN: module attributes {z.assumes = ["LEGAL", "FOUND"],
module attributes {z.version = 3 : i32, z.entry = @start,
    z.dynamic_end = 142 : i32, z.static_end = 256 : i32,
    z.bytes = dense<[
        3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 64, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, -121, 1, 1, 0, 37, 2, 0, 0]> : tensor<142xi8>} {
// CHECK-LABEL: func.func @start
// PROVEN-LABEL: func.func @start
func.func @start(%x: i16) -> i16 {
  %one = arith.constant 1 : i16
  %most = arith.constant 32767 : i16
  %any = z.random %most
  // CHECK: z.dispatch
  %made = z.dispatch %any(%one) []
  return %made : i16
}
// CHECK-LABEL: func.func @named
func.func @named(%x: i16) -> i16 attributes {z.address = 512 : i32} {
  // CHECK: arith.constant {z.never}
  %one = arith.constant 1 : i16
  %a = arith.addi %x, %one : i16
  return %a : i16
}
// CHECK-LABEL: func.func @referred
func.func @referred(%x: i16) -> i16 attributes {z.address = 1024 : i32} {
  %one = arith.constant 1 : i16
  // CHECK: arith.addi {{.*}}{z.in = [#z.numbers<1>,
  %a = arith.addi %x, %one : i16
  return %a : i16
}
}

// -----

// The address of a property with a number that is too high is 0, and comes from
// no data.
// CHECK: module attributes {z.assumes = ["LEGAL", "TABLES", "BOUNDS", "NAMED"],
// PROVEN: module attributes {z.assumes = ["LEGAL"],
module attributes {z.version = 3 : i32, z.entry = @start,
    z.bytes = dense<[
        3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 64, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 144, 0, 0, 0,
        0, 0, 0, 0, 0, 151, 0, 7, 3, 37, 1, 0, 0, 0, 37, 0, 9, 0]> : tensor<156xi8>} {
// CHECK-LABEL: func.func @start
// PROVEN-LABEL: func.func @start
func.func @start() -> i16 {
  %zero = arith.constant 0 : i16
  %one = arith.constant 1 : i16
  %two = arith.constant 2 : i16
  %five = arith.constant 5 : i16
  %past = arith.constant 32 : i16
  %far = arith.constant 32767 : i16
  %any = z.random %two
  %is = arith.cmpi eq, %any, %one : i16
  cf.cond_br %is, ^get(%five : i16), ^other
^other:
  cf.cond_br %is, ^get(%past : i16), ^get(%far : i16)
^get(%number: i16):
  // CHECK: z.propaddr{{.*}}{z.assumes = ["TABLES"], z.in = [#z.numbers<1>, #z.numbers<5, 32, 32767>], z.out = [#z.numbers<0, 148>]}
  // PROVEN: z.propaddr{{.*}}{z.in = [#z.numbers<1>, #z.numbers<5, 32, 32767>]}
  %at = z.propaddr %one[%number]
  %byte = z.loadb %at[%any]
  // CHECK: z.storeb{{.*}}{z.apart = [unit, #z.numbers<65541>, unit]
  z.storeb %any, %at[%byte]
  // CHECK: z.propaddr{{.*}}z.out = [#z.numbers<0>]}
  %none = z.propaddr %one[%past]
  %word = z.loadw %none[%any]
  // CHECK: z.storew{{.*}}{z.apart = [unit, #z.range<-32768 to 32767 by 1>, unit], z.assumes = ["BOUNDS", "NAMED"]
  z.storew %any, %none[%word]
  return %zero : i16
}
}

// -----

// A base that is one address at first can be any in the end. What a range goes to
// from the first one is then not read through it, and a write that stays with
// that address misses the word at 100.
// CHECK: module attributes
// PROVEN: module attributes
module attributes {z.version = 3 : i32, z.entry = @start,
    z.bytes = dense<"0x0300000000000000000000000100000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000070000000000000000000000000000000000000000000000000000000000000000000000050000000000000000"> : tensor<110xi8>} {
// CHECK-LABEL: func.func @start
// PROVEN-LABEL: func.func @start
func.func @start() -> i16 {
  %zero = arith.constant 0 : i16
  %a = arith.constant 64 : i16
  %b = arith.constant 100 : i16
  %two = arith.constant 2 : i16
  %four = arith.constant 4 : i16
  %any = z.loadw %two[%zero]
  %index = z.loadb %two[%any]
  cf.br ^turn(%a : i16)
^turn(%at: i16):
  %0 = z.loadw %at[%index]
  %next = z.loadw %two[%zero]
  %more = arith.cmpi ne, %next, %zero : i16
  cf.cond_br %more, ^turn(%next : i16), ^end
^end:
  %1 = z.loadw %four[%zero]
  // CHECK: z.storew{{.*}}z.assumes = ["BOUNDS"]
  z.storew %zero, %a[%1]
  // CHECK: z.loadw %c100_i16{{.*}}z.out = [#z.numbers<5>]
  %2 = z.loadw %b[%zero]
  return %zero : i16
}
}

// -----

// A counter in memory that can be all numbers later. A test still holds where it is stepped.
// CHECK: module attributes {z.assumes = ["LEGAL"
// PROVEN: module attributes {z.assumes = ["LEGAL"
module attributes {z.version = 3 : i32, z.entry = @start,
    z.bytes = dense<[3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0]> : tensor<14xi8>} {
// CHECK-LABEL: func.func @start
// PROVEN-LABEL: func.func @start
func.func @start() -> i16 {
  %k = arith.constant 12 : i16
  %a = z.loadw %k[%k]
  %zero = arith.constant 0 : i16
  %table = arith.constant 1000 : i16
  %place = arith.addi %table, %zero : i16
  z.storew %zero, %place[%zero]
  %0 = func.call @step(%place) : (i16) -> i16
  z.storew %a, %place[%0]
  %1 = func.call @step(%place) : (i16) -> i16
  return %1 : i16
}
// CHECK-LABEL: func.func @step
// PROVEN-LABEL: func.func @step
func.func @step(%place: i16) -> i16 {
  %zero = arith.constant 0 : i16
  %one = arith.constant 1 : i16
  %last = arith.constant 15 : i16
  %0 = z.loadw %place[%zero]
  %1 = arith.cmpi slt, %0, %last : i16
  cf.cond_br %1, ^less, ^end
^less:
  // CHECK: arith.addi{{.*}}{z.in = [#z.range<-32768 to 14 by 1>, #z.numbers<1>], z.out = [#z.range<-32767 to 15 by 1>]}
  %2 = arith.addi %0, %one : i16
  z.storew %2, %place[%zero]
  cf.br ^end
^end:
  return %zero : i16
}
}

// -----

// Values with bounds of their own that enter loops later than another one.
// CHECK: module attributes {z.assumes = ["LEGAL"
// PROVEN: module attributes {z.assumes = ["LEGAL"
module attributes {z.version = 3 : i32, z.entry = @start,
    z.bytes = dense<[3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0]> : tensor<14xi8>} {
// CHECK-LABEL: func.func @start
// PROVEN-LABEL: func.func @start
func.func @start() -> i16 {
  %k = arith.constant 12 : i16
  %a = z.loadw %k[%k]
  %five = arith.constant 5 : i16
  %two = arith.constant 2 : i16
  %half = z.div %a, %two
  %0 = func.call @loop(%five) : (i16) -> i16
  %1 = func.call @loop(%half) : (i16) -> i16
  %byte = z.loadb %k[%a]
  %2 = func.call @bytes(%five) : (i16) -> i16
  %3 = func.call @bytes(%byte) : (i16) -> i16
  return %3 : i16
}
// CHECK-LABEL: func.func @loop
// PROVEN-LABEL: func.func @loop
func.func @loop(%from: i16) -> i16 {
  %k = arith.constant 12 : i16
  %end = z.loadw %k[%k]
  %two = arith.constant 2 : i16
  %seven = arith.constant 7 : i16
  cf.br ^step(%from : i16)
^step(%n: i16):
  // CHECK: arith.addi{{.*}}{z.in = [#z.range<-16384 to 16383 by 1>, #z.numbers<2>], z.out = [#z.range<-16382 to 16385 by 1>]}
  %0 = arith.addi %n, %two : i16
  %1 = arith.andi %0, %seven : i16
  %2 = arith.cmpi eq, %1, %end : i16
  cf.cond_br %2, ^end, ^step(%1 : i16)
^end:
  return %1 : i16
}
// CHECK-LABEL: func.func @bytes
// PROVEN-LABEL: func.func @bytes
func.func @bytes(%from: i16) -> i16 {
  %k = arith.constant 12 : i16
  %end = z.loadw %k[%k]
  %two = arith.constant 2 : i16
  %seven = arith.constant 7 : i16
  cf.br ^step(%from : i16)
^step(%n: i16):
  // CHECK: arith.addi{{.*}}{z.in = [#z.range<0 to 255 by 1>, #z.numbers<2>], z.out = [#z.range<2 to 257 by 1>]}
  %0 = arith.addi %n, %two : i16
  %1 = arith.andi %0, %seven : i16
  %2 = arith.cmpi eq, %1, %end : i16
  cf.cond_br %2, ^end, ^step(%1 : i16)
^end:
  return %1 : i16
}
}

// -----

// A word has no second byte after the last one of memory, so the run stops and
// nothing is written.
// PROVEN: module attributes {z.assumes = ["LEGAL"
module attributes {z.version = 5 : i32, z.entry = @start,
    z.bytes = dense<[5, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0]> : tensor<14xi8>} {
// CHECK-LABEL: func.func @start
// PROVEN-LABEL: func.func @start
func.func @start() -> i16 {
  %zero = arith.constant 0 : i16
  %one = arith.constant 1 : i16
  %two = arith.constant 2 : i16
  %last = arith.constant -1 : i16
  %before = arith.constant 1000 : i16
  %any = z.random %two
  %0 = arith.cmpi eq, %any, %one : i16
  z.storew %one, %last[%zero]
  cf.cond_br %0, ^store(%last : i16), ^store(%before : i16)
^store(%1: i16):
  z.storew %two, %1[%zero]
  // CHECK: z.loadb{{.*}}z.out = [#z.numbers<0>]
  %2 = z.loadb %last[%zero]
  // CHECK: z.loadb{{.*}}z.out = [#z.numbers<0, 2>]
  %3 = z.loadb %before[%one]
  %4 = arith.addi %2, %3 : i16
  return %4 : i16
}
}

// -----

// The index at the join can be anything. Its finite predecessor alone
// would register the adjacent table under a second owner.
module attributes {z.version = 5 : i32, z.entry = @start,
    z.bytes = dense<[5, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0]> : tensor<14xi8>} {
// CHECK-LABEL: func.func @start
func.func @start() -> i16 {
  %zero = arith.constant 0 : i16
  %two = arith.constant 2 : i16
  %base = arith.constant 1000 : i16
  %adjacent = arith.constant 1004 : i16
  %small = z.random %two
  %coin = z.random %two
  %branch = arith.cmpi eq, %coin, %two : i16
  cf.cond_br %branch, ^join(%small : i16), ^other
^join(%index: i16):
  %read = z.loadw %base[%index]
  z.storew %read, %base[%index]
  // CHECK: z.loadw{{.*}}z.out = [#z.numbers<0>]
  %other = z.loadw %adjacent[%zero]
  return %other : i16
^other:
  %any = z.loadw %zero[%zero]
  cf.br ^join(%any : i16)
}
}

// -----

// Both incoming values must reach the cycle before widening the sum.
module attributes {z.version = 5 : i32, z.entry = @start,
    z.bytes = dense<[5, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0]> : tensor<14xi8>} {
// CHECK-LABEL: func.func @start
func.func @start() -> i16 {
  %zero = arith.constant 0 : i16
  %one = arith.constant 1 : i16
  %seven = arith.constant 7 : i16
  %a = z.loadb %zero[%zero]
  %b = z.loadb %one[%zero]
  %branch = arith.cmpi eq, %a, %one : i16
  cf.cond_br %branch, ^step(%one : i16), ^more
^step(%n: i16):
  // CHECK: arith.addi{{.*}}z.out = [#z.range<1 to 511 by 1>]
  %inc = arith.addi %n, %one : i16
  %next = arith.andi %inc, %seven : i16
  %end = arith.cmpi eq, %next, %zero : i16
  cf.cond_br %end, ^exit, ^step(%next : i16)
^more:
  %sum = arith.addi %a, %b : i16
  cf.br ^step(%sum : i16)
^exit:
  return %inc : i16
}
}

// -----

// The two calls read different versions of the same word. The first access
// inside the callee is shared, while each caller gets its own return value.
module attributes {z.entry = @init, z.version = 3 : i32,
    z.bytes = dense<0> : tensor<256xi8>} {
// CHECK-LABEL: func.func @init
// CHECK: z.storew {{.*}}z.start_address = 80
// CHECK: z.storew {{.*}}z.start_address = 100
// CHECK: z.storew {{.*}}z.start_address = 106
// CHECK: z.random
// CHECK-NOT: z.start_address
// CHECK: return
func.func @init() -> i16 {
  %zero = arith.constant 0 : i16
  %slot = arith.constant 80 : i16
  %base = arith.constant 100 : i16
  z.storew %base, %slot[%zero]
  %x = func.call @alloc(%slot) : (i16) -> i16
  z.storew %base, %x[%zero]
  %y = func.call @alloc(%slot) : (i16) -> i16
  z.storew %base, %y[%zero]
  %unknown = z.random %base
  z.storew %zero, %unknown[%zero]
  return %zero : i16
}
// CHECK-LABEL: func.func @alloc
// CHECK: z.loadw {{.*}}z.start_address = 80
func.func @alloc(%p: i16) -> i16 {
  %zero = arith.constant 0 : i16
  %six = arith.constant 6 : i16
  %old = z.loadw %p[%zero]
  %next = arith.addi %old, %six : i16
  z.storew %next, %p[%zero]
  return %old : i16
}
}

// -----

// Even offsets survive wrap, including when a negative stride is added.
// CHECK-LABEL: func.func @wrapped
module attributes {z.version = 3 : i32, z.entry = @wrapped} {
func.func @wrapped() -> i16 {
  %six = arith.constant 6 : i16
  %one = arith.constant 1 : i16
  %index = z.get 16
  // CHECK: arith.muli{{.*}}z.out = [#z.range<-32768 to 32766 by 2>]
  %offset = arith.muli %index, %six : i16
  // CHECK: arith.subi{{.*}}z.out = [#z.range<-32767 to 32767 by 2>]
  %prev = arith.subi %offset, %one : i16
  // CHECK: arith.addi{{.*}}z.out = [#z.range<-32768 to 32766 by 2>]
  %next = arith.addi %prev, %one : i16
  return %next : i16
}
}

// -----

// The same index copies each field to its counterpart. Independent indices
// with the same range must admit either source field.
module attributes {z.version = 3 : i32, z.entry = @start,
    z.bytes = dense<[3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0]> : tensor<14xi8>} {
// CHECK-LABEL: func.func @start
// PROVEN-LABEL: func.func @start
func.func @start() -> i16 {
  %one = arith.constant 1 : i16
  %two = arith.constant 2 : i16
  %src = arith.constant 1000 : i16
  %dst = arith.constant 1100 : i16
  %other = arith.constant 1200 : i16
  %a = arith.constant 257 : i16
  %b = arith.constant 512 : i16
  z.storew %a, %src[%one]
  z.storew %b, %src[%two]
  %i = z.random %two
  %j = z.random %two
  %word = z.loadw %src[%i]
  cf.br ^copy_fields
^copy_fields:
  z.storew %word, %dst[%i]
  z.storew %word, %other[%j]
  // CHECK: z.loadw{{.*}}z.out = [#z.numbers<0, 257>]
  // PROVEN: z.loadw{{.*}}z.out = [#z.numbers<0, 257>]
  %first = z.loadw %dst[%one]
  // CHECK: z.loadw{{.*}}z.out = [#z.numbers<0, 512>]
  %second = z.loadw %dst[%two]
  // CHECK: z.loadw{{.*}}z.out = [#z.numbers<0, 257, 512>]
  %either = z.loadw %other[%one]
  %bytes = arith.constant 1300 : i16
  %copy = arith.constant 1400 : i16
  z.storeb %one, %bytes[%one]
  z.storeb %two, %bytes[%two]
  %byte = z.loadb %bytes[%i]
  z.storeb %byte, %copy[%i]
  // CHECK: z.loadb{{.*}}z.out = [#z.numbers<0, 1>]
  %low = z.loadb %copy[%one]
  // CHECK: z.loadb{{.*}}z.out = [#z.numbers<0, 2>]
  %high = z.loadb %copy[%two]
  return %either : i16
}
}

// -----

// A successful store constrains the same pointer only on dominated paths.
module attributes {z.version = 3 : i32, z.entry = @writable,
    z.dynamic_end = 128 : i32, z.static_end = 512 : i32} {
// CHECK-LABEL: func.func @writable
// PROVEN-LABEL: func.func @writable
func.func @writable() -> i16 {
  %zero = arith.constant 0 : i16
  %two = arith.constant 2 : i16
  %p = z.loadw %zero[%zero]
  %choice = z.loadw %zero[%two]
  %test = arith.cmpi eq, %choice, %zero : i16
  cf.cond_br %test, ^write, ^join
^write:
  // CHECK: z.storew{{.*}}z.in = [#z.numbers<0>, #z.range<-4 to 122 by 1>, #z.numbers<2>]
  // PROVEN: z.storew{{.*}}z.in = [#z.numbers<0>, #z.range<-4 to 122 by 1>, #z.numbers<2>]
  z.storew %zero, %p[%two]
  // CHECK: z.loadb{{.*}}z.in = [#z.range<0 to 122 by 1>, #z.numbers<0>]
  %byte = z.loadb %p[%zero]
  cf.br ^join
^join:
  // CHECK: z.loadw{{.*}}z.in = [#z.range<0 to 510 by 1>, #z.numbers<0>]
  %word = z.loadw %p[%zero]
  // CHECK: z.storeb{{.*}}z.in = [#z.numbers<0>, #z.numbers<2>, #z.range<-2 to 125 by 1>]
  z.storeb %zero, %two[%choice]
  return %word : i16
}
}

// -----

// Each incoming path must define the whole field through the same pointer.
module attributes {z.version = 3 : i32, z.entry = @fields} {
// CHECK-LABEL: func.func @fields
func.func @fields() -> i16 {
  %zero = arith.constant 0 : i16
  %one = arith.constant 1 : i16
  %a = arith.constant 1000 : i16
  %b = arith.constant 1100 : i16
  %p = z.loadw %zero[%one]
  %choice = z.loadw %zero[%zero]
  %test = arith.cmpi eq, %choice, %zero : i16
  cf.cond_br %test, ^left, ^right
^left:
  z.storew %a, %p[%zero]
  z.storew %one, %p[%one]
  cf.br ^join
^right:
  z.storew %b, %p[%zero]
  cf.br ^join
^join:
  // CHECK: z.loadw{{.*}}z.out = [#z.numbers<1000, 1100>]
  %ptr = z.loadw %p[%zero]
  // CHECK-NEXT: z.loadw{{.*}}{z.in = [unit, #z.numbers<1>]}
  %partial = z.loadw %p[%one]
  // CHECK-NEXT: z.storeb
  z.storeb %one, %p[%one]
  // CHECK-NEXT: z.loadw{{.*}}{z.in = [unit, #z.numbers<0>]}
  %overlap = z.loadw %p[%zero]
  // CHECK: z.loadb{{.*}}z.in = [#z.numbers<1000, 1100>, #z.numbers<0>]
  %byte = z.loadb %ptr[%zero]
  return %byte : i16
}
}

// -----

// The store on the back edge targets the previous iteration's base.
module attributes {z.version = 3 : i32, z.entry = @moving} {
// CHECK-LABEL: func.func @moving
func.func @moving() -> i16 {
  %zero = arith.constant 0 : i16
  %one = arith.constant 1 : i16
  %p = z.loadw %zero[%one]
  z.storew %one, %p[%zero]
  cf.br ^head(%p : i16)
^head(%cursor: i16):
  // CHECK: z.loadw{{.*}}{z.in = [unit, #z.numbers<0>]}
  %next = z.loadw %cursor[%zero]
  z.storew %one, %cursor[%zero]
  %more = arith.cmpi ne, %next, %zero : i16
  cf.cond_br %more, ^head(%next : i16), ^done
^done:
  return %next : i16
}
}

// -----

// Formal fields and returned arguments are instantiated at each call site.
module attributes {z.version = 3 : i32, z.entry = @caller} {
// CHECK-LABEL: func.func @caller
func.func @caller() -> i16 {
  %zero = arith.constant 0 : i16
  %one = arith.constant 1 : i16
  %two = arith.constant 2 : i16
  %a = arith.constant 1000 : i16
  %b = arith.constant 2000 : i16
  %p = z.loadw %zero[%one]
  %slot = arith.addi %p, %two : i16
  %x = func.call @put(%p, %a) : (i16, i16) -> i16
  // CHECK: call @fetch{{.*}}z.out = [#z.numbers<1000>]
  %first = func.call @fetch(%slot) : (i16) -> i16
  // CHECK: call @put{{.*}}z.out = [#z.numbers<2000>]
  %y = func.call @put(%p, %b) : (i16, i16) -> i16
  // CHECK: z.loadw{{.*}}z.out = [#z.numbers<2000>]
  %written = z.loadw %slot[%zero]
  // CHECK: call @fetch{{.*}}z.out = [#z.numbers<2000>]
  %second = func.call @fetch(%slot) : (i16) -> i16
  // CHECK: z.loadb{{.*}}z.in = [#z.numbers<1000>, #z.numbers<0>]
  %byte = z.loadb %first[%zero]
  %maybe = func.call @conditional(%p, %a) : (i16, i16) -> i16
  // CHECK: z.loadw{{.*}}{z.in = [unit, #z.numbers<1>]}
  %unknown = z.loadw %p[%one]
  return %second : i16
}
func.func @put(%p: i16, %value: i16) -> i16 {
  %one = arith.constant 1 : i16
  cf.br ^write
^write:
  z.storew %value, %p[%one]
  return %value : i16
}
func.func @fetch(%slot: i16) -> i16 {
  %zero = arith.constant 0 : i16
  %loaded = z.loadw %slot[%zero]
  return %loaded : i16
}
func.func @conditional(%p: i16, %value: i16) -> i16 {
  %one = arith.constant 1 : i16
  %test = arith.cmpi eq, %p, %value : i16
  cf.cond_br %test, ^write, ^done
^write:
  z.storew %value, %p[%one]
  cf.br ^done
^done:
  return %value : i16
}
}

// -----

// A loop-invariant field can have definitions both before and inside a loop.
module attributes {z.version = 3 : i32, z.entry = @stable} {
// CHECK-LABEL: func.func @stable
func.func @stable() -> i16 {
  %zero = arith.constant 0 : i16
  %one = arith.constant 1 : i16
  %alias = arith.constant -32768 : i16
  %a = arith.constant 1000 : i16
  %b = arith.constant 1100 : i16
  %p = z.loadw %zero[%one]
  z.storew %a, %p[%alias]
  cf.br ^head
^head:
  // CHECK: z.loadw{{.*}}z.out = [#z.numbers<1000, 1100>]
  %next = z.loadw %p[%zero]
  z.storew %b, %p[%zero]
  %more = arith.cmpi ne, %next, %b : i16
  cf.cond_br %more, ^head, ^done
^done:
  return %next : i16
}
}

// -----

// A stored pointer survives a reload. A callee writes through the displaced
// pointer on every normal exit, even when other fields may also change.
module attributes {z.version = 3 : i32, z.entry = @relative, z.dynamic_end = 1024 : i32} {
// CHECK-LABEL: func.func @relative
func.func @relative() -> i16 {
  %zero = arith.constant 0 : i16
  %one = arith.constant 1 : i16
  %slot = arith.constant 128 : i16
  %p = z.loadw %zero[%one]
  z.storew %p, %slot[%zero]
  %q = z.loadw %slot[%zero]
  %next = arith.addi %one, %q : i16
  %r = func.call @update(%next) : (i16) -> i16
  // CHECK: z.loadw{{.*}}z.in = [#z.range<-3 to 1019 by 1>, #z.numbers<0>]
  %word = z.loadw %p[%zero]
  return %word : i16
}
func.func @update(%ptr: i16) -> i16 {
  %one = arith.constant 1 : i16
  z.storew %one, %ptr[%one]
  %check = arith.cmpi eq, %ptr, %one : i16
  cf.cond_br %check, ^extra, ^exit
^extra:
  %two = arith.constant 2 : i16
  z.storew %one, %ptr[%two]
  cf.br ^exit
^exit:
  return %one : i16
}
}

// -----

// A reaching word can resolve a dispatch. An indirect call may clobber
// that word even when the same pointer is used again.
module attributes {z.version = 3 : i32, z.entry = @invoke} {
// CHECK-LABEL: func.func @invoke
func.func @invoke() -> i16 {
  %zero = arith.constant 0 : i16
  %one = arith.constant 1 : i16
  %target = arith.constant 1000 : i16
  %p = z.loadw %zero[%one]
  z.storew %target, %p[%zero]
  %address = z.loadw %p[%zero]
  // CHECK: z.dispatch{{.*}} [@handler] complete
  %x = z.dispatch %address() []
  z.storew %target, %p[%zero]
  %unknown = z.loadw %zero[%zero]
  %y = z.dispatch %unknown() []
  // CHECK: z.loadw{{.*}}{z.in = [unit, #z.numbers<0>]}
  %after = z.loadw %p[%zero]
  return %after : i16
}
func.func @handler() -> i16 attributes {z.address = 2000 : i32} {
  %done = arith.constant 1 : i16
  return %done : i16
}
}

// -----

// Two pushes and a pull through a symbolic free count. A second pull reads
// the older slot. A byte write may overlap the older slot.
module attributes {z.version = 6 : i32, z.entry = @user_stack} {
// CHECK-LABEL: func.func @user_stack
func.func @user_stack() -> i16 {
  %zero = arith.constant 0 : i16
  %one = arith.constant 1 : i16
  %two = arith.constant 2 : i16
  %stack = arith.constant 512 : i16
  %a = arith.constant 1000 : i16
  %b = arith.constant 2000 : i16
  %n = z.loadb %zero[%zero]
  %free = arith.addi %n, %two : i16
  z.storew %a, %stack[%free]
  %f1 = arith.subi %free, %one : i16
  z.storew %f1, %stack[%zero]
  %next = z.loadw %stack[%zero]
  z.storew %b, %stack[%next]
  %f2 = arith.subi %next, %one : i16
  z.storew %f2, %stack[%zero]
  %before = z.loadw %stack[%zero]
  %top = arith.addi %before, %one : i16
  z.storew %top, %stack[%zero]
  // CHECK: z.loadw{{.*}}z.out = [#z.numbers<2000>]
  %second = z.loadw %stack[%top]
  %after = z.loadw %stack[%zero]
  %older = arith.addi %after, %one : i16
  z.storew %older, %stack[%zero]
  // CHECK: z.loadw{{.*}}z.out = [#z.numbers<1000>]
  %first = z.loadw %stack[%older]
  // CHECK: z.loadb{{.*}}z.in = [#z.numbers<1000>, #z.numbers<2000>]
  %byte = z.loadb %first[%second]
  %four = arith.constant 4 : i16
  z.storeb %byte, %stack[%four]
  z.storew %older, %stack[%zero]
  // CHECK: z.loadw{{.*}}z.in = [#z.numbers<512>, #z.range<2 to 257 by 1>]}
  %unknown = z.loadw %stack[%older]
  return %unknown : i16
}
}

// -----

// Both zero and -32768 address the header in the 16-bit ring.
module attributes {z.version = 6 : i32, z.entry = @wrapped_pull} {
// CHECK-LABEL: func.func @wrapped_pull
func.func @wrapped_pull() -> i16 {
  %zero = arith.constant 0 : i16
  %one = arith.constant 1 : i16
  %stack = arith.constant 512 : i16
  %p = arith.constant 1000 : i16
  %free = z.loadw %stack[%zero]
  z.storew %p, %stack[%free]
  %less = arith.subi %free, %one : i16
  z.storew %less, %stack[%zero]
  %n = z.loadw %stack[%zero]
  %index = arith.addi %n, %one : i16
  z.storew %index, %stack[%zero]
  // CHECK: z.loadw{{.*}}z.out = [#z.numbers<-32768, 0, 1000>]
  %value = z.loadw %stack[%index]
  return %value : i16
}
}

// -----

// A reduction consumes two values passed on its caller's user stack.
module attributes {z.version = 6 : i32, z.entry = @push_two} {
// CHECK-LABEL: func.func @push_two
func.func @push_two() -> i16 {
  %zero = arith.constant 0 : i16
  %one = arith.constant 1 : i16
  %two = arith.constant 2 : i16
  %stack = arith.constant 512 : i16
  %a = arith.constant 1000 : i16
  %b = arith.constant 2000 : i16
  %fn = arith.constant 100 : i16
  %n = z.loadb %zero[%one]
  %free = arith.addi %n, %two : i16
  z.storew %a, %stack[%free]
  %second = arith.subi %free, %one : i16
  z.storew %second, %stack[%zero]
  z.storew %b, %stack[%second]
  %last = arith.subi %second, %one : i16
  z.storew %last, %stack[%zero]
  // CHECK: z.dispatch{{.*}} [@pop_two] complete {{.*}}z.out = [#z.numbers<1000>]
  %result = z.dispatch %fn() []
  return %result : i16
}
// CHECK-LABEL: func.func @pop_two
func.func @pop_two() -> i16 attributes {z.address = 400 : i32} {
  %zero = arith.constant 0 : i16
  %one = arith.constant 1 : i16
  %stack = arith.constant 512 : i16
  %free = z.loadw %stack[%zero]
  %top = arith.addi %free, %one : i16
  z.storew %top, %stack[%zero]
  // CHECK: z.loadw{{.*}}z.out = [#z.numbers<2000>]
  %b = z.loadw %stack[%top]
  %after = z.loadw %stack[%zero]
  %next = arith.addi %after, %one : i16
  z.storew %next, %stack[%zero]
  // CHECK: z.loadw{{.*}}z.out = [#z.numbers<1000>]
  %a = z.loadw %stack[%next]
  return %a : i16
}
}

// -----

// A second call with a byte overwrite invalidates the incoming word.
module attributes {z.version = 6 : i32, z.entry = @mixed} {
func.func @mixed() -> i16 {
  %zero = arith.constant 0 : i16
  %one = arith.constant 1 : i16
  %two = arith.constant 2 : i16
  %stack = arith.constant 512 : i16
  %p = arith.constant 1000 : i16
  %n = z.loadb %zero[%zero]
  %slot = arith.addi %n, %one : i16
  z.storew %p, %stack[%slot]
  z.storew %n, %stack[%zero]
  %first = func.call @pull() : () -> i16
  z.storew %p, %stack[%slot]
  z.storeb %zero, %stack[%two]
  z.storew %n, %stack[%zero]
  %second = func.call @pull() : () -> i16
  return %second : i16
}
// CHECK-LABEL: func.func @pull
func.func @pull() -> i16 {
  %zero = arith.constant 0 : i16
  %one = arith.constant 1 : i16
  %stack = arith.constant 512 : i16
  %free = z.loadw %stack[%zero]
  %top = arith.addi %free, %one : i16
  z.storew %top, %stack[%zero]
  // CHECK: z.loadw{{.*}}z.in = [#z.numbers<512>, unit]}
  %v = z.loadw %stack[%top]
  return %v : i16
}
}
