// RUN: mlir-opt --cse | FileCheck

// Nothing between two loads can write to memory.
// CHECK-LABEL: @same
func.func @same(%a: i16) -> (i16, i16) {
  // CHECK: z.loadb
  // CHECK-NOT: z.loadb
  %0 = z.loadb %a[%a]
  %1 = z.arguments
  %2 = z.loadb %a[%a]
  return %0, %2 : i16, i16
}

// A global is at an address.
// CHECK-LABEL: @set_between_loads
func.func @set_between_loads(%a: i16) -> (i16, i16) {
  // CHECK: z.loadb
  // CHECK: z.set
  // CHECK: z.loadb
  %0 = z.loadb %a[%a]
  z.set 16, %a
  %1 = z.loadb %a[%a]
  return %0, %1 : i16, i16
}

// CHECK-LABEL: @store_between_gets
func.func @store_between_gets(%a: i16) -> (i16, i16) {
  // CHECK: z.get
  // CHECK: z.storew
  // CHECK: z.get
  %0 = z.get 16
  z.storew %a, %a[%a]
  %1 = z.get 16
  return %0, %1 : i16, i16
}

// Nothing uses the values, but the draw and the input change what follows.
// CHECK-LABEL: @unused
func.func @unused(%a: i16, %stop: i1) {
  // CHECK-NOT: z.loadw
  // CHECK-NOT: z.div
  // CHECK: z.random
  // CHECK: z.key
  // CHECK: z.dispatch
  %0 = z.loadw %a[%a]
  %1 = z.div %a, %a
  %2 = z.random %a
  %3, %4 = z.key %a, %stop
  %5 = z.dispatch %a() []
  return
}
