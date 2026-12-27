// RUN: mlir-opt --canonicalize | FileCheck

// CHECK-LABEL: func.func @quotients
func.func @quotients() -> (i16, i16, i16, i16) {
  // CHECK-DAG: %[[A:.*]] = arith.constant -3 : i16
  // CHECK-DAG: %[[B:.*]] = arith.constant -1 : i16
  // CHECK-DAG: %[[C:.*]] = arith.constant -32768 : i16
  // CHECK-DAG: %[[D:.*]] = arith.constant 0 : i16
  // CHECK: return %[[A]], %[[B]], %[[C]], %[[D]]
  %c-7 = arith.constant -7 : i16
  %c2 = arith.constant 2 : i16
  %least = arith.constant -32768 : i16
  %c-1 = arith.constant -1 : i16
  %0 = z.div %c-7, %c2
  %1 = z.rem %c-7, %c2
  %2 = z.div %least, %c-1
  %3 = z.rem %least, %c-1
  return %0, %1, %2, %3 : i16, i16, i16, i16
}

// CHECK-LABEL: func.func @by_nothing
func.func @by_nothing() -> (i16, i16) {
  // CHECK: z.div
  // CHECK: z.rem
  %c7 = arith.constant 7 : i16
  %c0 = arith.constant 0 : i16
  %0 = z.div %c7, %c0
  %1 = z.rem %c7, %c0
  return %0, %1 : i16, i16
}

// CHECK-LABEL: func.func @shifts
func.func @shifts() -> (i16, i16, i16, i16, i16, i16) {
  // CHECK-DAG: %[[A:.*]] = arith.constant 4095 : i16
  // CHECK-DAG: %[[B:.*]] = arith.constant -1 : i16
  // CHECK-DAG: %[[C:.*]] = arith.constant -16 : i16
  // CHECK-DAG: %[[D:.*]] = arith.constant 0 : i16
  // CHECK: return %[[A]], %[[B]], %[[C]], %[[D]], %[[B]], %[[D]]
  %c-1 = arith.constant -1 : i16
  %c4 = arith.constant 4 : i16
  %c-4 = arith.constant -4 : i16
  %c100 = arith.constant 100 : i16
  %least = arith.constant -32768 : i16
  %0 = z.lsh %c-1, %c-4
  %1 = z.ash %c-1, %c-4
  %2 = z.ash %c-1, %c4
  %3 = z.lsh %c-1, %c100
  %4 = z.ash %c-1, %least
  %5 = z.lsh %c-1, %least
  return %0, %1, %2, %3, %4, %5 : i16, i16, i16, i16, i16, i16
}
