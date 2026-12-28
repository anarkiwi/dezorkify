//! Inform places the grammar at the start of static memory, before the dictionary.
use super::{Symbols, symbol};
use crate::{Insn, Op, Operand, Story, Word};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write,
};

pub(super) fn recognizes(story: &Story) -> bool {
    let l = story.layout();
    l.initial_pc == l.high + 1
        && l.objects < l.globals
        && l.static_base < l.dictionary
        && l.dictionary < l.high
        && story.memory().slice(l.dictionary, 4).ok() == Some(b"\x03.,\"")
}

#[derive(Default)]
pub(super) struct Parser {
    pub names: BTreeMap<u32, String>,
    pub source: String,
    has_grammar: bool,
    pub checked: BTreeMap<u32, Op>,
    pub readable: BTreeSet<u32>,
}

impl Parser {
    pub fn find(story: &Story, found: &Symbols<'_>, words: &[Word]) -> Option<Self> {
        let l = story.layout();
        if !recognizes(story) || l.version < 5 || words.is_empty() {
            return None;
        }
        let mut parser = Self::default();
        // Inform strict-mode loads compare the computed address with
        // #readable_memory_offset before loading through the original arguments.
        for r in found.code {
            let Some(at) = r.address else { continue };
            for seq in r.code.windows(2) {
                let [cmp, branch] = seq else { unreachable!() };
                if cmp.call.is_some()
                    && cmp.insn.store == Some(0)
                    && matches!(cmp.insn.operands(), [_,Operand::Variable(_),Operand::Large(n)] if u32::from(*n)==l.high)
                    && branch.insn.op == Op::Jl
                    && branch.insn.operands() == [Operand::Variable(0), Operand::Small(0)]
                    && let Some(test) = branch.insn.branch
                    && let crate::Target::Address(pc) = (if test.when {
                        test.to
                    } else {
                        crate::Target::Address(branch.insn.next)
                    })
                    && let Ok(index) = r.code.binary_search_by_key(&pc, |l| l.insn.pc)
                    && matches!(r.code[index].insn.op, Op::Loadb | Op::Loadw)
                    && r.code[index].insn.operands() == [Operand::Variable(1), Operand::Variable(2)]
                {
                    parser.checked.insert(at, r.code[index].insn.op);
                    parser.readable.insert(cmp.insn.pc);
                }
            }
        }
        let mem = story.memory();
        let width = u32::from(mem.byte(l.dictionary + 4).ok()?);
        if !matches!(width, 8 | 9) {
            return None;
        }
        let mut dictionary = String::new();
        // ZILF emits pure tables consecutively. Keep the encoded keys, class bits,
        // descending verb IDs and optional adjective byte in their original order.
        for (at, name, size) in
            std::iter::once((l.dictionary, "IF-DICT".to_owned(), 7)).chain(words.iter().map(|w| {
                let key = w
                    .text
                    .chars()
                    .filter(char::is_ascii_alphanumeric)
                    .collect::<String>()
                    .to_ascii_uppercase();
                (w.address, format!("IFW-{}-{key}", w.address), width)
            }))
        {
            write!(dictionary, "<CONSTANT {name} <TABLE (PURE BYTE)").unwrap();
            for byte in mem.slice(at, size).ok()? {
                write!(dictionary, " {byte}").unwrap();
            }
            dictionary.push_str(">>\n");
            parser.names.insert(at, name);
        }
        if l.static_base + 2 != l.dictionary {
            let (source, names) = [2, 1, 3]
                .into_iter()
                .find_map(|version| parser.grammar(story, found, version))?;
            parser.has_grammar = true;
            parser.source = source;
            parser.names.extend(names);
        }
        parser.source.push_str(&dictionary);
        parser.source.push_str("<ROUTINE IF-READ (BUF PARSE \"OPT\" TIME CALLBACK \"AUX\" KEY)\n  <SET KEY <READ .BUF 0 .TIME .CALLBACK>>\n  <COND (.PARSE <LEX .BUF .PARSE ,IF-DICT>)>\n  <RETURN .KEY>>\n");
        Some(parser)
    }

