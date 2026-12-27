// RUN: mlir-opt --int-range-optimizations | FileCheck

// Each function tests the least and the greatest value of a range, which can be, and the values beyond
// it, which cannot.
module attributes {z.version = 3 : i32} {

// CHECK-LABEL: @byte
func.func @byte(%a: i16) -> (i1, i1) {
  // CHECK: %[[OPEN:.*]] = arith.cmpi
  // CHECK: return %[[OPEN]], %true
  %most = arith.constant 254 : i16
  %past = arith.constant 255 : i16
  %0 = z.loadb %a[%a]
  %1 = arith.cmpi ule, %0, %most : i16
  %2 = arith.cmpi ule, %0, %past : i16
  return %1, %2 : i1, i1
}

// CHECK-LABEL: @object
func.func @object(%a: i16) -> (i1, i1, i1) {
  // CHECK: return %true{{.*}}, %true{{.*}}, %true
  %most = arith.constant 255 : i16
  %0 = z.parent %a
  %1 = z.sibling %a
  %2 = z.child %a
  %3 = arith.cmpi ule, %0, %most : i16
  %4 = arith.cmpi ule, %1, %most : i16
  %5 = arith.cmpi ule, %2, %most : i16
  return %3, %4, %5 : i1, i1, i1
}

// CHECK-LABEL: @small
func.func @small(%a: i16, %stop: i1) -> (i1, i1, i1, i1, i1) {
  // CHECK: return %true{{.*}}, %true{{.*}}, %true{{.*}}, %true{{.*}}, %true
  %c7 = arith.constant 7 : i16
  %c63 = arith.constant 63 : i16
  %c64 = arith.constant 64 : i16
  %c255 = arith.constant 255 : i16
  %0 = z.arguments
  %1 = z.propnext %a[%a]
  %2 = z.proplen %a
  %3, %late = z.key %a, %stop
  %4, %late_too = z.line %a, %a, %a, %stop
  %5 = arith.cmpi ule, %0, %c7 : i16
  %6 = arith.cmpi ule, %1, %c63 : i16
  %7 = arith.cmpi ule, %2, %c64 : i16
  %8 = arith.cmpi ule, %3, %c255 : i16
  %9 = arith.cmpi ule, %4, %c255 : i16
  return %5, %6, %7, %8, %9 : i1, i1, i1, i1, i1
}

// CHECK-LABEL: @small_properties
func.func @small_properties(%a: i16) -> (i1, i1, i1, i1) {
  // CHECK: %[[NUMBER:.*]] = arith.cmpi
  // CHECK: %[[SIZE:.*]] = arith.cmpi
  // CHECK: return %true{{.*}}, %true{{.*}}, %[[NUMBER]], %[[SIZE]]
  %number = arith.constant 31 : i16
  %size = arith.constant 8 : i16
  %0 = z.propnext %a[%a]
  %1 = z.proplen %a
  %2 = arith.cmpi ule, %0, %number : i16
  %3 = arith.cmpi ule, %1, %size : i16
  %4 = arith.cmpi ult, %0, %number : i16
  %5 = arith.cmpi ult, %1, %size : i16
  return %2, %3, %4, %5 : i1, i1, i1, i1
}

// CHECK-LABEL: @random
func.func @random(%a: i16) -> (i1, i1, i1, i1, i1) {
  // CHECK: %[[ONE:.*]] = arith.cmpi eq
  // CHECK: %[[TEN:.*]] = arith.cmpi eq
  // CHECK: %[[ZERO:.*]] = arith.cmpi eq
  // CHECK: return %true{{.*}}, %true{{.*}}, %[[ONE]], %[[TEN]], %[[ZERO]]
  %c0 = arith.constant 0 : i16
  %c1 = arith.constant 1 : i16
  %c10 = arith.constant 10 : i16
  %0 = z.random %c10
  %1 = arith.cmpi sge, %0, %c1 : i16
  %2 = arith.cmpi sle, %0, %c10 : i16
  %3 = arith.cmpi eq, %0, %c1 : i16
  %4 = arith.cmpi eq, %0, %c10 : i16
  // A range that can be 0 or less gives 0 too.
  %5 = z.random %a
  %6 = arith.cmpi eq, %5, %c0 : i16
  return %1, %2, %3, %4, %6 : i1, i1, i1, i1, i1
}

// CHECK-LABEL: @seed
func.func @seed() -> i16 {
  // CHECK: %[[NONE:.*]] = arith.constant 0
  // CHECK: return %[[NONE]]
  %c-5 = arith.constant -5 : i16
  %0 = z.random %c-5
  return %0 : i16
}

// CHECK-LABEL: @div
func.func @div(%a: i16, %b: i16) -> (i1, i1, i1, i1, i1) {
  // CHECK: %[[LEAST:.*]] = arith.cmpi eq
  // CHECK: %[[MOST:.*]] = arith.cmpi eq
  // CHECK: %[[OPEN:.*]] = arith.cmpi sle
  // CHECK: return %true{{.*}}, %true{{.*}}, %[[LEAST]], %[[MOST]], %[[OPEN]]
  %c10 = arith.constant 10 : i16
  %least = arith.constant -3276 : i16
  %most = arith.constant 3276 : i16
  %c255 = arith.constant 255 : i16
  %0 = z.div %a, %c10
  %1 = arith.cmpi sge, %0, %least : i16
  %2 = arith.cmpi sle, %0, %most : i16
  %3 = arith.cmpi eq, %0, %least : i16
  %4 = arith.cmpi eq, %0, %most : i16
  // A divisor that can be negative.
  %5 = z.loadb %a[%a]
  %6 = z.div %5, %b
  %7 = z.div %6, %b
  %8 = arith.cmpi sle, %7, %c10 : i16
  return %1, %2, %3, %4, %8 : i1, i1, i1, i1, i1
}

// CHECK-LABEL: @div_by_a_byte
func.func @div_by_a_byte(%a: i16) -> (i1, i1, i1, i1) {
  // CHECK: %[[LEAST:.*]] = arith.cmpi eq
  // CHECK: %[[MOST:.*]] = arith.cmpi eq
  // CHECK: return %true{{.*}}, %true{{.*}}, %[[LEAST]], %[[MOST]]
  %c1 = arith.constant 1 : i16
  %c-100 = arith.constant -100 : i16
  %c155 = arith.constant 155 : i16
  %0 = z.loadb %a[%a]
  %1 = arith.addi %0, %c-100 : i16
  %2 = z.random %c155
  %3 = z.div %1, %2
  %4 = arith.cmpi sge, %3, %c-100 : i16
  %5 = arith.cmpi sle, %3, %c155 : i16
  %6 = arith.cmpi eq, %3, %c-100 : i16
  %7 = arith.cmpi eq, %3, %c155 : i16
  return %4, %5, %6, %7 : i1, i1, i1, i1
}

// CHECK-LABEL: @rem
func.func @rem(%a: i16, %b: i16) -> (i1, i1, i1, i1, i1, i1) {
  // CHECK: %[[LEAST:.*]] = arith.cmpi eq
  // CHECK: %[[MOST:.*]] = arith.cmpi eq
  // CHECK: return %true{{.*}}, %true{{.*}}, %[[LEAST]], %[[MOST]], %true{{.*}}, %true
  %c-6 = arith.constant -6 : i16
  %c6 = arith.constant 6 : i16
  %c7 = arith.constant 7 : i16
  %c-7 = arith.constant -7 : i16
  %c0 = arith.constant 0 : i16
  %c255 = arith.constant 255 : i16
  %0 = z.rem %a, %c-7
  %1 = arith.cmpi sge, %0, %c-6 : i16
  %2 = arith.cmpi sle, %0, %c6 : i16
  %3 = arith.cmpi eq, %0, %c-6 : i16
  %4 = arith.cmpi eq, %0, %c6 : i16
  // A dividend that is a byte is not passed, whatever the divisor.
  %5 = z.loadb %a[%a]
  %6 = z.rem %5, %b
  %7 = arith.cmpi sge, %6, %c0 : i16
  %8 = arith.cmpi sle, %6, %c255 : i16
  return %1, %2, %3, %4, %7, %8 : i1, i1, i1, i1, i1, i1
}

// CHECK-LABEL: @ash_reaches_both_ends
func.func @ash_reaches_both_ends(%a: i16) -> (i1, i1) {
  // CHECK: %[[LEAST:.*]] = arith.cmpi eq
  // CHECK: %[[MOST:.*]] = arith.cmpi eq
  // CHECK: return %[[LEAST]], %[[MOST]]
  %c-8 = arith.constant -8 : i16
  %c-128 = arith.constant -128 : i16
  %c127 = arith.constant 127 : i16
  %0 = z.ash %a, %c-8
  %1 = arith.cmpi eq, %0, %c-128 : i16
  %2 = arith.cmpi eq, %0, %c127 : i16
  return %1, %2 : i1, i1
}

// CHECK-LABEL: @shifts
func.func @shifts(%a: i16) -> (i1, i1, i1, i1, i1, i1, i1) {
  // CHECK: %[[UP:.*]] = arith.cmpi ule
  // CHECK: return %true{{.*}}, %true{{.*}}, %true{{.*}}, %true{{.*}}, %true{{.*}}, %true{{.*}}, %[[UP]]
  %c-8 = arith.constant -8 : i16
  %c-20 = arith.constant -20 : i16
  %least = arith.constant -32768 : i16
  %c1 = arith.constant 1 : i16
  %c-1 = arith.constant -1 : i16
  %c0 = arith.constant 0 : i16
  %c-128 = arith.constant -128 : i16
  %c127 = arith.constant 127 : i16
  %c255 = arith.constant 255 : i16
  %0 = z.lsh %a, %c-8
  %1 = arith.cmpi ule, %0, %c255 : i16
  %2 = z.ash %a, %c-8
  %3 = arith.cmpi sge, %2, %c-128 : i16
  %4 = arith.cmpi sle, %2, %c127 : i16
  %5 = z.lsh %a, %least
  %6 = arith.cmpi eq, %5, %c0 : i16
  %7 = z.ash %a, %c-20
  %8 = arith.cmpi sge, %7, %c-1 : i16
  %9 = arith.cmpi sle, %7, %c0 : i16
  %10 = z.loadb %a[%a]
  %11 = z.lsh %10, %c1
  %12 = arith.cmpi ule, %11, %c255 : i16
  return %1, %3, %4, %6, %8, %9, %12 : i1, i1, i1, i1, i1, i1, i1
}
}

module attributes {z.version = 5 : i32} {

// CHECK-LABEL: @properties
func.func @properties(%a: i16) -> (i1, i1, i1, i1) {
  // CHECK: %[[NUMBER:.*]] = arith.cmpi
  // CHECK: %[[SIZE:.*]] = arith.cmpi
  // CHECK: return %true{{.*}}, %true{{.*}}, %[[NUMBER]], %[[SIZE]]
  %number = arith.constant 63 : i16
  %size = arith.constant 64 : i16
  %0 = z.propnext %a[%a]
  %1 = z.proplen %a
  %2 = arith.cmpi ule, %0, %number : i16
  %3 = arith.cmpi ule, %1, %size : i16
  %4 = arith.cmpi ult, %0, %number : i16
  %5 = arith.cmpi ult, %1, %size : i16
  return %2, %3, %4, %5 : i1, i1, i1, i1
}
}
