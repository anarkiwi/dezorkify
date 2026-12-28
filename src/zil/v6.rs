//! Version 6 has separate bases for packed routines and strings.
use crate::{Layout, Op, Operand, Routine, Story, Word};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write,
};

/// Infocom gives the first routine and first string the same packed value.
/// Check the boundary against the end of the last routine and the alignment
/// of the header's string offset.
pub(super) fn string_pool(layout: &Layout, code: &[Routine]) -> Option<(usize, u32)> {
    let first = layout.packed_routine(code.first()?.address?)?;
    let start = layout.string(first);
    let end = code.partition_point(|r| r.start() < start);
    let limit = code.get(end.checked_sub(1)?)?.code.last()?.insn.next;
    (limit.next_multiple_of(8) == start).then_some((end, start))
}

/// A constant added to an index is a table base if the result is dereferenced.
pub(super) fn computed_bases(code: &[Routine], checked: &BTreeMap<u32, Op>) -> BTreeSet<u32> {
    let mut bases = BTreeSet::new();
    for r in code {
        let mut values = [None; 16];
        for line in &r.code {
            let ins = line.insn;
            for (i, &op) in ins.operands().iter().enumerate() {
                if let Operand::Variable(v @ 0..=15) = op
                    && (super::data::address_operand(ins.op, i)
                        || i == 1 && line.call.is_some_and(|at| checked.contains_key(&at)))
                    && let Some(base) = values[usize::from(v)]
                {
                    bases.insert(base);
                }
            }
            if !line.successors.contains(&ins.next) {
                values.fill(None);
            }
            if ins.op == Op::Store
                && let [Operand::Small(v @ 0..=15), _] = ins.operands()
            {
                values[usize::from(*v)] = None;
            }
            values[0] = None;
            if let Some(v @ 0..=15) = ins.store {
                values[usize::from(v)] = match (ins.op, ins.operands()) {
                    (
                        Op::Add,
                        [Operand::Large(n), Operand::Variable(_)]
                        | [Operand::Variable(_), Operand::Large(n)],
                    ) => Some(u32::from(*n)),
                    _ => None,
                };
            }
        }
    }
    bases
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Argument {
    Object,
    Text,
}

/// Type direct-call arguments from uses of the original parameter value.
pub(super) fn arguments(code: &[Routine]) -> BTreeMap<(u32, usize), Argument> {
    let mut args = BTreeMap::new();
    for routine in code {
        let Some(at) = routine.address else { continue };
        let mut changed = [false; 16];
        for line in &routine.code {
            let ins = line.insn;
            let first = ins.operands().first();
            if let Some(Operand::Variable(v @ 1..=15)) = first
                && !changed[usize::from(*v)]
            {
                let kind = match ins.op {
                    Op::TestAttr
                    | Op::SetAttr
                    | Op::ClearAttr
                    | Op::GetProp
                    | Op::PutProp
                    | Op::GetPropAddr
                    | Op::GetParent
                    | Op::GetSibling
                    | Op::GetChild
                    | Op::PrintObj => Some(Argument::Object),
                    Op::PrintPaddr => Some(Argument::Text),
                    _ => None,
                };
                if let Some(kind) = kind {
                    args.entry((at, usize::from(*v))).or_insert(kind);
                }
            }
            if let Some(v @ 1..=15) = ins.store {
                changed[usize::from(v)] = true;
            }
            if matches!(
                ins.op,
                Op::Store | Op::Inc | Op::Dec | Op::IncChk | Op::DecChk | Op::Pull
            ) && let Some(v @ 1..=15) = first.and_then(|op| op.constant())
            {
                changed[usize::from(v)] = true;
            }
        }
    }
    args
}

/// A length-prefixed vector of earlier pure tables can be indexed indirectly.
pub(super) fn vectors(
    story: &Story,
    stop: u32,
    bounds: &mut BTreeSet<u32>,
    pointers: &mut BTreeSet<u32>,
) {
    let high = story.layout().high;
    if stop <= high {
        return;
    }
    let mut extra = BTreeSet::new();
    let mut tables = bounds.range(high..stop).copied().peekable();
    while let Some(at) = tables.next() {
        let Some(&end) = tables.peek() else { break };
        let Ok(n) = story.memory().word(at) else {
            continue;
        };
        // A pseudo-object record contains adjective and noun tables and a handler.
        let pseudo = end - at == 2 + 6 * u32::from(n);
        if !pseudo && end - at != 2 + 2 * u32::from(n) {
            continue;
        }
        let Ok(bytes) = story.memory().slice(at + 2, end - at - 2) else {
            continue;
        };
        if pseudo
            && !bytes.as_chunks::<6>().0.iter().all(|r| {
                let handler = story.layout().routine(u16::from_be_bytes([r[4], r[5]]));
                (stop..story.layout().length).contains(&handler)
            })
        {
            continue;
        }
        let entries = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .enumerate()
            .filter(|(i, _)| !pseudo || i % 3 != 2)
            .map(|(i, b)| (at + 2 + 2 * i as u32, u32::from(u16::from_be_bytes(*b))));
        if entries
            .clone()
            .all(|(_, a)| a == 0 || (high..at).contains(&a))
        {
            for (p, a) in entries.filter(|(_, a)| *a != 0) {
                extra.insert(a);
                pointers.insert(p);
            }
        }
    }
    bounds.extend(extra);
}

/// Internal words such as the parser's end marker can contain atom delimiters.
pub(super) fn word_name(word: &Word) -> Option<String> {
    let mut name = String::from("W?");
    for c in word.text.chars() {
        if !c.is_ascii_graphic() {
            return None;
        }
        if !c.is_ascii_alphanumeric() && !matches!(c, '-' | '$' | '?') {
            name.push('\\');
        }
        name.push(c.to_ascii_uppercase());
    }
    (!word.text.is_empty()).then_some(name)
}

const VOCABULARY: &str = r#"<SETG NEW-PARSER? T>
<COMPILATION-FLAG WORD-FLAGS-IN-TABLE T>
<DEFINE GET-CLASSIFICATION (TYPE "AUX" P)
  <COND (<SET P <MEMQ .TYPE ,PARTS>> <2 .P>) (T ,CLASS)>>
<SET-DEFSTRUCT-FILE-DEFAULTS ('START-OFFSET 0) ('PUT ZPUT) ('NTH ZGET)>
<DEFSTRUCT VWORD (TABLE ('INIT-ARGS (TEMP-TABLE)))
  (WORD-LEXICAL-WORD ANY) (WORD-CLASSIFICATION-NUMBER FIX) (WORD-FLAGS FIX)
  (WORD-SEMANTIC-STUFF ANY) (WORD-VERB-STUFF ANY) (WORD-ADJ-ID ANY) (WORD-DIR-ID ANY)>
<DEFINE LEXEME (NAME CLASS VALUE)
  <SETG CLASS .CLASS>
  <COND (<NOT <0? <ANDB .CLASS <GET-CLASSIFICATION DIR>>>>
         <NEW-ADD-WORD .NAME TDIR .VALUE>
         <NEW-ADD-WORD .NAME RAW>)
        (T <NEW-ADD-WORD .NAME RAW .VALUE>)>>
"#;

pub(super) struct Parser {
    pub directions: BTreeSet<u8>,
    pub actions: [u32; 2],
    pub source: String,
}

/// The new parser puts eight-byte verb descriptors before two action vectors.
/// Dictionary words point to descriptors, which point to counted syntax lines.
pub(super) fn parser(story: &Story, code: &[Routine], words: &[Word]) -> Option<Parser> {
    let layout = story.layout();
    if layout.version != 6 {
        return None;
    }
    let w = |at| story.memory().word(at).ok().map(u32::from);
    let start = layout.static_base;
    let actions = (0..239).find_map(|i| {
        let at = layout.globals + 2 * i;
        let (a, b) = (w(at)?, w(at + 2)?);
        (start < a
            && a < b
            && (a - start).is_multiple_of(8)
            && (b - a).is_multiple_of(2)
            && (b + b - a..=b + b - a + 2).contains(&layout.dictionary))
        .then_some([a, b])
    })?;
    let [first, second] = actions;
    let class = |word: &Word| match word.data.as_slice() {
        [_, _, c] if c & 128 != 0 => u16::from(c & 127) << 7,
        [_, _, c] => u16::from(*c),
        [_, _, a, b] => u16::from_be_bytes([*a, *b]),
        _ => 0,
    };
    let dir = words
        .iter()
        .filter(|word| matches!(word.data.as_slice(), [1..=63, 0, ..]) && class(word) & 1 == 0)
        .map(class)
        .reduce(|a, b| a & b)?;
    if !dir.is_power_of_two() {
        return None;
    }
    let mut source = VOCABULARY.to_string();
    writeln!(
        source,
        "<SETG PARTS '(VERB 1 NOUN 2 ADJ 4 PREP 128 PARTICLE 256 DIR {dir})>"
    )
    .unwrap();
    if words.first()?.data.len() == 3 {
        source.push_str("<COMPILATION-FLAG ONE-BYTE-PARTS-OF-SPEECH T>\n");
    }
    let name = |n: u32| {
        words
            .binary_search_by_key(&n, |w| w.address)
            .ok()
            .and_then(|i| word_name(&words[i]))
    };
    let mut directions = BTreeSet::new();
    for word in words {
        let n = w(word.address + 6)?;
        let c = class(word);
        let value = if c & dir != 0 {
            directions.insert((n >> 8) as u8);
            (n >> 8).to_string()
        } else if (start..first).contains(&n) && (n - start).is_multiple_of(8) {
            format!("VERB-{n:X}")
        } else {
            name(n).unwrap_or_else(|| n.to_string())
        };
        writeln!(
            source,
            "<LEXEME {} {c} {value}>",
            super::quote(&word.text.to_ascii_uppercase())
        )
        .unwrap();
    }
    // ZILF's implicit punctuation aliases have class zero. An explicit alias
    // keeps the high classification bit when vocabulary entries are merged.
    for (token, alias) in [
        (".", "PERIOD"),
        (",", "COMMA"),
        ("'", "APOSTROPHE"),
        ("\"", "QUOTE"),
    ] {
        if let Some(word) = words.iter().find(|w| w.text == token)
            && class(word) & 0x8000 != 0
            && !words.iter().any(|w| w.text.eq_ignore_ascii_case(alias))
        {
            writeln!(source, "<LEXEME \"{alias}\" {} 0>", class(word)).unwrap();
        }
    }
    let mut syntax = BTreeMap::new();
    for addr in (start..first).step_by(8) {
        write!(
            source,
            "<CONSTANT VERB-{addr:X} <TABLE (PURE) {} {}",
            w(addr)? as i16,
            w(addr + 2)?
        )
        .unwrap();
        for (offset, width) in [(4, 6), (6, 10)] {
            let ptr = w(addr + offset)?;
            if ptr == 0 {
                source.push_str(" 0");
            } else {
                if ptr < layout.dictionary || ptr + 2 + w(ptr)? * width > layout.high {
                    return None;
                }
                syntax.insert(ptr, width);
                write!(source, " SYN-{ptr:X}").unwrap();
            }
        }
        source.push_str(">>\n");
    }
    let last = words.last()?;
    let mut next = last.address + 6 + last.data.len() as u32;
    for (addr, width) in syntax {
        if addr < next {
            return None;
        }
        let count = w(addr)?;
        next = addr + 2 + width * count;
        write!(source, "<CONSTANT SYN-{addr:X} <TABLE (PURE) {count}").unwrap();
        for i in 0..count {
            let entry = addr + 2 + i * width;
            write!(source, " {}", w(entry)?).unwrap();
            for off in (2..width).step_by(4) {
                let prep = w(entry + off)?;
                write!(
                    source,
                    " {} {}",
                    name(prep).unwrap_or_else(|| prep.to_string()),
                    w(entry + off + 2)?
                )
                .unwrap();
            }
        }
        source.push_str(">>\n");
    }
    for a in actions {
        write!(source, "<CONSTANT T{a:X} <TABLE (PURE)").unwrap();
        for i in (a..a + second - first).step_by(2) {
            let n = w(i)?;
            if n == 0 {
                source.push_str(" 0");
            } else {
                let addr = layout.routine(n as u16);
                code.binary_search_by_key(&addr, Routine::start).ok()?;
                write!(source, " R{addr:X}").unwrap();
            }
        }
        source.push_str(">>\n");
    }
    Some(Parser {
        actions,
        source,
        directions,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn punctuation_is_part_of_the_word_atom() {
        let mut word = Word {
            address: 0,
            text: "end.of.".into(),
            data: vec![],
        };
        assert_eq!(word_name(&word).as_deref(), Some(r"W?END\.OF\."));
        word.text = "a b".into();
        assert_eq!(word_name(&word), None);
    }

    #[test]
    fn argument_types_use_unmodified_parameters() {
        let mut bytes = vec![0; 0x500];
        bytes[0] = 6;
        bytes[4..8].copy_from_slice(&[4, 0, 1, 0]);
        // STORE L3 42, PRINT_OBJ L1, PRINT_PADDR L2, PRINT_OBJ L3, RTRUE.
        bytes[0x400..0x40b].copy_from_slice(&[3, 0x0d, 3, 42, 0xaa, 1, 0xad, 2, 0xaa, 3, 0xb0]);
        let story = Story::new(bytes).unwrap();
        let found = crate::disassemble(&story, &[], true);
        assert_eq!(
            arguments(&found.routines),
            [((0x400, 1), Argument::Object), ((0x400, 2), Argument::Text)].into()
        );
    }

    #[test]
    fn counted_pure_tables() {
        let mut bytes = vec![0; 0x500];
        bytes[0] = 6;
        bytes[4..8].copy_from_slice(&[4, 0, 1, 0]);
        bytes[0x430..0x438].copy_from_slice(&[0, 3, 4, 0x11, 0, 0, 4, 0x1b]);
        bytes[0x438..0x43c].copy_from_slice(&[0, 1, 4, 0x42]);
        bytes[0x43c..0x444].copy_from_slice(&[0, 1, 0, 0, 4, 0x21, 1, 0x20]);
        let story = Story::new(bytes).unwrap();
        let mut bounds = [0x430, 0x438, 0x43c, 0x444].into();
        let mut pointers = BTreeSet::new();
        vectors(&story, 0x480, &mut bounds, &mut pointers);
        assert_eq!(
            bounds,
            [0x411, 0x41b, 0x421, 0x430, 0x438, 0x43c, 0x444].into()
        );
        assert_eq!(pointers, [0x432, 0x436, 0x440].into());
    }

    #[test]
    fn packed_tables_and_classified_words() {
        let mut bytes = vec![0; 0x500];
        bytes[0] = 6;
        for (at, value) in [
            (4, 0x400u16),
            (6, 0x100),
            (8, 0x20c),
            (12, 0x40),
            (14, 0x200),
            (42, 3),
            (0x40, 0x208),
            (0x42, 0x20a),
            (0x200, 0xffff),
            (0x204, 0x240),
            (0x208, 0x104),
            (0x240, 1),
            (0x244, 0x21a),
            (0x246, 0x10),
        ] {
            bytes[at..at + 2].copy_from_slice(&value.to_be_bytes());
        }
        bytes[0x20c..0x210].copy_from_slice(&[0, 10, 0, 3]);
        for (i, text, value, class) in [
            (0, 0x18a5u16, 0x200u16, 1),
            (1, 0x1ca5, 0, 8),
            (2, 0x20a5, 0x3f00, 64),
        ] {
            let at = 0x210 + 10 * i;
            bytes[at..at + 2].copy_from_slice(&text.to_be_bytes());
            bytes[at + 2..at + 6].copy_from_slice(&[0x14, 0xa5, 0x94, 0xa5]);
            bytes[at + 6..at + 8].copy_from_slice(&value.to_be_bytes());
            bytes[at + 9] = class;
        }
        bytes[0x400..0x40c].copy_from_slice(&[2, 0xd4, 0x2f, 3, 0, 1, 2, 0x4f, 2, 0, 1, 0xba]);
        bytes[0x410..0x414].copy_from_slice(&[1, 0xaa, 1, 0xb0]);
        let story = Story::new(bytes).unwrap();
        let found = crate::disassemble(&story, &[], true);
        assert_eq!(
            string_pool(story.layout(), &found.routines),
            Some((2, 0x418))
        );
        assert_eq!(
            computed_bases(&found.routines, &BTreeMap::new()),
            [0x300].into()
        );
        let p = parser(&story, &found.routines, &story.dictionary().unwrap()).unwrap();
        assert_eq!(arguments(&found.routines)[&(0x410, 1)], Argument::Object);
        assert!(p.source.contains("<LEXEME \"A\" 1 VERB-200>"));
        assert!(p.source.contains("<LEXEME \"C\" 64 63>"));
        assert!(
            p.source
                .contains("<CONSTANT SYN-240 <TABLE (PURE) 1 0 W?B 16>>")
        );
        assert!(p.source.contains("<CONSTANT T208 <TABLE (PURE) R410>>"));
    }
}
