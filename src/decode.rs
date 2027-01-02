//! Instructions (S 4).
use crate::{
    layout::{Error, ErrorKind, Layout, Memory},
    opcode::{self, Op, flag},
};
use serde::{Serialize, Serializer};
use std::ops::Deref;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Operand {
    Large(u16),
    Small(u8),
    Variable(u8),
}

impl Operand {
    /// The value, unless a variable holds it.
    pub fn constant(self) -> Option<u16> {
        match self {
            Operand::Large(n) => Some(n),
            Operand::Small(n) => Some(n.into()),
            Operand::Variable(_) => None,
        }
    }
}

/// At most 8 operands, stored inline. Unused places hold `Small(0)`.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Operands {
    items: [Operand; 8],
    count: u8,
}

impl Deref for Operands {
    type Target = [Operand];
    fn deref(&self) -> &[Operand] {
        &self.items[..usize::from(self.count)]
    }
}

impl std::fmt::Debug for Operands {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        (**self).fmt(f)
    }
}

impl Serialize for Operands {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        (**self).serialize(s)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Branch {
    pub when: bool,
    pub to: Target,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Return(bool),
    Address(u32),
}

impl Serialize for Target {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            Target::Return(true) => s.serialize_str("rtrue"),
            Target::Return(false) => s.serialize_str("rfalse"),
            Target::Address(a) => s.serialize_u32(*a),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Insn {
    pub pc: u32,
    /// The address after the instruction.
    pub next: u32,
    #[serde(serialize_with = "name")]
    pub op: Op,
    operands: Operands,
    pub store: Option<u8>,
    pub branch: Option<Branch>,
    /// The address of inline text.
    #[serde(skip)]
    pub text: Option<u32>,
    #[serde(skip)]
    flags: u16,
    /// The bytes before the operands.
    #[serde(skip)]
    head: u8,
}

pub(crate) fn name<S: Serializer>(op: &Op, s: S) -> Result<S::Ok, S::Error> {
    s.serialize_str(op.name())
}

impl Insn {
    pub fn operands(&self) -> &[Operand] {
        &self.operands
    }

    pub(crate) fn has(&self, flags: u16) -> bool {
        self.flags & flags != 0
    }

    /// The operands with their addresses.
    pub(crate) fn places(&self) -> impl Iterator<Item = (u32, Operand)> {
        let size = |o: &Operand| 1 + u32::from(matches!(o, Operand::Large(_)));
        let first = self.pc + u32::from(self.head);
        self.operands.iter().scan(first, move |next, &operand| {
            let at = *next;
            *next += size(&operand);
            Some((at, operand))
        })
    }

    /// The target of a jump by a constant.
    fn jump(&self) -> Option<i64> {
        let offset = self.has(flag::J).then(|| self.operands.first()).flatten()?;
        Some(relative(self.next, offset.constant()? as i16))
    }

    /// The instructions that can follow in the same routine.
    pub fn successors(&self) -> impl Iterator<Item = u32> + use<> {
        let next = (!self.has(flag::E)).then_some(self.next);
        let to = match self.branch {
            Some(Branch {
                to: Target::Address(to),
                ..
            }) => Some(to),
            _ => self.jump().map(|to| to as u32),
        };
        next.into_iter().chain(to.filter(|_| to != next))
    }

    /// The number of the operand that holds a routine.
    pub(crate) fn routine_place(&self) -> Option<usize> {
        let places = [(flag::R0, 0), (flag::R2, 2), (flag::R3, 3)];
        let (_, place) = places.into_iter().find(|&(f, _)| self.has(f))?;
        Some(place)
    }

    /// The operand that holds a routine.
    pub(crate) fn routine(&self) -> Option<Operand> {
        self.operands.get(self.routine_place()?).copied()
    }

    /// The address of the routine that a constant operand holds. Packed address 0 is no routine.
    pub fn routine_address(&self, layout: &Layout) -> Option<u32> {
        let packed = self.routine()?.constant().filter(|&p| p != 0)?;
        Some(layout.routine(packed))
    }