    fn grammar(
        &self,
        story: &Story,
        found: &Symbols<'_>,
        version: u8,
    ) -> Option<(String, BTreeMap<u32, String>)> {
        let l = story.layout();
        let mem = story.memory().until(l.dictionary);
        let word = |at| mem.word(at).ok().map(u32::from);
        let routine = |n| {
            symbol(story, found, n)
                .filter(|s| s.starts_with('R'))
                .unwrap_or_else(|| n.to_string())
        };
        let base = l.static_base;
        let mut pos = word(base)?;
        let width = pos.checked_sub(base)?;
        if width == 0 || !width.is_multiple_of(2) || pos >= l.dictionary {
            return None;
        }
        let mut names = BTreeMap::from([(base, String::from("IF-VERBS"))]);
        let mut source = String::from("<CONSTANT IF-VERBS <TABLE (PURE)");
        let mut lines = String::new();
        for i in 0..width / 2 {
            if word(base + 2 * i)? != pos {
                return None;
            }
            names.insert(pos, format!("IF-SYNTAX-{i}"));
            let count = mem.byte(pos).ok()?;
            write!(source, " IF-SYNTAX-{i}").unwrap();
            write!(
                lines,
                "<CONSTANT IF-SYNTAX-{i} <TABLE (PURE) <BYTE {count}>"
            )
            .unwrap();
            pos += 1;
            for _ in 0..count {
                if version == 1 {
                    for b in mem.slice(pos, 8).ok()? {
                        write!(lines, " <BYTE {b}>").unwrap();
                    }
                    pos += 8;
                    continue;
                }
                let action = word(pos)?;
                write!(lines, " {action}").unwrap();
                pos += 2;
                if version == 3 {
                    for _ in 0..action >> 11 {
                        write!(lines, " {}", word(pos)?).unwrap();
                        pos += 2;
                    }
                    continue;
                }
                loop {
                    let token = mem.byte(pos).ok()?;
                    pos += 1;
                    write!(lines, " <BYTE {token}>").unwrap();
                    if token == 15 {
                        break;
                    }
                    let value = word(pos)?;
                    match token >> 6 {
                        0 => write!(lines, " {value}"),
                        1 => write!(lines, " {}", self.names.get(&value)?),
                        2 => write!(lines, " {}", routine(value as u16)),
                        _ => return None,
                    }
                    .unwrap();
                    pos += 2;
                }
            }
            lines.push_str(">>\n");
        }
        source.push_str(">>\n");
        source.push_str(&lines);
        // GV1 appends a counted table of prepositions with descending byte IDs.
        // GV2 stores preposition addresses directly in the tokens.
        let mut prep = l.dictionary;
        if version == 1 {
            while prep >= pos + 4
                && (l.dictionary - prep) / 4 < 255
                && word(prep - 2)? == 255 - (l.dictionary - prep) / 4
                && self.names.contains_key(&word(prep - 4)?)
            {
                prep -= 4;
            }
        }
        let stride = if version == 3 { 2 } else { 4 };
        if version == 3 {
            while prep >= pos + 2 && self.names.contains_key(&word(prep - 2)?) {
                prep -= 2;
            }
        }
        let end = prep.checked_sub(2)?;
        if pos >= end
            || !(end - pos).is_multiple_of(2)
            || word(end)? != (l.dictionary - prep) / stride
        {
            return None;
        }
        names.insert(pos, "IF-ACTIONS".into());
        // GV1 and GV3 have no stored boundary between actions and filters.
        // Preserve each distinct base addressed by LOADW in the parser.
        if version != 2 {
            for line in found.code.iter().flat_map(|r| &r.code) {
                let ins = line.insn;
                if ins.op == Op::Loadw
                    && let Some(at) = ins.operands().first()?.constant().map(u32::from)
                    && (pos + 2..end).contains(&at)
                    && (at - pos).is_multiple_of(2)
                {
                    names
                        .entry(at)
                        .or_insert_with(|| format!("IF-FILTERS-{at}"));
                }
            }
        }
        for at in (pos..end).step_by(2) {
            if let Some(name) = names.get(&at) {
                if at != pos {
                    source.push_str(">>\n");
                }
                write!(source, "<CONSTANT {name} <TABLE (PURE)").unwrap();
            }
            write!(source, " {}", routine(mem.word(at).ok()?)).unwrap();
        }
        source.push_str(">>\n");
        names.insert(end, "IF-PREPS".into());
        writeln!(source, "<CONSTANT IF-PREPS <TABLE (PURE) {}>>", word(end)?).unwrap();
        if prep < l.dictionary {
            names.insert(prep, "IF-ADJECTIVES".into());
            source.push_str("<CONSTANT IF-ADJECTIVES <TABLE (PURE)");
            for at in (prep..l.dictionary).step_by(stride as usize) {
                write!(source, " {}", self.names.get(&word(at)?)?).unwrap();
                if version == 1 {
                    write!(source, " {}", word(at + 2)?).unwrap();
                }
            }
            source.push_str(">>\n");
        }
        Some((source, names))
    }

