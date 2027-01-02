//! The table of opcodes (S 14), which retrochipmap holds.
use retrochipmap::{ZKind, zmachine};

pub use zmachine::Op;

/// Properties of an encoding.
pub(crate) mod flag {
    use retrochipmap::zmachine;

    /// A store variable follows.
    pub const S: u16 = zmachine::OP_STORE;
    /// A branch follows.
    pub const B: u16 = zmachine::OP_BRANCH;
    /// Inline text follows.
    pub const T: u16 = zmachine::OP_TEXT;
    /// Two bytes of operand types.
    pub const D: u16 = zmachine::OP_WIDE;
    /// The next instruction is not executed.
    pub const E: u16 = zmachine::OP_ENDS;
    /// The operand is an offset to jump by.
    pub const J: u16 = zmachine::OP_JUMP;
    /// The operand is a routine to call.
    pub const R0: u16 = zmachine::OP_CALL;
    /// The third operand is a routine for the interpreter to call.
    pub const R2: u16 = zmachine::OP_CALLBACK2;
    /// The fourth operand is a routine for the interpreter to call.
    pub const R3: u16 = zmachine::OP_CALLBACK3;
    /// The first operand is the number of a variable that is read.
    pub const G: u16 = zmachine::OP_READS;
    /// The first operand is the number of a variable that is written.
    pub const P: u16 = zmachine::OP_WRITES;
    /// The operand is the byte address of a string.
    pub const A: u16 = zmachine::OP_STRING;
    /// The operand is the packed address of a string.
    pub const Z: u16 = zmachine::OP_PACKED;
}

/// The first slot of each operand count in a version's row of `FORMS`.
pub(crate) const TWO: usize = 0;
pub(crate) const VAR: usize = 32;
pub(crate) const ONE: usize = 64;
pub(crate) const ZERO: usize = 80;
pub(crate) const EXT: usize = 96;
const SLOTS: usize = 128;

/// What an opcode means in one version.
#[derive(Clone, Copy)]
pub(crate) struct Form {
    pub op: Op,
    pub flags: u16,
}

/// The meaning of an opcode in a supported version.
#[inline]
pub(crate) fn form(version: u8, slot: usize) -> Option<Form> {
    *FORMS.get(usize::from(version).wrapping_sub(1))?.get(slot)?
}

/// The encodings of each version, with those of Infocom that the Standard's table lacks.
static FORMS: [[Option<Form>; SLOTS]; zmachine::VERSIONS.len()] = {
    let mut forms = [[None; SLOTS]; zmachine::VERSIONS.len()];
    let mut n = 0;
    while n < zmachine::OPCODES.len() {
        let row = zmachine::OPCODES[n];
        let first = match row.kind {
            ZKind::Two => TWO,
            ZKind::One => ONE,
            ZKind::Zero => ZERO,
            ZKind::Var => VAR,
            ZKind::Ext => EXT,
        };
        let mut version = row.first as usize;
        while version <= row.last as usize {
            let form = &mut forms[version - 1][first + row.number as usize];
            assert!(form.is_none(), "one opcode has two meanings");
            *form = Some(Form {
                op: row.op,
                flags: row.flags,
            });
            version += 1;
        }
        n += 1;
    }
    forms
};

/// The operations that have handlers of their own as numbers, for constant parameters.
macro_rules! numbers {
    ($($op:ident)*) => {
        #[allow(non_upper_case_globals)]
        pub(crate) mod number {
            use super::Op;

            $(pub const $op: u8 = Op::$op as u8;)*
            pub const COUNT: usize = Op::COUNT;
        }
    };
}

numbers! {
    Je Jl Jg Test Jin TestAttr IncChk DecChk Or And Add Sub Mul Loadw Loadb GetProp GetPropAddr
    Store Storew Storeb Call Jz Inc Dec GetParent GetSibling GetChild Load Push Pull Ret Jump
    CheckArgCount Rtrue Rfalse RetPopped
}
