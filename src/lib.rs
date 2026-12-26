//! Parser, decoder and disassembler for Z-machine story files of versions 3 to 8.
//!
//! `S` in comments cites the Z-Machine Standards Document 1.1.
mod decode;
mod descend;
mod dictionary;
mod layout;
mod object;
mod opcode;
mod report;
mod text;

pub use decode::{Branch, Insn, Operand, Operands, Target, decode};
pub use descend::{Basis, Disassembly, Line, Routine, Xrefs, disassemble, disassemble_with};
pub use dictionary::Word;
pub use layout::{Error, ErrorKind, Layout};
pub use object::{Object, Property};
pub use opcode::Op;
pub use report::Info;

use layout::Memory;

/// A story file whose header has been checked.
pub struct Story {
    bytes: Vec<u8>,
    layout: Layout,
}

impl Story {
    pub fn new(bytes: Vec<u8>) -> Result<Story, Error> {
        let layout = Layout::new(&bytes)?;
        Ok(Story { bytes, layout })
    }

    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    pub fn layout(&self) -> &Layout {
        &self.layout
    }

    /// Decode the instruction at an address.
    pub fn decode(&self, pc: u32) -> Result<Insn, Error> {
        decode(&self.bytes, &self.layout, pc)
    }

    /// The bytes of the story without padding.
    fn memory(&self) -> Memory<'_> {
        Memory::new(&self.bytes, &self.layout)
    }
}