    pub fn expression(&self, ins: Insn, args: &[String]) -> Option<String> {
        let ops = ins.operands();
        match ins.op {
            Op::Loadw if ops.first()?.constant() == Some(0) => match ops.get(1)?.constant()? {
                4 => Some(",IF-DICT".into()),
                7 if self.has_grammar => Some(",IF-VERBS".into()),
                _ => None,
            },
            Op::Aread if ops.get(1)?.constant() != Some(0) => {
                Some(format!("<IF-READ {}>", args.join(" ")))
            }
            Op::Tokenise if ops.len() == 2 || ops.get(2)?.constant() == Some(0) => {
                let tail = super::arguments(args.get(3..).unwrap_or_default());
                Some(format!("<LEX {} {} ,IF-DICT{tail}>", args[0], args[1]))
            }
            _ => None,
        }
    }
}

// Inform 7 indexes an array of rulebooks with a checked rulebook number.
// Nonempty lists follow the index and end with -1. Empty lists can share a
// sentinel elsewhere. Some compiler versions append an extra index word.
fn rulebooks(
    memory: crate::layout::Memory<'_>,
    dynamic: &std::ops::Range<u32>,
    base: u32,
    count: u32,
) -> Option<(u32, BTreeSet<u32>)> {
    let end = base + 2 * count;
    if !dynamic.contains(&base) || end >= dynamic.end {
        return None;
    }
    let mut rows = BTreeSet::new();
    for slot in (base..end).step_by(2) {
        let row = u32::from(memory.word(slot).ok()?);
        if row == 0 {
            continue;
        }
        if !dynamic.contains(&row)
            || (base..end).contains(&row)
            || (row < base && memory.word(row).ok()? != u16::MAX)
        {
            return None;
        }
        rows.insert(row);
    }
    let mut lists = rows.range(end..);
    let mut pos = *lists.next()?;
    if pos != end && pos != end + 2 {
        return None;
    }
    let mut nonempty = false;
    loop {
        while memory.word(pos).ok()? != u16::MAX {
            nonempty = true;
            pos += 2;
        }
        pos += 2;
        match lists.next() {
            Some(&next) if next == pos => (),
            Some(_) => return None,
            None => break,
        }
    }
    nonempty.then_some((pos, rows))
}

fn indexed_load(code: &[crate::Line], index: u8, exit: u32) -> Option<u32> {
    for line in code.iter().take_while(|l| l.insn.pc < exit) {
        let ins = line.insn;
        if let (Op::Loadw, [Operand::Large(at), Operand::Variable(j)]) = (ins.op, ins.operands())
            && index == *j
        {
            return Some(u32::from(*at));
        }
        if ins.store == Some(index)
            || !line.successors.contains(&ins.next)
            || (ins.op == Op::Store && ins.operands()[0].constant() == Some(u16::from(index)))
        {
            break;
        }
    }
    None
}

