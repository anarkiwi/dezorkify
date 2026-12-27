// RUN: mlir-opt --split-input-file --verify-diagnostics

// expected-error @below {{needs 'z.version' from 3 to 8}}
module attributes {z.version = 9 : i32} {}

// -----

// expected-error @below {{needs 'z.dynamic_end' from 0 to 65536}}
module attributes {z.dynamic_end = 65537 : i32} {}

// -----

// expected-error @below {{needs a row of bytes in 'z.bytes'}}
module attributes {z.bytes = dense<0> : tensor<4xi16>} {}

// -----

// expected-error @below {{needs a function in 'z.entry'}}
module attributes {z.entry = @absent} {}

// -----

// expected-error @below {{has no attribute 'z.other'}}
module attributes {z.other} {}

// -----

// expected-error @below {{needs a string in 'z.explicit'}}
func.func private @f() attributes {z.explicit}

// -----

// expected-error @below {{needs 'z.address' from 0 to 2147483647}}
func.func private @f() attributes {z.address = "here"}

// -----

func.func private @g()
func.func @f() {
  // expected-error @below {{needs 'z.given' from 0 to 7}}
  func.call @g() {z.given = 8 : i32} : () -> ()
  return
}

// -----

func.func @f() {
  // expected-error @below {{attribute 'variable' failed to satisfy constraint}}
  %0 = z.get 15
  return
}

// -----

func.func @f(%a: i16) {
  // expected-error @below {{attribute 'variable' failed to satisfy constraint}}
  z.set 256, %a
  return
}

// -----

func.func @f(%a: i16) {
  // expected-error @below {{gives more than 7 arguments}}
  %0 = z.dispatch %a(%a, %a, %a, %a, %a, %a, %a, %a) []
  return
}

// -----

func.func @f(%a: i16) {
  // expected-error @below {{has the target @absent, which is no function}}
  %0 = z.dispatch %a() [@absent]
  return
}

// -----

func.func @f() {
  // expected-error @below {{needs 1 operands for 'num'}}
  z.print num()
  return
}

// -----

func.func @f(%a: i16) {
  // expected-error @below {{needs 4 operands for 'table'}}
  z.print table(%a, %a)
  return
}

// -----

func.func @f() {
  // expected-error @below {{has an address if it prints 'text', and only then}}
  z.print text()
  return
}

// -----

func.func @f() {
  // expected-error @below {{must be the last operation in the parent block}}
  z.stop quit
  return
}

// -----

func.func @f(%a: i16) {
  // expected-error @below {{needs 2 facts in 'z.in'}}
  %0 = z.div %a, %a {z.in = [unit]}
  return
}

// -----

func.func @f(%a: i16) {
  // expected-error @below {{needs 1 facts in 'z.out'}}
  %0 = z.div %a, %a {z.out = [1]}
  return
}

// -----

func.func @f(%a: i16) {
  // expected-error @below {{needs no value in 'z.never'}}
  %0 = z.div %a, %a {z.never = 1}
  return
}

// -----

func.func @f(%a: i16) {
  // expected-error @below {{needs names in 'z.assumes'}}
  %0 = z.div %a, %a {z.assumes = [1]}
  return
}

// -----

func.func @f(%a: i16) {
  // expected-error @below {{needs 240 facts in 'z.globals'}}
  %0 = z.div %a, %a {z.globals = [unit]}
  return
}

// -----

func.func @f(%a: i16) {
  // expected-error @below {{needs facts in 'z.from'}}
  %0 = z.div %a, %a {z.from = [1]}
  return
}

// -----

func.func @f(%a: i16) {
  // expected-error @below {{needs ends in 'z.ends'}}
  %0 = z.div %a, %a {z.ends = [#z.numbers<1>]}
  return
}

// -----

func.func @f(%a: i16) {
  // expected-error @below {{needs facts in 'z.apart'}}
  %0 = z.div %a, %a {z.apart = [1]}
  return
}

// -----

func.func @f(%a: i16) {
  // expected-error @below {{needs 3 bytes in 'z.needs'}}
  %0 = z.div %a, %a {z.needs = array<i8: 64>}
  return
}

// -----

func.func @f(%a: i16) {
  // expected-error @below {{needs 1 bytes in 'z.needs'}}
  %0 = z.div %a, %a {z.needs = array<i8: 64, 64, 64>, z.never}
  return
}

// -----

func.func @f(%a: i16) {
  // expected-error @below {{needs 240 bytes in 'z.needs_globals'}}
  %0 = z.div %a, %a {z.needs_globals = array<i8: 64>}
  return
}

// -----

// expected-error @below {{needs lists of names in 'z.without'}}
module attributes {z.without = 1} {}
