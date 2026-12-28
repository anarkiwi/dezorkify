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