pub(super) fn rulebook_tables(
    story: &Story,
    found: &Symbols<'_>,
    dynamic: &std::ops::Range<u32>,
    bounds: &mut BTreeSet<u32>,
    pointers: &mut BTreeSet<u32>,
) -> BTreeSet<u32> {
    let mem = story.memory().until(dynamic.end);
    let mut records = BTreeSet::new();
    let routine_array = |start: u32, end: u32, nullable: bool| {
        (end - start).is_multiple_of(2)
            && (start..end).step_by(2).all(|slot| {
                mem.word(slot).is_ok_and(|v| {
                    if v == 0 {
                        nullable
                    } else {
                        found
                            .code
                            .binary_search_by_key(&story.layout().routine(v), crate::Routine::start)
                            .is_ok()
                    }
                })
            })
    };
    for r in found.code {
        for (index, line) in r.code.iter().enumerate() {
            let cmp = line.insn;
            if cmp.op != Op::Jl {
                continue;
            }
            let [Operand::Variable(i), limit] = cmp.operands() else {
                continue;
            };
            let Some(count) = limit.constant().map(u32::from) else {
                continue;
            };
            let Some(crate::Branch { when: false, to }) = cmp.branch else {
                continue;
            };
            let exit = match to {
                crate::Target::Address(pc) => pc,
                crate::Target::Return(_) => cmp.next + 1,
            };
            // A guarded load can follow tracing calls before dispatch.
            let Some(base) = indexed_load(&r.code[index + 1..], *i, exit) else {
                continue;
            };
            let end = base + count * 2;
            if !dynamic.contains(&base)
                || count == 0
                || end > dynamic.end
                || records.contains(&base)
            {
                continue;
            }
            // Direct dispatch arrays contain packed routine addresses instead
            // of byte pointers to terminated lists.
            let direct = routine_array(base, end, false);
            let (stop, rows) = if direct {
                (end, BTreeSet::new())
            } else if let Some(books) = rulebooks(mem, dynamic, base, count) {
                books
            } else {
                continue;
            };
            // Do not split a word on inferred packed string or routine values.
            bounds.retain(|&v| !(base..stop).contains(&v));
            pointers.retain(|&v| !(base..stop).contains(&v));
            if stop < dynamic.end {
                bounds.insert(stop);
            }
            bounds.insert(base);
            bounds.extend(&rows);
            records.insert(base);
            records.extend(rows.range(base..));
            if direct {
                continue;
            }
            for slot in (base..end).step_by(2) {
                if mem.word(slot).ok() != Some(0) {
                    pointers.insert(slot);
                }
            }
        }
    }
    // Callback loops test a loaded word for zero before dispatch.
    // All non-null entries must resolve to routine headers.
    if !records.is_empty() {
        for pair in found.code.iter().flat_map(|r| r.code.windows(2)) {
            let [first, check] = pair else { unreachable!() };
            let (Op::Loadw, [Operand::Large(base), Operand::Variable(_)], Some(dst)) =
                (first.insn.op, first.insn.operands(), first.insn.store)
            else {
                continue;
            };
            if check.insn.op != Op::Jz || check.insn.operands() != [Operand::Variable(dst)] {
                continue;
            }
            let base = u32::from(*base);
            if !dynamic.contains(&base) || !bounds.contains(&base) || records.contains(&base) {
                continue;
            }
            let end = bounds
                .range(base + 1..dynamic.end)
                .next()
                .copied()
                .unwrap_or(dynamic.end);
            if routine_array(base, end, true) {
                pointers.retain(|&v| !(base..end).contains(&v));
                records.insert(base);
            }
        }
    }
    records
}

// Inform's property dispatcher receives an object and a property number,
// then invokes words loaded from the property's data as packed routines.
pub(super) fn called_properties(code: &[crate::Routine]) -> BTreeSet<u16> {
    let mut dispatchers = BTreeSet::new();
    for r in code {
        let Some(address) = r.address else { continue };
        let mut bases = [false; 16];
        for pair in r.code.windows(2) {
            let (ins, next) = (pair[0].insn, pair[1].insn);
            if let (Op::Loadw, [Operand::Variable(v @ 1..=15), _], Some(result)) =
                (ins.op, ins.operands(), ins.store)
                && bases[usize::from(*v)]
                && ins.next == next.pc
                && next.routine() == Some(Operand::Variable(result))
            {
                dispatchers.insert(address);
                break;
            }
            if let Some(v @ 1..=15) = ins.store {
                bases[usize::from(v)] = ins.op == Op::GetPropAddr
                    && ins.operands() == [Operand::Variable(1), Operand::Variable(2)];
            }
            if ins.op == Op::Store
                && let Some(v @ 1..=15) = ins.operands()[0].constant()
            {
                bases[usize::from(v)] = false;
            }
        }
    }
    code.iter()
        .flat_map(|r| &r.code)
        .filter(|l| l.call.is_some_and(|at| dispatchers.contains(&at)))
        .filter_map(|l| l.insn.operands().get(2)?.constant())
        .collect()
}
