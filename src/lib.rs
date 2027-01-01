//! Parser, decoder, disassembler and virtual machine for Z-machine story files of versions 3 to 8.
//!
//! `S` in comments cites the Z-Machine Standards Document 1.1.
#![deny(unsafe_code)]

mod audit;
mod batch;
mod claims;
pub mod cli;
mod decode;
mod descend;
mod dictionary;
mod events;
mod explore;
mod facts;
mod handlers;
pub mod idioms;
mod input;
mod layout;
mod machine;
mod map;
mod mlir;
#[allow(unsafe_code)]
mod native;
mod object;
mod observer;
mod opcode;
mod operations;
mod pcode;
mod program;
mod repeat;
mod report;
mod screen;
mod seen;
mod snapshot;
mod states;
mod text;
mod turns;
mod zap;
mod zil;

pub use audit::{Audit, Clash, Conflict, Finding, Names, audit, audit_with};
pub use batch::{Job, Outcome, run_batch, run_batch_with};
pub use claims::Ground;
pub use decode::{Branch, Insn, Operand, Operands, Target, decode};
pub use descend::{Basis, Disassembly, Line, Routine, Xrefs, disassemble, disassemble_with};
pub use dictionary::Word;
pub use explore::{Broken, Change, Exploration, Explored, Reached, Side, Way, explore};
pub use facts::{
    About, Facts, FactsError, Identity, Initializer, Known, Needs, Operation, Origin, Others,
    ReadSpan, Role, TableEnd, Told, Value,
};
pub use idioms::{Idioms, interpret};
pub use layout::{Error, ErrorKind, Layout};
pub use machine::{
    Config, Fault, FaultKind, Frame, Input, InputError, Machine, Output, Stop, Timer,
};
pub use map::{Kind, Span};
#[cfg(feature = "mlir")]
pub use mlir::mlir_opt;
pub use object::{Object, Objects, Property};
pub use observer::{Coverage, Observer, Pcs};
pub use opcode::Op;
pub use pcode::lift;
pub use program::Program;
pub use repeat::{End, Repeated, Turn, repeat, repeat_until};
pub use report::Info;
pub use seen::{Seen, unique};
pub use snapshot::{Mask, Snapshot};
pub use states::Prompt;
pub use turns::{Goal, Plan, Row, Turns, poke_all, run_turns};
pub use zap::{Open, Unshown, Zap, ZapError, ZapOptions, zap};
pub use zil::{ir as zil_ir, ir::recover as recover_zil, zil};

use layout::Memory;
use sha2::{Digest, Sha256};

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

    /// The SHA-256 of the file in hexadecimal digits.
    pub fn sha256(&self) -> String {
        let digest = Sha256::digest(&self.bytes);
        digest.iter().map(|b| format!("{b:02x}")).collect()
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
