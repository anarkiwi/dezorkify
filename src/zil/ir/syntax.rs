//! Syntax identities and origins in the input story and emitted ZIL.
use super::Span;
use crate::{Story, Word};
use serde::Serialize;
use std::ops::Range;

#[derive(Clone, Debug, Serialize)]
pub struct Syntax {
    pub actions: SyntaxTable,
    pub preactions: SyntaxTable,
    /// Original table order. The classic writer emits each verb's rows in reverse.
    pub alternatives: Vec<SyntaxAlternative>,
}

#[derive(Clone, Copy, Debug, Serialize)]
pub struct SyntaxTable {
    pub address: u32,
    /// Raw Z-machine variable number, absent for a literal base address.
    pub global: Option<u8>,
}

#[derive(Clone, Debug, Serialize)]
pub struct SyntaxAlternative {
    /// Classic verb number or new-parser descriptor address.
    pub verb: u32,
    /// Address of the verb table entry or descriptor field selecting this list.
    pub verb_offset: u32,
    /// Dictionary spellings, including the primary word.
    pub aliases: Vec<SyntaxWord>,
    /// Zero-based position within the original list.
    pub order: u32,
    pub arity: u8,
    pub slots: Vec<SyntaxSlot>,
    pub action: u16,
    /// Original action field, one byte in classic syntax and two in the new parser.
    pub action_offset: u32,
    /// Index assigned by ZILF for classic SYNTAX declarations.
    pub relocated_action: Option<u16>,
    pub handler: SyntaxHandler,
    pub preaction: SyntaxHandler,
    /// Original syntax record bytes, excluding any list count.
    pub data: Range<u32>,
    /// Emitted SYNTAX form or the enclosing new-parser table declaration.
    pub span: Span,
}

#[derive(Clone, Copy, Debug, Serialize)]
pub struct SyntaxHandler {
    /// Offset of the packed address in the original action or preaction table.
    pub offset: u32,
    pub packed: u16,
    /// Address of the routine header. A zero table entry has no address.
    pub address: Option<u32>,
}

#[derive(Clone, Debug, Serialize)]
pub struct SyntaxSlot {
    /// Classic preposition ID or new-parser dictionary address.
    pub preposition: Option<u32>,
    pub aliases: Vec<SyntaxWord>,
    /// Nonzero FIND byte. The new parser can encode additional tests here.
    pub find: Option<u8>,
    pub search_mask: u8,
    /// Classic flag spellings. New-parser search bits have a different encoding.
    pub search_flags: Option<Vec<&'static str>>,
}

#[derive(Clone, Debug, Serialize)]
pub struct SyntaxWord {
    pub address: u32,
    pub text: String,
}

impl From<&Word> for SyntaxWord {
    fn from(word: &Word) -> Self {
        Self {
            address: word.address,
            text: word.text.clone(),
        }
    }
}

impl SyntaxTable {
    pub(in crate::zil) fn key(&self) -> (bool, u32) {
        self.global
            .map_or((false, self.address), |v| (true, u32::from(v)))
    }

    pub(in crate::zil) fn handler(&self, story: &Story, action: u16) -> Option<SyntaxHandler> {
        let offset = self.address + 2 * u32::from(action);
        let packed = story.memory().word(offset).ok()?;
        Some(SyntaxHandler {
            offset,
            packed,
            address: (packed != 0).then(|| story.layout().routine(packed)),
        })
    }
}

impl Syntax {
    pub(in crate::zil) fn new([actions, preactions]: [u32; 2], global: Option<u8>) -> Self {
        Self {
            actions: SyntaxTable {
                address: actions,
                global,
            },
            preactions: SyntaxTable {
                address: preactions,
                global: global.map(|v| v + 1),
            },
            alternatives: vec![],
        }
    }

    pub(in crate::zil) fn export(&self, base: usize) -> Self {
        let mut syntax = self.clone();
        for row in &mut syntax.alternatives {
            row.span.start += base;
            row.span.end += base;
        }
        syntax
            .alternatives
            .sort_by_key(|row| (row.verb_offset, row.order));
        syntax
    }
}
