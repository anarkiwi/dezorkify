//! The instructions that run most, and the table of all.
use crate::{
    Machine, Observer, Op, Program,
    machine::Step,
    object::Relative,
    opcode::number,
    program::{Code, SHAPES},
};
use std::marker::PhantomData;

/// Runs an instruction and returns the address of the next.
pub(crate) type Handler<O> = fn(&mut Machine, &mut O, &Program, &Code) -> Step<u32>;

/// The handlers for an observer.
pub(crate) struct Handlers<O>(PhantomData<O>);

/// Fill the places of operations for each combination of the kinds of their first two operands.
/// The number before a group tells how many of the combinations differ.
macro_rules! specialize {
    ($table:ident: $($count:tt: $($op:ident)*;)*) => {
        $(specialize!(@group $count $table $($op)*);)*
    };
    (@group 16 $table:ident $($op:ident)*) => {
        $(specialize!(@fill $table $op 0 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15);)*
    };
    (@group 4 $table:ident $($op:ident)*) => {
        $(specialize!(@fill $table $op 0 1 2 3 0 1 2 3 0 1 2 3 0 1 2 3);)*
    };
    (@group 1 $table:ident $($op:ident)*) => {
        $(specialize!(@fill $table $op 16 16 16 16 16 16 16 16 16 16 16 16 16 16 16 16);)*
    };
    (@fill $table:ident $op:ident $($shape:literal)*) => {
        let row: [Handler<O>; SHAPES] = [$(Machine::execute::<O, { number::$op }, $shape>),*];
        let mut n = 0;
        while n < SHAPES {
            $table[number::$op as usize * SHAPES + n] = row[n];
            n += 1;
        }
    };
}

impl<O: Observer> Handlers<O> {
    /// By `Code::handler`.
    pub const TABLE: [Handler<O>; (number::COUNT + 1) * SHAPES] = {
        let mut table = [Machine::operate_atomically as Handler<O>; (number::COUNT + 1) * SHAPES];
        specialize! { table:
            16: Je Jl Jg Test Jin TestAttr IncChk DecChk Or And Add Sub Mul Loadw Loadb GetProp
                GetPropAddr Store Storew Storeb;
            4: Jz Inc Dec GetParent GetSibling GetChild Load Push Pull Ret Jump CheckArgCount;
            1: Rtrue Rfalse RetPopped Call CallVs CallVs2 Call1s Call2s Call1n Call2n CallVn
                CallVn2;
        }
        table
    };
}

