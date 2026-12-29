// The two reads of global 16 have different input annotations. Global 17 can
// hold the same numbers, but was set from an independent source.
module attributes {z.version = 3 : i32, z.entry = @start,
    z.bytes = dense<[3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0]> : tensor<14xi8>} {
func.func @start() -> i16 {
  %two = arith.constant 2 : i16
  %a = z.random %two
  %b = z.random %two
  z.set 16, %a
  z.set 17, %b
  %first = z.get 16 {z.out = [#z.numbers<7>]}
  %test = arith.cmpi eq, %first, %two : i16
  cf.cond_br %test, ^yes, ^no
^yes:
  %second = z.get 16 {z.never}
  %other = z.get 17
  // CHECK: arith.subi{{.*}}z.in = [#z.numbers<2>, #z.numbers<1, 2>]
  %different = arith.subi %second, %other : i16
  return %different : i16
^no:
  return %first : i16
}
}

// -----

// Two token records, with a signed count in the default dictionary.
module attributes {z.version = 5 : i32, z.entry = @lex,
    z.dynamic_end = 96 : i32, z.static_end = 116 : i32,
    z.bytes = dense<[
        5, 0, 0, 0, 0, 0, 0, 0, 0, 96, 0, 0, 0, 64, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        8, 0, 0, 0, 0, 0, 0, 0, 0, 0, 2, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 1, 0, 0, 17, 0, 0, 1, 0, 0, 0, 0, 0,
        0, 8, -1, -2, 0, 6, 0, 1]> : tensor<104xi8>} {
// CHECK-LABEL: func.func @lex
func.func @lex() -> i16 {
  %text = arith.constant 64 : i16
  %parse = arith.constant 74 : i16
  %zero = arith.constant 0 : i16
  %one = arith.constant 1 : i16
  %three = arith.constant 3 : i16
  %alt = arith.constant 84 : i16
  %other = arith.constant 90 : i16
  %dict = arith.constant 100 : i16
  %false = arith.constant false
  %key, %late = z.line %text, %parse, %zero, %false
  // CHECK: z.loadb{{.*}}z.out = [#z.numbers<0, 1, 2>]
  %count = z.loadb %parse[%one]
  // CHECK: z.loadw{{.*}}z.out = [#z.numbers<0, 100, 108>]
  %first = z.loadw %parse[%one]
  // CHECK: z.loadw{{.*}}z.out = [#z.numbers<0, 100, 108>]
  %second = z.loadw %parse[%three]
  // Unknown tokens with the keep flag preserve the previous entry.
  z.sys "tokenise"(%text, %alt, %dict, %one) reads writes
  // CHECK: z.loadw{{.*}}z.out = [#z.numbers<17, 104>]
  %custom = z.loadw %alt[%one]
  // The stride of a mutable dictionary may change.
  z.sys "tokenise"(%text, %other, %text) reads writes
  // CHECK: z.loadw{{.*}}{z.in = [#z.numbers<90>, #z.numbers<1>]}
  %unknown = z.loadw %other[%one]
  return %second : i16
}
}

// -----

// An input-dependent capacity preserves dictionary alignment. A byte edit
// can invalidate one record without destroying the other addresses.
module attributes {z.version = 5 : i32, z.entry = @edited,
    z.dynamic_end = 96 : i32, z.static_end = 112 : i32,
    z.bytes = dense<[
        5, 0, 0, 0, 0, 0, 0, 0, 0, 96, 0, 0, 0, 64, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        8, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 6, 0, 2]> : tensor<100xi8>} {
// CHECK-LABEL: func.func @edited
func.func @edited() -> i16 {
  %text = arith.constant 64 : i16
  %parse = arith.constant 74 : i16
  %zero = arith.constant 0 : i16
  %one = arith.constant 1 : i16
  %three = arith.constant 3 : i16
  %head = arith.constant 12 : i16
  %cap = z.loadb %head[%zero]
  z.storeb %cap, %parse[%zero]
  // CHECK: z.sys{{.*}}z.assumes = ["BOUNDS"]
  z.sys "tokenise"(%text, %parse) reads writes
  z.storeb %one, %parse[%three]
  // CHECK: z.loadw{{.*}}{z.in = [#z.numbers<74>, #z.numbers<1>]}
  %edited = z.loadw %parse[%one]
  // CHECK: z.loadw{{.*}}z.out = [#z.numbers<0, 100, 106>]
  %other = z.loadw %parse[%three]
  return %other : i16
}
}

// -----

// Version and interpreter flags share a header word. A predicate separates
// the false return from an odd cursor even after it has widened.
module attributes {z.version = 3 : i32, z.entry = @read, z.dynamic_end = 128 : i32,
    z.bytes = dense<[3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, -128]> : tensor<16xi8>} {
// CHECK-LABEL: func.func @read
func.func @read() -> i16 {
  %zero = arith.constant 0 : i16
  %one = arith.constant 1 : i16
  %two = arith.constant 2 : i16
  // CHECK: z.loadw{{.*}}z.out = [#z.range<768 to 1023 by 1>]
  %header = z.loadw %zero[%zero]
  %any = z.loadw %zero[%one]
  %even = arith.muli %any, %two : i16
  %odd = arith.addi %even, %one : i16
  %choose = arith.cmpi eq, %header, %any : i16
  cf.cond_br %choose, ^test(%odd : i16), ^test(%zero : i16)
^test(%ptr: i16):
  %empty = arith.cmpi eq, %ptr, %zero : i16
  cf.cond_br %empty, ^none, ^some
^some:
  // CHECK: return {{.*}}z.in = [#z.range<-32767 to 32767 by 2>]
  return %ptr : i16
^none:
  return %zero : i16
}
}

// -----

// A byte count bounds the number of advances of an independent cursor.
module attributes {z.version = 3 : i32, z.entry = @walk,
    z.bytes = dense<[3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0]> : tensor<14xi8>} {
// CHECK-LABEL: func.func @walk
func.func @walk() -> i16 {
  %zero = arith.constant 0 : i16
  %one = arith.constant 1 : i16
  %two = arith.constant 2 : i16
  %count = z.loadb %zero[%zero]
  %start = z.loadb %zero[%one]
  cf.br ^test(%count, %start : i16, i16)
^test(%left: i16, %cursor: i16):
  %less = arith.subi %left, %one : i16
  %done = arith.cmpi slt, %less, %zero : i16
  cf.cond_br %done, ^end, ^body
^body:
  // CHECK: arith.addi{{.*}}z.in = [#z.range<0 to 765 by 1>, #z.numbers<2>]
  %next = arith.addi %cursor, %two : i16
  cf.br ^test(%less, %next : i16, i16)
^end:
  return %cursor : i16
}
}

// -----

// Fixed scans stop at the first match. Mutable tables preserve stride and
// allow a miss. A zero stride repeatedly checks the same address.
module attributes {z.version = 6 : i32, z.entry = @find,
    z.dynamic_end = 96 : i32, z.static_end = 112 : i32,
    z.bytes = dense<[
        6, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 64, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 1, 0, 2, 0, 1]> : tensor<102xi8>} {
// CHECK-LABEL: func.func @find
func.func @find() -> i16 {
  %fixed = arith.constant 96 : i16
  %mutable = arith.constant 80 : i16
  %zero = arith.constant 0 : i16
  %one = arith.constant 1 : i16
  %count = arith.constant 3 : i16
  %words = arith.constant 130 : i16
  %stride = arith.constant 4 : i16
  %key = z.loadw %zero[%zero]
  // CHECK: z.scan{{.*}}z.out = [#z.numbers<96>]
  %found = z.scan %one, %fixed, %count, %words
  // CHECK: z.scan{{.*}}z.out = [#z.numbers<0, 96, 98>]
  %any = z.scan %key, %fixed, %count, %words
  // CHECK: z.scan{{.*}}z.out = [#z.numbers<0, 80, 84, 88>]
  %possible = z.scan %key, %mutable, %count, %stride
  // CHECK: z.scan{{.*}}z.out = [#z.numbers<0, 80>]
  %same = z.scan %key, %mutable, %count, %zero
  // CHECK: z.scan{{.*}}z.out = [#z.numbers<0>]
  %empty = z.scan %key, %mutable, %zero, %stride
  %large = arith.constant 256 : i16
  // CHECK: z.scan{{.*}}z.out = [#z.numbers<0>]
  %impossible = z.scan %large, %mutable, %count, %stride
  // CHECK: z.scan{{.*}}z.out = [#z.numbers<97>]
  %byte = z.scan %one, %fixed, %count, %one
  return %found : i16
}
}

// -----

// A clearing copy with an unconstrained even byte count can cross the
// dynamic boundary. Its own table changes, an unrelated table stays apart.
module attributes {z.version = 6 : i32, z.entry = @clear,
    z.dynamic_end = 256 : i32, z.static_end = 512 : i32,
    z.bytes = dense<1> : tensor<114xi8>} {
// CHECK-LABEL: func.func @clear
func.func @clear() -> i16 {
  %zero = arith.constant 0 : i16
  %two = arith.constant 2 : i16
  %value = arith.constant 7 : i16
  %table = arith.constant 96 : i16
  %other = arith.constant 112 : i16
  %count = z.loadw %zero[%zero]
  %size = arith.muli %count, %two : i16
  z.storew %value, %table[%zero]
  // CHECK: z.copy{{.*}}z.apart = [#z.numbers<96>, unit, unit], z.assumes = ["BOUNDS"]
  z.copy %table, %zero, %size
  // CHECK: z.loadw{{.*}}z.out = [#z.numbers<0, 7, 257>]
  %own = z.loadw %table[%zero]
  // CHECK: z.loadw{{.*}}z.out = [#z.numbers<257>]
  %separate = z.loadw %other[%zero]
  return %own : i16
}
}