    /// The address of the string that a constant operand names.
    pub fn string_address(&self, layout: &Layout) -> Option<u32> {
        let operand = self.operands.first()?.constant()?;
        if self.has(flag::A) {
            Some(operand.into())
        } else {
            self.has(flag::Z).then(|| layout.string(operand))
        }
    }
}

/// Where an offset leads (S 4.7.2).
fn relative(next: u32, offset: i16) -> i64 {
    i64::from(next) + i64::from(offset) - 2
}

/// The address after the text at an address.
pub(crate) fn text_end(memory: Memory, mut at: u32) -> Result<u32, Error> {
    while memory.word(at)? & retrochipmap::zmachine::TEXT_END == 0 {
        at += 2;
    }
    Ok(at + 2)
}

/// Decode the instruction at an address.
pub fn decode(memory: &[u8], layout: &Layout, pc: u32) -> Result<Insn, Error> {
    decode_in(Memory::new(memory, layout), layout, pc)
}

pub(crate) fn decode_in(memory: Memory, layout: &Layout, pc: u32) -> Result<Insn, Error> {
    decode_with(memory, layout, pc, false, |at| text_end(memory, at))
}

/// Decode with a function that finds the end of inline text.
#[inline]
pub(crate) fn decode_with(
    memory: Memory,
    layout: &Layout,
    pc: u32,
    recovery: bool,
    text_end: impl FnOnce(u32) -> Result<u32, Error>,
) -> Result<Insn, Error> {
    let mut at = pc;
    let mut byte = || {
        let value = memory.byte(at);
        at += u32::from(value.is_ok());
        value
    };
    let first = byte()?;
    let number = usize::from(first);
    // The types that the opcode itself gives are fields of two bits, padded with omitted ones.
    let (slot, types) = match first {
        0..=0x7f => {
            let types = 0x5fff + (u16::from(first & 0x40) << 8) + (u16::from(first & 0x20) << 7);
            (opcode::TWO + (number & 31), Some(types))
        }
        retrochipmap::zmachine::OPCODE_EXTENDED => (opcode::EXT + usize::from(byte()?), None),
        0xb0..=0xbf => (opcode::ZERO + (number & 15), Some(0xffff)),
        0x80..=0xaf => {
            let types = u16::from(first & 0x30) << 10 | 0x3fff;
            (opcode::ONE + (number & 15), Some(types))
        }
        0xc0..=0xdf => (opcode::TWO + (number & 31), None),
        0xe0..=0xff => (opcode::VAR + (number & 31), None),
    };
    // Some later stories retain the V3 status-line instruction. Recovery
    // can follow its fallthrough without weakening strict instruction decoding.
    let slot = if recovery && first == 0xbc && layout.version > 3 {
        opcode::ZERO + 4
    } else {
        slot
    };
    let form = opcode::form(layout.version, slot).ok_or(ErrorKind::Opcode.at(pc))?;
    let has = |f| form.flags & f != 0;
    let given = types.map_or(1 + u8::from(has(flag::D)), |_| 0);
    let head = 1 + u8::from(first == retrochipmap::zmachine::OPCODE_EXTENDED) + given;
    let types = match types {
        Some(types) => types,
        None => u16::from_be_bytes([byte()?, if has(flag::D) { byte()? } else { 0xff }]),
    };
    let mut operands = Operands {
        items: [Operand::Small(0); 8],
        count: 0,
    };
    for (place, item) in operands.items.iter_mut().enumerate() {
        let rest = types << (2 * place);
        *item = match rest >> 14 {
            0 => Operand::Large(u16::from_be_bytes([byte()?, byte()?])),
            1 => Operand::Small(byte()?),
            2 => Operand::Variable(byte()?),
            _ if rest == u16::MAX << (2 * place) => break,
            _ => return Err(ErrorKind::Omitted.at(pc)),
        };
        operands.count += 1;
    }
    // S 4.5, and `je` takes up to 4.
    let count = operands.count;
    if slot < opcode::VAR && (count < 2 || count > 2 && form.op != Op::Je)
        || form.op == Op::Pop && count != 0
    {
        return Err(ErrorKind::Operands.at(pc));
    }
    let store = if has(flag::S) { Some(byte()?) } else { None };
    let offset = match has(flag::B) {
        true => {
            let first = byte()?;
            let offset = match first & 0x40 {
                0 => (i16::from_be_bytes([first, byte()?]) << 2) >> 2,
                _ => i16::from(first & 0x3f),
            };
            Some((first & 0x80 != 0, offset))
        }
        false => None,
    };
    let text = has(flag::T).then_some(at);
    let next = text.map_or(Ok(at), text_end)?;
    let address = |to| u32::try_from(to).map_err(|_| ErrorKind::Target.at(pc));
    let branch = match offset {
        Some((when, offset)) => Some(Branch {
            when,
            to: match offset {
                0 | 1 => Target::Return(offset == 1),
                _ => Target::Address(address(relative(next, offset))?),
            },
        }),
        None => None,
    };
    let insn = Insn {
        pc,
        next,
        op: form.op,
        operands,
        store,
        branch,
        text,
        flags: form.flags,
        head,
    };
    insn.jump().map(address).transpose()?;
    Ok(insn)
}