impl Machine {
    /// Run an instruction whose first operands have the kinds of `SHAPE`, or any if it is `SHAPES`.
    fn execute<O: Observer, const OP: u8, const SHAPE: usize>(
        &mut self,
        o: &mut O,
        program: &Program,
        code: &Code,
    ) -> Step<u32> {
        macro_rules! operand {
            ($n:literal) => {
                self.operand::<O, SHAPE>(o, code, $n)?
            };
        }
        macro_rules! calculate {
            (|$a:ident, $b:ident| $value:expr) => {{
                let ($a, $b) = (operand!(0), operand!(1));
                let value = $value;
                self.result(o, code, value)
            }};
        }
        macro_rules! test {
            (|$a:ident, $b:ident| $on:expr) => {{
                let ($a, $b) = (operand!(0), operand!(1));
                let on = $on;
                self.branch(o, code, on)
            }};
        }
        match OP {
            number::Je => {
                let value = operand!(0);
                let mut on = false;
                for n in 1..usize::from(code.count.min(4)) {
                    on |= self.operand::<O, SHAPE>(o, code, n)? == value;
                }
                self.branch(o, code, on)
            }
            number::Jl => test!(|a, b| (a as i16) < b as i16),
            number::Jg => test!(|a, b| a as i16 > b as i16),
            number::Jz => {
                let value = operand!(0);
                self.branch(o, code, value == 0)
            }
            number::Test => test!(|a, b| a & b == b),
            number::Jin => test!(|a, b| self.relative(o, a, Relative::Parent)? == b),
            number::TestAttr => test!(|a, b| self.attribute(o, a, b)?),
            number::IncChk | number::DecChk => {
                let (variable, value) = (operand!(0), operand!(1));
                self.count(o, code, variable, value)
            }
            number::Inc | number::Dec => {
                let variable = operand!(0);
                self.add(o, variable, if OP == number::Inc { 1 } else { -1 })?;
                Ok(code.next)
            }
            number::Or => calculate!(|a, b| a | b),
            number::And => calculate!(|a, b| a & b),
            number::Add => calculate!(|a, b| a.wrapping_add(b)),
            number::Sub => calculate!(|a, b| a.wrapping_sub(b)),
            number::Mul => calculate!(|a, b| a.wrapping_mul(b)),
            number::Loadw => calculate!(|a, b| self.word(o, a.wrapping_add(b.wrapping_mul(2)))?),
            number::Loadb => calculate!(|a, b| self.byte(o, a.wrapping_add(b))?.into()),
            number::GetProp => calculate!(|a, b| self.property_value(o, a, b)?),
            number::GetPropAddr => {
                calculate!(|a, b| self.property(o, a, b)?.map_or(0, |(address, _)| address))
            }
            number::GetParent => {
                let object = operand!(0);
                let parent = self.relative(o, object, Relative::Parent)?;
                self.result(o, code, parent)
            }
            number::GetSibling | number::GetChild => {
                let object = operand!(0);
                self.visit(o, code, object)
            }
            number::Store => {
                let (variable, value) = (operand!(0), operand!(1));
                self.assign(o, variable, value)?;
                Ok(code.next)
            }
            number::Load => {
                let variable = operand!(0);
                let value = self.load(o, variable)?;
                self.result(o, code, value)
            }
            number::Storew => {
                let (array, index, value) = (operand!(0), operand!(1), operand!(2));
                self.set_word(o, array.wrapping_add(index.wrapping_mul(2)), value)?;
                Ok(code.next)
            }
            number::Storeb => {
                let (array, index, value) = (operand!(0), operand!(1), operand!(2));
                self.set_byte(o, array.wrapping_add(index), value as u8)?;
                Ok(code.next)
            }
            number::Push => {
                let value = operand!(0);
                self.push(value)?;
                Ok(code.next)
            }
            number::Pull if code.store.is_none() => {
                let variable = operand!(0);
                let value = self.pop()?;
                self.assign(o, variable, value)?;
                Ok(code.next)
            }
            number::Call
            | number::CallVs
            | number::CallVs2
            | number::Call1s
            | number::Call2s
            | number::Call1n
            | number::Call2n
            | number::CallVn
            | number::CallVn2 => self.call(o, code),
            number::Ret => {
                let value = operand!(0);
                self.leave(o, value)
            }
            number::Rtrue => self.leave(o, 1),
            number::Rfalse => self.leave(o, 0),
            number::RetPopped => {
                let value = self.pop()?;
                self.leave(o, value)
            }
            number::Jump => {
                let offset = i32::from(operand!(0) as i16);
                Ok(code.next.wrapping_add_signed(offset - 2))
            }
            number::CheckArgCount => {
                let number = operand!(0);
                let count = self.calls.last().map_or(0, |c| c.arguments);
                self.branch(o, code, number <= count.into())
            }
            _ => self.operate_atomically(o, program, code),
        }
    }

    fn operate_atomically<O: Observer>(
        &mut self,
        o: &mut O,
        program: &Program,
        code: &Code,
    ) -> Step<u32> {
        self.atomically(o, |m, o| {
            let next = m.operate(o, program, code)?;
            m.finish(o, next)
        })
    }

    /// Add to a variable or subtract from it, and compare.
    #[inline(always)]
    pub(crate) fn count<O: Observer>(
        &mut self,
        o: &mut O,
        code: &Code,
        variable: u16,
        value: u16,
    ) -> Step<u32> {
        let on = match code.op {
            Op::IncChk => self.add(o, variable, 1)? > value as i16,
            _ => self.add(o, variable, -1)? < value as i16,
        };
        self.branch(o, code, on)
    }

    /// Go to the sibling or the child of an object.
    #[inline(always)]
    pub(crate) fn visit<O: Observer>(&mut self, o: &mut O, code: &Code, object: u16) -> Step<u32> {
        let which = match code.op {
            Op::GetSibling => Relative::Sibling,
            _ => Relative::Child,
        };
        let found = self.relative(o, object, which)?;
        self.result(o, code, found)?;
        self.branch(o, code, found != 0)
    }
}
