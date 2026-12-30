//! Version 6 has separate bases for packed routines and strings.
use super::{
    grammar::Actions,
    ir::{Syntax, SyntaxAlternative, SyntaxSlot, SyntaxWord},
};
use crate::{Layout, Routine, Story, Word};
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
    pub syntax_ir: Syntax,
}

/// The new parser puts eight-byte verb descriptors before two action vectors.
/// Dictionary words point to descriptors, which point to counted syntax lines.
pub(super) fn parser(
    story: &Story,
    code: &[Routine],
    words: &[Word],
) -> Option<(Parser, Actions, u32)> {
    let layout = story.layout();
    if layout.version != 6 {
        return None;
    }
    let w = |at| story.memory().word(at).ok().map(u32::from);
    let start = layout.static_base;
    let (actions, table) = (0..239).find_map(|i| {
        let at = layout.globals + 2 * i;
        let (a, b) = (w(at)?, w(at + 2)?);
        (start < a
            && a < b
            && (a - start).is_multiple_of(8)
            && (b - a).is_multiple_of(2)
            && (b + b - a..=b + b - a + 2).contains(&layout.dictionary))
        .then_some(([a, b], i + 16))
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
    let mut verbs = BTreeMap::new();
    let mut aliases = BTreeMap::<u32, Vec<SyntaxWord>>::new();
    let mut preps = BTreeMap::<u32, Vec<SyntaxWord>>::new();
    let mut directions = BTreeSet::new();
    for word in words {
        let n = w(word.address + 6)?;
        let c = class(word);
        if c & 1 != 0 {
            let descriptor = if (start..first).contains(&n) {
                Some(n)
            } else {
                words
                    .binary_search_by_key(&n, |item| item.address)
                    .ok()
                    .filter(|&i| class(&words[i]) & 1 != 0)
                    .and_then(|_| w(n + 6))
            };
            if let Some(addr) = descriptor {
                aliases.entry(addr).or_default().push(word.into());
            }
        }
        if c & (128 | 256) != 0 && n != 0 && n != word.address {
            preps.entry(n).or_default().push(word.into());
        }
        let value = if c & dir != 0 {
            directions.insert((n >> 8) as u8);
            (n >> 8).to_string()
        } else if (start..first).contains(&n) && (n - start).is_multiple_of(8) {
            if c & 1 != 0 && word.text.bytes().all(|b| b.is_ascii_alphanumeric()) {
                verbs
                    .entry(n)
                    .or_insert_with(|| word.text.to_ascii_uppercase());
            }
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
    let mut labels = BTreeMap::new();
    let mut syntax = BTreeMap::new();
    let mut syntax_ir = Syntax::new(actions, Some(table as u8));
    let alternative = |verb: u32,
                       order: u32,
                       action: u32,
                       slots: Vec<SyntaxSlot>,
                       data: std::ops::Range<u32>,
                       span| {
        if action >= (second - first) / 2 {
            return None;
        }
        let action = action as u16;
        let arity = slots.len() as u8;
        Some(SyntaxAlternative {
            verb,
            verb_offset: verb
                + if arity == 0 {
                    0
                } else {
                    2 + 2 * u32::from(arity)
                },
            aliases: aliases.get(&verb).cloned().unwrap_or_default(),
            order,
            arity,
            slots,
            action,
            action_offset: data.start,
            relocated_action: None,
            handler: syntax_ir.actions.handler(story, action)?,
            preaction: syntax_ir.preactions.handler(story, action)?,
            data,
            span,
        })
    };
    for addr in (start..first).step_by(8) {
        let begin = source.len();
        write!(
            source,
            "<CONSTANT VERB-{addr:X} <TABLE (PURE) {} {}",
            w(addr)? as i16,
            w(addr + 2)?
        )
        .unwrap();
        let mut ids = BTreeSet::from([w(addr)?]);
        for (offset, width) in [(4, 6), (6, 10)] {
            let ptr = w(addr + offset)?;
            if ptr == 0 {
                source.push_str(" 0");
            } else {
                if ptr < layout.dictionary || ptr + 2 + w(ptr)? * width > layout.high {
                    return None;
                }
                let (size, descriptors) = syntax.entry(ptr).or_insert((width, vec![]));
                if *size != width {
                    *size = width;
                    descriptors.clear();
                }
                descriptors.push(addr);
                for i in 0..w(ptr)? {
                    ids.insert(w(ptr + 2 + i * width)?);
                }
                write!(source, " SYN-{ptr:X}").unwrap();
            }
        }
        if let Some(verb) = verbs.get(&addr) {
            ids.retain(|&id| id < (second - first) / 2);
            let unique = ids.len() == 1;
            for id in ids {
                let label = labels.entry(id as u16).or_insert((verb.as_str(), unique));
                if unique && !label.1 {
                    *label = (verb.as_str(), true);
                }
            }
        }
        source.push_str(">>\n");
        if let Some(row) = alternative(
            addr,
            0,
            w(addr)?,
            vec![],
            addr..addr + 2,
            begin..source.len() - 1,
        ) {
            syntax_ir.alternatives.push(row);
        }
    }
    let mut names = Actions::new(story, first, labels)?;
    names.directions.clone_from(&directions);
    for addr in (start..first).step_by(8) {
        names.syntax(w(addr)? as u16, 0);
    }
    let last = words.last()?;
    let mut next = last.address + 6 + last.data.len() as u32;
    for (addr, (width, descriptors)) in syntax {
        let begin = source.len();
        let first_row = syntax_ir.alternatives.len();
        if addr < next {
            return None;
        }
        let count = w(addr)?;
        next = addr + 2 + width * count;
        write!(source, "<CONSTANT SYN-{addr:X} <TABLE (PURE) {count}").unwrap();
        for i in 0..count {
            let entry = addr + 2 + i * width;
            let action = w(entry)?;
            names.syntax(action as u16, ((width - 2) / 4) as u8);
            write!(source, " {action}").unwrap();
            let mut slots = vec![];
            for off in (2..width).step_by(4) {
                let prep = w(entry + off)?;
                let constraints = w(entry + off + 2)?;
                let [find, search_mask] = (constraints as u16).to_be_bytes();
                let mut aliases = vec![];
                if let Ok(index) = words.binary_search_by_key(&prep, |item| item.address) {
                    aliases.push((&words[index]).into());
                    if let Some(others) = preps.get(&prep) {
                        aliases.extend_from_slice(others);
                    }
                }
                slots.push(SyntaxSlot {
                    preposition: (prep != 0).then_some(prep),
                    aliases,
                    find: (find != 0).then_some(find),
                    search_mask,
                    search_flags: None,
                });
                write!(
                    source,
                    " {} {}",
                    name(prep).unwrap_or_else(|| prep.to_string()),
                    constraints
                )
                .unwrap();
            }
            for &verb in &descriptors {
                if let Some(row) = alternative(
                    verb,
                    i,
                    action,
                    slots.clone(),
                    entry..entry + width,
                    begin..source.len(),
                ) {
                    syntax_ir.alternatives.push(row);
                }
            }
        }
        source.push_str(">>\n");
        for row in &mut syntax_ir.alternatives[first_row..] {
            row.span.end = source.len() - 1;
        }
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
                names.parser_targets.insert(addr);
                if let Some(name) = names.handlers.get(&addr) {
                    write!(source, " {name}").unwrap();
                } else {
                    write!(source, " R{addr:X}").unwrap();
                }
            }
        }
        source.push_str(">>\n");
    }
    Some((
        Parser {
            actions,
            source,
            directions,
            syntax_ir,
        },
        names,
        table,
    ))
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
            crate::zil::types::Types::read(
                &found.routines,
                &crate::mlir::recover(&story, &found).unwrap()
            )
            .unwrap()
            .parameters,
            [
                ((0x400, 1), crate::zil::Kind::Object),
                ((0x400, 2), crate::zil::Kind::Text)
            ]
            .into()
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
        let facts = crate::mlir::recover(&story, &found).unwrap();
        let types = crate::zil::types::Types::read(&found.routines, &facts).unwrap();
        assert_eq!(types.computed_bases, [0x300].into());
        let (p, names, _) = parser(&story, &found.routines, &story.dictionary().unwrap()).unwrap();
        assert_eq!(types.parameters[&(0x410, 1)], crate::zil::Kind::Object);
        assert!(p.source.contains("<LEXEME \"A\" 1 VERB-200>"));
        assert!(p.source.contains("<LEXEME \"C\" 64 63>"));
        assert!(
            p.source
                .contains("<CONSTANT SYN-240 <TABLE (PURE) 1 0 W?B 16>>")
        );
        assert!(p.source.contains("<CONSTANT T208 <TABLE (PURE) V-A>>"));
        assert_eq!(names.handlers[&0x410], "V-A");
        let syntax = p.syntax_ir.export(0);
        let [row] = syntax.alternatives.as_slice() else {
            panic!()
        };
        assert_eq!((row.verb, row.verb_offset), (0x200, 0x204));
        assert_eq!(row.aliases[0].address, 0x210);
        assert_eq!(row.data, 0x242..0x248);
        assert_eq!((row.action, row.relocated_action), (0, None));
        assert_eq!((row.handler.offset, row.handler.packed), (0x208, 0x104));
        assert_eq!(row.handler.address, Some(0x410));
        assert_eq!(row.preaction.address, None);
        assert_eq!(row.slots[0].aliases[0].text, "b");
        assert_eq!(row.slots[0].search_mask, 16);
        assert_eq!(
            &p.source[row.span.clone()],
            "<CONSTANT SYN-240 <TABLE (PURE) 1 0 W?B 16>>"
        );
    }
}
