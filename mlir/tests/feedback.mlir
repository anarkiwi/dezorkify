module attributes {z.entry = @f, z.version = 3 : i32,
    z.bytes = dense<[3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0]> : tensor<14xi8>} {
  func.func @f() -> i16 {
    %zero = arith.constant 0 : i16
    %one = arith.constant 1 : i16
    %two = arith.constant 2 : i16
    cf.br ^start
  ^start:
    cf.br ^loop(%zero : i16)
  ^loop(%index: i16):
    %bound = z.get 16
    %done = arith.cmpi sgt, %index, %bound : i16
    cf.cond_br %done, ^grow, ^step
  ^step:
    %next = arith.addi %index, %one : i16
    cf.br ^loop(%next : i16)
  ^grow:
    %again = z.get 16
    %more = arith.addi %again, %one : i16
    z.set 16, %more
    %random = z.random %two
    %test = arith.cmpi eq, %random, %one : i16
    cf.cond_br %test, ^start, ^end
  ^end:
    return %more : i16
  }
}
