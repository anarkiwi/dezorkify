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
