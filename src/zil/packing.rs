//! Shared print literals and Inform's alternate Z-character alphabets.
use crate::{Op, Routine, Story, text::EXTRA};
use std::{collections::BTreeMap, fmt::Write};

#[derive(Default)]
pub(super) struct Pool<'a> {
    shared: BTreeMap<&'a str, u32>,
    alphabet: String,
}

impl<'a> Pool<'a> {
    pub fn new(story: &Story, code: &'a [Routine]) -> Self {
        if !super::inform::recognizes(story) {
            return Self::default();
        }
        let layout = story.layout();
        let mut uses = BTreeMap::new();
        for l in code.iter().flat_map(|r| &r.code) {
            let ins = l.insn;
            if !matches!(ins.op, Op::Print | Op::PrintRet | Op::PrintPaddr) {
                continue;
            }
            let Some(text) = l.text.as_deref() else {
                continue;
            };
            let Some(at) = ins.text.or_else(|| ins.string_address(layout)) else {
                continue;
            };
            let (_, size, saving) = uses.entry(text).or_insert_with(|| {
                let end = crate::decode::text_end(story.memory(), at).unwrap_or(at);
                (at, end - at, 0i64)
            });
            // PRINT_PADDR costs two extra operand bytes. PRINT_RET also
            // needs NEW_LINE and RTRUE when the text is out of line.
            *saving += i64::from(*size) - if ins.op == Op::PrintRet { 4 } else { 2 };
        }
        let shared = uses
            .into_iter()
            .filter_map(|(s, (at, size, saving))| {
                let aligned = i64::from(size.next_multiple_of(layout.unit()));
                (saving > aligned).then_some((s, at))
            })
            .collect();
        Self {
            shared,
            alphabet: alphabet(story).unwrap_or_default(),
        }
    }

    pub fn declare(&self, out: &mut String) {
        out.push_str(&self.alphabet);
        for (s, at) in &self.shared {
            writeln!(out, "<CONSTANT IF-STR-{at:X} {}>", super::quote(s)).unwrap();
        }
    }

    pub fn reference(&self, text: &str) -> String {
        self.shared
            .get(text)
            .map_or_else(|| super::quote(text), |at| format!(",IF-STR-{at:X}"))
    }
}

fn alphabet(story: &Story) -> Option<String> {
    let layout = story.layout();
    if layout.alphabet == 0 {
        return None;
    }
    let memory = story.memory();
    let mut source = String::new();
    if layout.unicode != 0 {
        // ZILF allocates extended ZSCII codes in order of first occurrence.
        let count = memory.byte(layout.unicode).ok()?;
        if count > 97 {
            return None;
        }
        let chars: String = (0..count)
            .map(|i| story.texts().char(155 + u16::from(i)).ok().flatten())
            .collect::<Option<_>>()?;
        if chars
            .chars()
            .any(|c| c.is_ascii() || c == char::REPLACEMENT_CHARACTER)
        {
            return None;
        }
        writeln!(source, "<CONSTANT IF-UNICODE {}>", super::quote(&chars)).unwrap();
    }
    for (i, row) in memory
        .slice(layout.alphabet, 78)
        .ok()?
        .as_chunks::<26>()
        .0
        .iter()
        .enumerate()
    {
        write!(source, "<CHRSET {i}").unwrap();
        for &b in &row[if i == 2 { 2 } else { 0 }..] {
            // CHRSET translates the default extra characters, then takes
            // the low byte for characters outside its translation map.
            let n = if EXTRA.contains(char::from(b)) {
                EXTRA
                    .chars()
                    .nth(usize::from(b - 155))
                    .map_or(256 + u32::from(b), u32::from)
            } else {
                u32::from(b)
            };
            write!(source, " {n}").unwrap();
        }
        source.push_str(">\n");
    }
    Some(source)
}

// ZAPF encodes .FSTR before loading .UNICHR. In this order only
// literals in the main code and data can use a custom Unicode map.
pub(crate) fn frequent_words(story: &Story) -> Option<&'static str> {
    let layout = story.layout();
    (layout.alphabet != 0 && layout.unicode != 0 && super::inform::recognizes(story))
        .then_some("\tWORDS=0\n\t.ENDI\n")
}
