//! Declarations for the object tree, dictionary and global data.
use super::{Kind, quote, symbol, types::TableUse};
use crate::{Error, Object, Op, Operand, Story, Word};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write,
};

pub(super) fn object_name(object: &Object, player: Option<u16>) -> String {
    if player == Some(object.id) {
        return "PLAYER".into();
    }
    let mut name = format!("O{}", object.id);
    for part in object
        .name
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|p| !p.is_empty())
    {
        name.push('-');
        name.push_str(&part.to_ascii_uppercase());
    }
    name
}

/// Internal words such as the parser's end marker can contain atom delimiters.
fn word_atom(word: &Word, prefix: &str) -> String {
    let mut name = String::from(prefix);
    for c in word.text.chars() {
        if (name.is_empty() && c.is_ascii_digit())
            || (!c.is_ascii_alphanumeric() && !matches!(c, '-' | '$' | '?'))
        {
            name.push('\\');
        }
        name.push(c.to_ascii_uppercase());
    }
    name
}

pub(super) fn grammar_word(word: &Word) -> bool {
    !word.text.is_empty() && word.text.bytes().all(|c| c.is_ascii_graphic())
}

pub(super) fn word_name(word: &Word) -> Option<String> {
    grammar_word(word).then(|| word_atom(word, "W?"))
}

pub(super) fn atom(word: &Word) -> String {
    word_atom(word, "")
}

// The low bits of an old-parser entry select the role stored first (ZILF Guide, VOC).
pub(super) fn role(word: &Word, bit: u8) -> Option<u8> {
    let &[bits, first, second] = word.data.as_slice() else {
        return None;
    };
    let primary = match bits & 3 {
        1 => 64,
        2 => 32,
        3 => 16,
        _ if bits & 8 != 0 => 8,
        _ if bits & 4 != 0 => 4,
        _ => 128,
    };
    (bits & bit != 0).then_some(if primary == bit { first } else { second })
}

fn vocabulary(
    out: &mut String,
    words: &[Word],
    names: &mut [String],
    prepositions: &BTreeMap<u8, u32>,
    separate_verbs: &BTreeSet<u32>,
) {
    let mut defined = BTreeSet::new();
    for word in words {
        if role(word, 128).is_some() && word.data[0] & 3 == 0 {
            writeln!(out, "<VOC {} NOUN>", quote(&word.text.to_ascii_uppercase())).unwrap();
            defined.insert(word.address);
        }
    }
    for (bit, kind) in [
        (32, "ADJ"),
        (16, "DIR"),
        (64, "VERB"),
        (8, "PREP"),
        (4, "BUZZ"),
    ] {
        let mut groups: BTreeMap<_, Vec<_>> = BTreeMap::new();
        for word in words {
            if let Some(id) = role(word, bit)
                && (bit != 64 || !separate_verbs.contains(&word.address))
                && (bit == 4 || grammar_word(word))
            {
                groups.entry(usize::from(id)).or_default().push(word);
            }
        }
        if bit == 8 {
            for (&id, &address) in prepositions {
                if let Some(group) = groups.get_mut(&usize::from(id))
                    && let Some(index) = group.iter().position(|word| word.address == address)
                {
                    group[..=index].rotate_right(1);
                }
            }
        }
        if matches!(bit, 16 | 32) {
            for group in groups.values_mut() {
                group.sort_by_key(|w| std::cmp::Reverse(w.text.len()));
            }
        }
        if bit == 16 {
            let mut list = Vec::new();
            // ZILF assigns consecutive property numbers starting at the maximum.
            let first = groups
                .keys()
                .copied()
                .find(|&n| n > 0)
                .unwrap_or(names.len());
            for id in (first..names.len()).rev() {
                if let Some(group) = groups.get(&id) {
                    names[id] = atom(group[0]);
                }
                list.push(names[id].clone());
            }
            if !list.is_empty() {
                writeln!(out, "<DIRECTIONS {}>", list.join(" ")).unwrap();
                for (id, name) in names.iter().enumerate().skip(first) {
                    if !groups.contains_key(&id) {
                        writeln!(out, "<PUTPROP {name} PROPSPEC>").unwrap();
                    }
                }
            }
        }
        // A word defined before it becomes a synonym leaves its old number
        // vacant. Reserve those slots so literal IDs still match.
        let mut aliases: Vec<_> = groups
            .values()
            .flat_map(|g| g[1..].iter().map(|w| w.text.as_str()))
            .collect();
        // V3 compares six Z-characters. Longer spellings of a full word
        // share one dictionary entry, taking the last adjective number.
        let full = groups
            .iter()
            .find(|(_, g)| {
                g[0].text.len() == 6 && g[0].text.bytes().all(|b| b.is_ascii_alphabetic())
            })
            .map(|(&id, g)| (id, g[0].text.as_str()));
        let mut reserved = false;
        let mut previous = 256;
        let mut synonyms = String::new();
        for (id, group) in groups.into_iter().rev() {
            if matches!(bit, 32 | 8 | 64) {
                for slot in id + 1..previous {
                    if let Some(alias) = aliases.pop() {
                        writeln!(out, "<VOC {} {kind}>", quote(&alias.to_ascii_uppercase()))
                            .unwrap();
                    } else if bit == 32
                        && let Some((last, word)) = full
                        && last > 0
                        && last <= id
                    {
                        let mut name = word.to_ascii_uppercase();
                        if reserved {
                            write!(name, "-{slot}").unwrap();
                        }
                        reserved = true;
                        writeln!(out, "<VOC {} ADJ>", quote(&name)).unwrap();
                    } else {
                        break;
                    }
                }
                previous = id;
            }
            let main = atom(group[0]);
            if bit == 16 {
                if names.get(id) != Some(&main) {
                    continue;
                }
            } else if reserved && full.is_some_and(|(last, _)| last == id) {
                writeln!(out, "<VOC \"{main}-ADJ\" ADJ>").unwrap();
            } else {
                writeln!(
                    out,
                    "<VOC {} {kind}>",
                    quote(&group[0].text.to_ascii_uppercase())
                )
                .unwrap();
            }
            defined.insert(group[0].address);
            for synonym in &group[1..] {
                if kind == "BUZZ" || id == 0 {
                    writeln!(
                        out,
                        "<VOC {} {kind}>",
                        quote(&synonym.text.to_ascii_uppercase())
                    )
                    .unwrap();
                } else {
                    writeln!(synonyms, "<{kind}-SYNONYM {main} {}>", atom(synonym)).unwrap();
                }
                defined.insert(synonym.address);
            }
        }
        out.push_str(&synonyms);
    }
    for word in words {
        if matches!(word.text.as_str(), "" | "." | "," | "'" | "\"") {
            continue;
        }
        if role(word, 128).is_some() && word.data[0] & 3 != 0 {
            writeln!(out, "<VOC {} NOUN>", quote(&word.text.to_ascii_uppercase())).unwrap();
        } else if !defined.contains(&word.address) {
            writeln!(out, "<VOC {}>", quote(&word.text.to_ascii_uppercase())).unwrap();
        }
    }
}

fn number(bytes: &[u8]) -> u16 {
    u16::from_be_bytes([bytes[0], bytes[1]])
}

fn words_in(data: &[u8]) -> impl Iterator<Item = u16> {
    data.as_chunks::<2>()
        .0
        .iter()
        .copied()
        .map(u16::from_be_bytes)
}

fn used(found: &super::Symbols<'_>, limit: Option<u32>, required: u32) -> u32 {
    let used = found
        .found
        .xrefs
        .globals
        .keys()
        .next_back()
        .map_or(0, |&n| u32::from(n) - 15)
        .max(required);
    used.min(limit.unwrap_or(used))
}

// ZILF reserves four globals for parser tables.
pub(super) fn soft_globals(found: &super::Symbols<'_>, limit: Option<u32>, required: u32) -> bool {
    used(found, limit, required) > 236
}

pub(super) fn address_operand(op: Op, i: usize) -> bool {
    matches!(
        (op, i),
        (
            Op::Loadw | Op::Loadb | Op::Storew | Op::Storeb | Op::PrintTable,
            0
        ) | (Op::CopyTable | Op::Sread | Op::Aread | Op::Tokenise, 0 | 1)
            | (Op::ScanTable | Op::OutputStream, 1)
    )
}

// Read-only tables may also occupy the space between two runs of code.
fn pure_end(layout: &crate::Layout, found: &super::Symbols<'_>, at: u32) -> Option<u32> {
    let i = found
        .code
        .partition_point(|r| r.address.unwrap_or(r.entry) <= at);
    let next = found.code.get(i)?;
    let end = next.address.unwrap_or(next.entry.saturating_sub(1));
    if i > 0 {
        let previous = &found.code[i - 1];
        let limit = previous.code.last()?.insn.next;
        if at < limit || layout.routines_from(limit).next()? >= end {
            return None;
        }
    }
    (at < end).then_some(end)
}

/// A static table can precede high memory or occupy a gap between routines.
pub(super) fn initial_tables(
    story: &Story,
    found: &super::Symbols<'_>,
    globals: &mut [super::ir::Global],
) {
    let layout = story.layout();
    let low = layout.static_base..layout.high;
    let mut bounds: BTreeSet<_> = globals
        .iter()
        .filter(|g| g.span.is_some())
        .map(|g| u32::from(g.initial))
        .filter(|at| low.contains(at))
        .collect();
    bounds.extend([
        layout.dictionary,
        layout.abbreviations,
        layout.high,
        1 << 16,
    ]);
    bounds.extend(found.tables.range(layout.high..).copied());
    for g in globals {
        let from = u32::from(g.initial);
        if from < layout.static_base || g.span.is_none() {
            continue;
        }
        let limit = *bounds.range(from + 1..).next().unwrap();
        let end =
            if low.contains(&from) && found.types.globals[usize::from(g.variable)] == Kind::Table {
                limit
            } else if found.tables.contains(&from)
                && let Some(stop) = pure_end(layout, found, from)
            {
                limit.min(stop)
            } else {
                continue;
            };
        let memory = story.memory().until(end);
        if let Ok(n) = memory.word(from)
            && let Ok(payload) = memory.slice(from + 2, 2 * u32::from(n))
        {
            g.counted_words = Some(words_in(payload).collect());
        }
    }
}

// A counted vector follows its length-prefixed rows in declaration order.
fn counted_rows(
    memory: crate::layout::Memory<'_>,
    at: u32,
    start: u32,
    parallel: bool,
) -> Option<Vec<u32>> {
    let word = |address| memory.word(address).ok().map(u32::from);
    let count = word(at)?;
    let first = word(at + 2)?;
    if count == 0 || first < start || first + 2 * count > at {
        return None;
    }
    let mut next = first;
    let mut rows = Vec::new();
    for i in 1..=count {
        if word(at + 2 * i)? != next || next >= at {
            return None;
        }
        rows.push(next);
        next += 2 + 2 * word(next)?;
    }
    (next + if parallel { 2 * count } else { 0 } == at).then_some(rows)
}

// A topic index can follow a parallel vector of state pointers. Each topic
// contains a title and points to consecutive counted lists of hints.
fn nested_lists(
    memory: crate::layout::Memory<'_>,
    root: u32,
    start: u32,
) -> Option<Vec<(u32, u32)>> {
    let rows = counted_rows(memory, root, start, true)?;
    let mut next = None;
    let mut links = Vec::new();
    for (i, &row) in rows.iter().enumerate() {
        links.push((root + 2 + 2 * i as u32, row));
        let count = u32::from(memory.word(row).ok()?);
        if count < 2 {
            return None;
        }
        for j in 2..=count {
            let slot = row + 2 * j;
            let child = u32::from(memory.word(slot).ok()?);
            if child < start || child >= rows[0] || next.is_some_and(|n| n != child) {
                return None;
            }
            links.push((slot, child));
            next = Some(child + 2 + 2 * u32::from(memory.word(child).ok()?));
        }
    }
    (next == Some(rows[0])).then_some(links)
}

// Alias records point to consecutive noun and optional adjective lists,
// followed by the display name and flags.
fn alias_lists(
    memory: crate::layout::Memory<'_>,
    start: u32,
    base: u32,
    end: u32,
    word: impl Fn(u32) -> bool,
) -> Option<Vec<(u32, u32)>> {
    let header = base.checked_sub(2)?;
    let count = u32::from(memory.word(header).ok()?);
    if count == 0 || !count.is_multiple_of(4) || base + 2 * count > end {
        return None;
    }
    let mut next = u32::from(memory.word(base).ok()?);
    if next < start || next >= base {
        return None;
    }
    let mut links = Vec::new();
    for row in (base..base + 2 * count).step_by(8) {
        for slot in [row, row + 2] {
            let target = u32::from(memory.word(slot).ok()?);
            if slot != row && target == 0 {
                continue;
            }
            if target != next {
                return None;
            }
            let count = u32::from(memory.word(target).ok()?);
            next = target + 2 + 2 * count;
            if count == 0
                || next > base
                || !words_in(memory.slice(target + 2, 2 * count).ok()?).all(|n| word(u32::from(n)))
            {
                return None;
            }
            links.push((slot, target));
        }
    }
    (next == header).then_some(links)
}

// A list of phrases may reference a contiguous pool of counted words.
fn phrase_pool(
    memory: crate::layout::Memory<'_>,
    dynamic: &std::ops::Range<u32>,
    rows: impl Iterator<Item = u32>,
) -> Option<Vec<(u32, u32)>> {
    let mut pool = Vec::new();
    let mut next = None;
    for row in rows {
        let count = u32::from(memory.word(row).ok()?);
        for slot in (row + 2..row + 2 + 2 * count).step_by(2) {
            let at = u32::from(memory.word(slot).ok()?);
            if !dynamic.contains(&at) || next.is_some_and(|n| n != at) {
                return None;
            }
            let size = u32::from(memory.byte(at).ok()?);
            if size == 0
                || at + 1 + size > dynamic.end
                || !memory
                    .slice(at + 1, size)
                    .ok()?
                    .iter()
                    .all(u8::is_ascii_graphic)
            {
                return None;
            }
            next = Some(at + 1 + size);
            pool.push((slot, at));
        }
    }
    (pool.len() > 1).then_some(pool)
}

fn padded_name(data: &[u8]) -> bool {
    let Some((&size, bytes)) = data.split_first() else {
        return false;
    };
    let Some((name, padding)) = bytes.split_at_checked(usize::from(size)) else {
        return false;
    };
    !(name.is_empty() && padding.is_empty())
        && name.iter().all(u8::is_ascii_graphic)
        && padding.iter().all(|&c| c == b' ')
}

fn form_record(bytes: &[u8]) -> bool {
    bytes.len() >= 12
        && bytes.len() == 12 + usize::from(bytes[9])
        && number(&bytes[10..]) <= u16::from(bytes[9])
        && bytes[9] != 0
}

fn rotating_text(bytes: &[u8], found: &super::Symbols<'_>) -> bool {
    bytes.len() >= 6
        && 2 + 2 * usize::from(number(bytes)) == bytes.len()
        && number(&bytes[2..]) <= number(bytes)
        && words_in(&bytes[4..]).all(|n| found.strings.contains(&n))
}

// Infer the index length from the distance to its first record.
fn record_prefix(bytes: &[u8], base: u32, start: u32) -> Option<(u32, u32, u32)> {
    let mut items = words_in(bytes).map(u32::from);
    let first = items.next()?;
    let stride = items.next()?.checked_sub(first)?;
    let distance = base.checked_sub(first)?;
    let count = distance.checked_div(stride)?;
    if first < start || count < 2 || stride * count != distance {
        return None;
    }
    let index = bytes.get(..2 * count as usize)?;
    words_in(index)
        .enumerate()
        .all(|(i, n)| u32::from(n) == first + stride * i as u32)
        .then_some((first, stride, count))
}

fn record_vector(bytes: &[u8], base: u32, start: u32) -> Option<(u32, u32, u32)> {
    let data = bytes.strip_suffix(&[0, 0])?;
    let records = record_prefix(data, base, start)?;
    (data.len() == 2 * records.2 as usize).then_some(records)
}

// Dictionary-keyed records can carry length-prefixed ZSCII labels.
fn labels(data: &[u8], key: impl Fn(u16) -> bool) -> Option<(usize, usize)> {
    if !key(number(data.get(..2)?)) {
        return None;
    }
    let width = 4 + 2 * words_in(data.get(4..)?).position(&key)?;
    let count = data
        .chunks_exact(width)
        .take_while(|row| {
            let size = usize::from(number(&row[2..]));
            key(number(row))
                && size > 0
                && size <= width - 4
                && row[4..4 + size].iter().all(u8::is_ascii_graphic)
                && row[4 + size..].iter().all(|&b| b == 0)
        })
        .count();
    (count > 1).then_some((width, count))
}

pub(super) struct Tables {
    pub bounds: BTreeSet<u32>,
    pub pointers: BTreeSet<u32>,
    pub forms: BTreeSet<u32>,
    pub shuffled: BTreeSet<u16>,
    pub text_tables: BTreeSet<u32>,
    pub byte_vectors: BTreeSet<u32>,
    pub rulebooks: BTreeSet<u32>,
}

pub(super) fn tables(
    story: &Story,
    found: &super::Symbols<'_>,
    objects: &[Object],
    dictionary: &[Word],
    limit: Option<u32>,
) -> Result<Tables, Error> {
    let used = used(found, limit, 0);
    let layout = story.layout();
    let memory = story.memory();
    let values = memory.slice(layout.globals, used * 2)?;
    let table = story.object_table(objects)?;
    let start = table
        .properties
        .iter()
        .map(|&(_, end)| end)
        .max()
        .unwrap_or(table.entries.1)
        .max(layout.globals + used * 2);
    let dynamic = start.min(layout.static_base)..layout.static_base;
    let in_data = |at: &u32| {
        dynamic.contains(at) || (*at >= layout.high && pure_end(layout, found, *at).is_some())
    };
    let mut bounds: BTreeSet<_> = words_in(values).map(u32::from).filter(in_data).collect();
    bounds.extend(found.types.induction_bases.iter().copied().filter(in_data));
    let checked = found.inform.as_ref().map(|parser| &parser.checked);
    bounds.extend(found.types.computed_bases.iter().copied().filter(in_data));
    bounds.extend(
        found
            .code
            .iter()
            .flat_map(|r| r.locals.iter().copied())
            .map(u32::from)
            .filter(in_data),
    );
    let mut words = BTreeSet::new();
    let mut byte_indexed = BTreeSet::new();
    let mut byte_vectors = BTreeSet::new();
    let mut word_writes = BTreeSet::new();
    let mut text_tables = BTreeSet::new();
    for line in found.code.iter().flat_map(|r| &r.code) {
        let ins = line.insn;
        for (i, &op) in ins.operands().iter().enumerate() {
            let access = line.call.and_then(|at| {
                if i == 1
                    && let Some(load) = checked.and_then(|loads| loads.get(&at))
                {
                    return Some(if *load == Op::Loadw {
                        TableUse::Word
                    } else {
                        TableUse::Byte
                    });
                }
                let access = *found.types.table_parameters.get(&(at, i))?;
                let actual = match op {
                    Operand::Variable(v @ 16..) => &found.types.globals[usize::from(v)],
                    Operand::Large(_) => found.types.literals.get(&(ins.pc, i))?,
                    _ => return None,
                };
                (*actual == Kind::Table).then_some(access)
            });
            if !address_operand(ins.op, i)
                && access.is_none()
                && !(matches!(op, Operand::Large(_))
                    && ins.op == Op::Store
                    && found.types.literals.get(&(ins.pc, i)) == Some(&Kind::Table))
            {
                continue;
            }
            let at = match op {
                Operand::Variable(v) if v >= 16 && u32::from(v) - 16 < used => {
                    memory.word(layout.globals + 2 * (u32::from(v) - 16))?
                }
                Operand::Large(n) => n,
                _ => continue,
            };
            let at = u32::from(at);
            if in_data(&at) {
                bounds.insert(at);
                if line
                    .call
                    .is_some_and(|target| found.types.text_parameters.contains(&(target, i)))
                {
                    text_tables.insert(at);
                }
                // Stream three stores a word count before the captured bytes.
                if ins.op == Op::OutputStream
                    && ins.operands()[0].constant() == Some(3)
                    && dynamic.contains(&(at + 2))
                {
                    bounds.insert(at + 2);
                }
                if ins.op == Op::Loadb
                    || access == Some(TableUse::Byte)
                    || (ins.op == Op::ScanTable
                        && ins.operands().get(3).and_then(|x| x.constant()) == Some(1))
                {
                    byte_vectors.insert(at);
                } else if ins.op == Op::Storew {
                    word_writes.insert(at);
                }
                if access == Some(TableUse::Byte) {
                    byte_indexed.insert(at);
                }
                if ins.op == Op::Loadw || access == Some(TableUse::Word) {
                    words.insert(at);
                }
            }
        }
    }
    let uses = &found.types;
    let mut pointers = BTreeSet::new();
    // A shared direction selector can read exit records through any direction.
    let dirs = &found.actions.directions;
    let indirect = dirs
        .iter()
        .any(|&id| uses.properties.get(&u16::from(id)) == Some(&Kind::Table))
        && objects
            .iter()
            .flat_map(|o| &o.properties)
            .filter(|p| dirs.contains(&p.id))
            .all(|p| {
                p.data.len() == 2
                    && (number(&p.data) == 0 || dynamic.contains(&u32::from(number(&p.data))))
            });
    for p in objects.iter().flat_map(|object| &object.properties) {
        if p.data.len() == 2
            && (uses.properties.get(&u16::from(p.id)) == Some(&Kind::Table)
                || indirect && dirs.contains(&p.id))
        {
            let address = u32::from(number(&p.data));
            if in_data(&address) {
                bounds.insert(address);
                pointers.insert(p.address);
            }
        }
    }
    // An index byte followed by a pointer into a length-prefixed word table.
    for at in byte_indexed {
        if dynamic.contains(&at) && bounds.range(at + 1..).next() == Some(&(at + 3)) {
            let index = u32::from(memory.byte(at)?);
            let target = u32::from(memory.word(at + 1)?);
            if target >= layout.high
                && let Some(end) = pure_end(layout, found, target)
                && target + 2 <= end
            {
                let count = u32::from(memory.word(target)?);
                if (1..=count).contains(&index) && target + 2 + 2 * count <= end {
                    bounds.insert(target);
                    pointers.insert(at + 1);
                }
            }
        }
    }
    for &v in &uses.text_tables {
        if u32::from(v) - 16 < used {
            let base = memory.word(layout.globals + 2 * (u32::from(v) - 16))?;
            text_tables.insert(u32::from(base));
        }
    }
    // A counted index may be copied from a global before it is used.
    for &base in bounds.range(dynamic.clone()) {
        let Ok(count) = memory.word(base).map(u32::from) else {
            continue;
        };
        if count > 1 && base + 2 + count * 2 <= dynamic.end {
            let first = u32::from(memory.word(base + 2)?);
            if first < base && dynamic.contains(&first) && (base - first).is_multiple_of(count) {
                words.insert(base);
            }
        }
    }
    // A vector of counted tables follows the last of its children.
    let mut roots = BTreeSet::new();
    for root in bounds.iter().copied().collect::<Vec<_>>() {
        let (start, limit) = if dynamic.contains(&root) {
            (dynamic.start, dynamic.end)
        } else {
            (layout.high, pure_end(layout, found, root).unwrap())
        };
        let mut group = Vec::new();
        let mut end = None;
        let mut cursor = root;
        while cursor + 2 <= limit {
            let target = u32::from(memory.word(cursor)?);
            if target >= root {
                break;
            }
            let Some(rows) = counted_rows(memory, target, start, false) else {
                break;
            };
            if end.is_some_and(|prev| prev != rows[0])
                || (!dynamic.contains(&root) && pure_end(layout, found, rows[0]) != Some(limit))
            {
                break;
            }
            end = Some(target + 2 + 2 * rows.len() as u32);
            group.push((cursor, target, rows));
            if end == Some(root) {
                let phrases = group.iter().flat_map(|(_, _, rows)| rows.iter().copied());
                if let Some(pool) = phrase_pool(memory, &dynamic, phrases) {
                    for (slot, at) in pool {
                        bounds.insert(at);
                        pointers.insert(slot);
                        let end = at + 1 + u32::from(memory.byte(at)?);
                        if end < dynamic.end {
                            bounds.insert(end);
                        }
                    }
                }
                roots.insert(root);
                for (slot, table, rows) in group {
                    bounds.insert(table);
                    pointers.insert(slot);
                    for (i, row) in rows.into_iter().enumerate() {
                        pointers.insert(table + 2 + 2 * i as u32);
                        bounds.insert(row);
                        let count = u32::from(memory.word(row)?);
                        let data = memory.slice(row + 2, count * 2)?;
                        if words_in(data).all(|n| n <= 255 || found.strings.contains(&n)) {
                            text_tables.insert(row);
                        }
                    }
                }
                break;
            }
            cursor += 2;
        }
    }
    for &root in words.range(layout.high..) {
        if let Some(links) = nested_lists(memory, root, layout.high) {
            for (slot, target) in links {
                pointers.insert(slot);
                bounds.insert(target);
                if slot < root {
                    text_tables.insert(target);
                }
            }
        }
    }
    // Uncounted indexes can follow consecutive length-prefixed word lists.
    let mut children = Vec::new();
    for &base in bounds.range(layout.high..) {
        let Some(limit) = pure_end(layout, found, base) else {
            continue;
        };
        let end = bounds
            .range(base + 1..)
            .next()
            .map_or(limit, |n| limit.min(*n));
        let mut next = None;
        let mark = children.len();
        for slot in (base..end.saturating_sub(1)).step_by(2) {
            let row = u32::from(memory.word(slot)?);
            if row < layout.high
                || row >= base
                || next.is_some_and(|n| n != row)
                || pure_end(layout, found, row) != Some(limit)
            {
                break;
            }
            children.push((slot, row));
            next = Some(row + 2 + 2 * u32::from(memory.word(row)?));
            if next >= Some(base) {
                break;
            }
        }
        if next != Some(base) || children.len() - mark < 2 {
            children.truncate(mark);
        }
    }
    for (slot, row) in children {
        pointers.insert(slot);
        bounds.insert(row);
    }
    // Word tables can hold byte addresses of buffers or other tables.
    // Tables are emitted before the vectors naming them. A vector
    // establishes boundaries for earlier, otherwise anonymous, data.
    byte_vectors.retain(|at| !words.contains(at) && !word_writes.contains(at));
    for at in words.into_iter().rev() {
        let end = if dynamic.contains(&at) {
            dynamic.end
        } else {
            pure_end(layout, found, at).unwrap()
        };
        let end = bounds.range(at + 1..).next().map_or(end, |&n| n.min(end));
        let data = memory.slice(at, end - at)?;
        if data.len() >= 6
            && 2 + 2 * usize::from(number(data)) == data.len()
            && words_in(&data[2..])
                .skip_while(|&n| n == 0)
                .all(|n| found.strings.contains(&n))
            && words_in(&data[2..]).any(|n| n != 0)
            && !words_in(&data[2..]).any(|n| bounds.contains(&u32::from(n)))
        {
            text_tables.insert(at);
        }
        let mut items = words_in(data);
        if let Some(count) = items.next().map(usize::from)
            && count > 1
            && 2 + count * 2 <= data.len()
        {
            let rows: Vec<_> = items.take(count).map(u32::from).collect();
            if rows[0] < at
                && dynamic.contains(&rows[0])
                && rows[1] > rows[0]
                && rows
                    .iter()
                    .copied()
                    .skip(1)
                    .chain([at])
                    .zip(&rows)
                    .all(|(end, &row)| end.checked_sub(row) == Some(rows[1] - rows[0]))
            {
                for (i, &row) in rows.iter().enumerate() {
                    bounds.insert(row);
                    pointers.insert(at + 2 + 2 * i as u32);
                    for (j, value) in words_in(memory.slice(row, rows[1] - rows[0])?).enumerate() {
                        if roots.contains(&u32::from(value)) {
                            pointers.insert(row + 2 * j as u32);
                        }
                    }
                }
                continue;
            }
        }
        for (i, n) in words_in(data).enumerate() {
            if in_data(&u32::from(n)) && !(text_tables.contains(&at) && found.strings.contains(&n))
            {
                pointers.insert(at + 2 * i as u32);
                bounds.insert(u32::from(n));
            }
        }
    }
    // A two-word descriptor can follow a counted name padded with spaces.
    for base in bounds.iter().copied().collect::<Vec<_>>() {
        let limit = if dynamic.contains(&base) {
            dynamic.end
        } else {
            pure_end(layout, found, base).unwrap_or(base)
        };
        if base + 4 > limit {
            continue;
        }
        let name = u32::from(memory.word(base)?);
        if name >= base || !in_data(&name) || dynamic.contains(&name) != dynamic.contains(&base) {
            continue;
        }
        if padded_name(memory.slice(name, base - name)?) {
            bounds.insert(name);
            byte_vectors.insert(name);
            pointers.insert(base);
            let target = u32::from(memory.word(base + 2)?);
            if bounds.contains(&target) {
                pointers.insert(base + 2);
            }
        }
    }
    // A handler may be followed by a pointer to its preceding counted list.
    let mut handlers = Vec::new();
    for &base in bounds.range(layout.high..) {
        if pure_end(layout, found, base).is_none_or(|limit| base + 4 > limit)
            || super::routine_symbol(story, found, memory.word(base)?).is_none()
        {
            continue;
        }
        let list = u32::from(memory.word(base + 2)?);
        if list >= layout.high
            && list < base
            && list + 2 + 2 * u32::from(memory.word(list)?) == base
            && pure_end(layout, found, list) == pure_end(layout, found, base)
        {
            handlers.push((base + 2, list));
        }
    }
    for (slot, list) in handlers {
        pointers.insert(slot);
        bounds.insert(list);
    }
    // A counted vector may index pairs of a counted word list and its handler.
    let mut pairs = Vec::new();
    for &base in bounds.range(layout.high..) {
        let Ok(count) = memory.word(base).map(u32::from) else {
            continue;
        };
        if count == 0 || pure_end(layout, found, base).is_none_or(|end| base + 2 + count * 2 > end)
        {
            continue;
        }
        let mut end = base;
        let mark = pairs.len();
        for i in (1..=count).rev() {
            let slot = base + 2 * i;
            let row = u32::from(memory.word(slot)?);
            if row + 4 != end || row < layout.high {
                break;
            }
            let list = u32::from(memory.word(row)?);
            if list < layout.high
                || list >= row
                || list + 2 + 2 * u32::from(memory.word(list)?) != row
                || super::routine_symbol(story, found, memory.word(row + 2)?).is_none()
            {
                break;
            }
            pairs.push((slot, row, list));
            end = list;
        }
        if pairs.len() - mark != count as usize {
            pairs.truncate(mark);
        }
    }
    for (slot, row, list) in pairs {
        bounds.extend([row, list]);
        pointers.extend([slot, row]);
    }
    let mut aliases = Vec::new();
    for &base in bounds.range(layout.high..) {
        let Some(&end) = bounds.range(base + 1..).next() else {
            continue;
        };
        if pure_end(layout, found, base).is_some_and(|limit| end <= limit)
            && let Some(links) = alias_lists(memory, layout.high, base, end, |n| {
                dictionary.binary_search_by_key(&n, |w| w.address).is_ok()
            })
        {
            aliases.extend(links);
        }
    }
    // Vocabulary lists precede the record. A later record can reuse a list.
    for &base in bounds.range(layout.high..) {
        let Some(limit) = pure_end(layout, found, base) else {
            continue;
        };
        let list_end = |slot: u32| -> Option<(u32, u32)> {
            let row = u32::from(memory.word(slot).ok()?);
            if row < layout.high || row >= base || pure_end(layout, found, row) != Some(limit) {
                return None;
            }
            let count = u32::from(memory.word(row).ok()?);
            let end = row + 2 + 2 * count;
            (count > 0
                && end <= base
                && words_in(memory.slice(row + 2, count * 2).ok()?).all(|n| {
                    dictionary
                        .binary_search_by_key(&u32::from(n), |w| w.address)
                        .is_ok()
                }))
            .then_some((row, end))
        };
        for slot in [base, base + 4] {
            if slot + 4 <= limit
                && let Some((first, a)) = list_end(slot)
                && let Some((second, b)) = list_end(slot + 2)
                && a.max(b) == base
                && (a <= second || b <= first)
            {
                aliases.extend([(slot, first), (slot + 2, second)]);
            }
        }
    }
    for (slot, target) in aliases {
        pointers.insert(slot);
        bounds.insert(target);
    }
    // A vector of byte addresses can immediately follow fixed-width records.
    let mut rows = Vec::new();
    for &base in bounds.range(layout.high..) {
        let end = bounds
            .range(base + 1..)
            .next()
            .copied()
            .unwrap_or(layout.high);
        if end <= base || pure_end(layout, found, base).is_none_or(|limit| end > limit) {
            continue;
        }
        if let Some((first, stride, count)) =
            record_vector(memory.slice(base, end - base)?, base, layout.high)
        {
            rows.push((base, first, stride, count));
        }
    }
    for (base, first, stride, count) in rows {
        for i in 0..count {
            bounds.insert(first + stride * i);
            pointers.insert(base + 2 * i);
        }
    }
    // An uncounted index can occupy a prefix of the following table.
    for base in bounds.range(dynamic.clone()).copied().collect::<Vec<_>>() {
        let end = bounds
            .range(base + 1..)
            .next()
            .copied()
            .unwrap_or(dynamic.end)
            .min(dynamic.end);
        if let Some((first, stride, count)) =
            record_prefix(memory.slice(base, end - base)?, base, dynamic.start)
            && count >= 3
        {
            for i in 0..count {
                bounds.insert(first + i * stride);
                pointers.insert(base + 2 * i);
            }
        }
    }
    // A form index points to consecutive variable-capacity input records.
    let mut forms = BTreeSet::new();
    for base in bounds.range(dynamic.clone()).copied().collect::<Vec<_>>() {
        let count = u32::from(memory.word(base)?);
        if count < 2 || base + 2 + count * 2 > dynamic.end {
            continue;
        }
        let mut next = base;
        let mut entries = Vec::new();
        for i in (1..=count).rev() {
            let slot = base + 2 * i;
            let row = u32::from(memory.word(slot)?);
            if row < dynamic.start
                || row + 12 > next
                || !found.strings.contains(&memory.word(row)?)
                || !form_record(memory.slice(row, next - row)?)
            {
                break;
            }
            entries.push((slot, row));
            next = row;
        }
        if entries.len() == count as usize {
            for (slot, row) in entries {
                bounds.insert(row);
                pointers.insert(slot);
                forms.insert(row);
            }
        }
    }
    // Parallel records can point to consecutive, independently counted lists.
    for base in bounds.range(dynamic.clone()).copied().collect::<Vec<_>>() {
        let Some(&end) = bounds.range(base + 1..).next() else {
            continue;
        };
        if end > dynamic.end || end - base < 6 {
            continue;
        }
        let data = memory.slice(base, end - base)?;
        if 2 + 2 * usize::from(number(data)) != data.len() {
            continue;
        }
        let mut records: Vec<_> = words_in(&data[2..]).map(u32::from).collect();
        records.push(base);
        if records[0] < dynamic.start || records.windows(2).any(|p| p[0] >= p[1]) {
            continue;
        }
        let width = records.windows(2).map(|p| p[1] - p[0]).min().unwrap();
        for offset in (0..width - 1).step_by(2) {
            let mut lists = Vec::new();
            let mut next = None;
            let mut valid = true;
            for &record in &records[..records.len() - 1] {
                let slot = record + offset;
                let list = u32::from(memory.word(slot)?);
                if list == 0 {
                    continue;
                }
                if list < layout.high || next.is_some_and(|n| n != list) {
                    valid = false;
                    break;
                }
                let Ok(count) = memory.word(list) else {
                    valid = false;
                    break;
                };
                let limit = list + 2 + u32::from(count) * 2;
                if count == 0
                    || pure_end(layout, found, list).is_none_or(|end| end < limit)
                    || !words_in(memory.slice(list + 2, limit - list - 2)?)
                        .all(|n| found.strings.contains(&n))
                {
                    valid = false;
                    break;
                }
                lists.push((slot, list));
                next = Some(limit);
            }
            if valid && lists.len() > 1 {
                for (slot, list) in lists {
                    bounds.insert(list);
                    pointers.insert(slot);
                    text_tables.insert(list);
                }
            }
        }
    }
    if layout.version == 6 {
        super::v6::vectors(story, found.code[0].start(), &mut bounds, &mut pointers);
    }
    // Vocabulary records pair a dictionary key with its case-preserving counted spelling.
    for row in bounds.range(dynamic.clone()).copied().collect::<Vec<_>>() {
        if row + 4 > dynamic.end || bounds.range(row + 1..row + 4).next().is_some() {
            continue;
        }
        let key = u32::from(memory.word(row)?);
        let Ok(index) = dictionary.binary_search_by_key(&key, |w| w.address) else {
            continue;
        };
        let spelling = u32::from(memory.word(row + 2)?);
        if in_data(&spelling)
            && let Ok(len) = memory.byte(spelling)
            && len != 0
            && let Ok(text) = memory.slice(spelling + 1, u32::from(len))
            && text.eq_ignore_ascii_case(dictionary[index].text.as_bytes())
        {
            bounds.insert(spelling);
            let end = spelling + 1 + u32::from(len);
            if in_data(&end) {
                bounds.insert(end);
            }
            pointers.insert(row + 2);
        }
    }
    // Shared table bases identify inline pointer vectors by property number.
    // Other instances can name tables that have no direct references.
    let vectors = objects.iter().flat_map(|o| &o.properties).filter(|p| {
        p.data.len() > 2
            && p.data.len().is_multiple_of(2)
            && (uses.dynamic_address || uses.indexed.contains(&u16::from(p.id)))
            && words_in(&p.data).all(|n| in_data(&u32::from(n)))
    });
    let ids: BTreeSet<_> = vectors
        .clone()
        .filter(|p| words_in(&p.data).any(|n| bounds.contains(&u32::from(n))))
        .map(|p| p.id)
        .collect();
    for p in vectors.filter(|p| ids.contains(&p.id)) {
        pointers.insert(p.address);
        bounds.extend(words_in(&p.data).map(u32::from));
    }
    let rulebooks = if found.inform.is_some() {
        super::inform::rulebook_tables(story, found, &dynamic, &mut bounds, &mut pointers)
    } else {
        BTreeSet::new()
    };
    let mut shuffled = BTreeSet::new();
    for &base in bounds.range(dynamic.clone()) {
        let end = bounds
            .range(base + 1..)
            .next()
            .copied()
            .unwrap_or(dynamic.end)
            .min(dynamic.end);
        let bytes = memory.slice(base, end - base)?;
        if rotating_text(bytes, found) {
            shuffled.extend(words_in(&bytes[4..]));
        }
    }
    Ok(Tables {
        forms,
        shuffled,
        rulebooks,
        bounds,
        pointers,
        text_tables,
        byte_vectors,
    })
}

// Infer byte-valued fields across parallel records. A packed address must
// resolve in every non-null row, even when some byte values also name strings.
fn scalar_fields(
    story: &Story,
    found: &super::Symbols<'_>,
    objects: &[Object],
) -> Result<BTreeSet<u32>, Error> {
    let mut groups = BTreeMap::<u8, BTreeSet<u32>>::new();
    for p in objects.iter().flat_map(|o| &o.properties) {
        if p.data.len() > 2 && found.pointers.contains(&p.address) {
            groups
                .entry(p.id)
                .or_default()
                .extend(words_in(&p.data).map(u32::from));
        }
    }
    let mut fields = BTreeSet::new();
    let layout = story.layout();
    for rows in groups.values().filter(|rows| rows.len() > 1) {
        let width = rows
            .iter()
            .map(|&at| {
                let stop = pure_end(layout, found, at).unwrap_or(layout.static_base);
                found
                    .tables
                    .range(at + 1..)
                    .next()
                    .map_or(stop, |&n| n.min(stop))
                    - at
            })
            .min()
            .unwrap();
        for i in 0..width / 2 {
            let mut numeric = false;
            for &at in rows {
                let n = story.memory().word(at + 2 * i)?;
                if n > u16::from(u8::MAX) {
                    numeric = false;
                    break;
                }
                numeric |= n != 0 && symbol(story, found, n).is_none();
            }
            if numeric {
                fields.extend(rows.iter().map(|&at| at + 2 * i));
            }
        }
    }
    Ok(fields)
}

fn object_ref(objects: &[Object], n: u16, player: Option<u16>) -> Option<String> {
    objects
        .get(usize::from(n.checked_sub(1)?))
        .map(|o| object_name(o, player))
}

// Counted shuffle tables hold a cursor followed by pointers to records.
// Require every column to resolve as routines with an unambiguous witness.
fn callback_records(
    data: &[u8],
    bounds: &BTreeSet<u32>,
    mut cell: impl FnMut(u32, usize) -> Option<bool>,
) -> Option<Vec<u32>> {
    let mut items = words_in(data);
    let count = usize::from(items.next()?);
    if count < 3 || data.len() != 2 * (count + 1) || usize::from(items.next()?) >= count - 1 {
        return None;
    }
    let rows: Vec<_> = items.map(u32::from).collect();
    let width = rows[1].checked_sub(rows[0])?;
    if width == 0 || !width.is_multiple_of(2) {
        return None;
    }
    let mut addresses = bounds.range(rows[0]..).copied();
    if !rows
        .iter()
        .enumerate()
        .all(|(i, &row)| row == rows[0] + i as u32 * width && addresses.next() == Some(row))
        || addresses.next() != Some(rows.last()? + width)
    {
        return None;
    }
    for i in 0..width as usize / 2 {
        let mut unique = false;
        for &row in &rows {
            unique |= cell(row, i)?;
        }
        if !unique {
            return None;
        }
    }
    Some(rows)
}

fn globals(
    evidence: &mut super::evidence::Evidence,
    out: &mut String,
    story: &Story,
    found: &super::Symbols<'_>,
    objects: &[Object],
    used: u32,
    map: &mut super::ir::DataMap,
) -> Result<(), Error> {
    let bounds = &found.tables;
    let dictionary: BTreeMap<_, _> = story
        .dictionary()?
        .into_iter()
        .map(|w| (w.address, w.text))
        .collect();
    let layout = story.layout();
    let memory = story.memory();
    let values = memory.slice(layout.globals, used * 2)?;
    // PRINTT consumes literal ZSCII bytes, even when pairs resemble packed addresses.
    let printed: BTreeSet<_> = found
        .code
        .iter()
        .flat_map(|r| &r.code)
        .filter(|line| line.insn.op == Op::PrintTable)
        .filter_map(|line| line.insn.operands().first()?.constant().map(u32::from))
        .collect();
    let numeric: BTreeSet<_> = found
        .code
        .iter()
        .flat_map(|r| &r.code)
        .filter_map(|l| match (l.insn.op, l.insn.operands()) {
            (
                Op::PrintNum
                | Op::GetParent
                | Op::GetChild
                | Op::GetSibling
                | Op::RemoveObj
                | Op::PrintObj
                | Op::TestAttr
                | Op::SetAttr
                | Op::ClearAttr
                | Op::GetProp
                | Op::GetPropAddr
                | Op::PutProp
                | Op::GetNextProp
                | Op::Jl
                | Op::Jg
                | Op::Div
                | Op::Mod
                | Op::Mul,
                [Operand::Variable(v), ..],
            ) => Some(*v),
            _ => None,
        })
        .collect();
    let mut fields = scalar_fields(story, found, objects)?;
    let mut callbacks = BTreeSet::new();
    for &base in bounds.range(..layout.static_base) {
        let end = bounds
            .range(base + 1..layout.static_base)
            .next()
            .copied()
            .unwrap_or(layout.static_base);
        let data = memory.slice(base, end - base)?;
        if let Some((width, count)) = labels(data, |n| dictionary.contains_key(&u32::from(n))) {
            for offset in (0..width * count).step_by(width) {
                let at = base + offset as u32;
                fields.extend((at + 2..at + width as u32).step_by(2));
            }
        }
        // A callback paired with a positive period is scheduled in ticks.
        if data.len() >= 8
            && data.len().is_multiple_of(4)
            && data.as_chunks::<4>().0.iter().all(|pair| {
                super::routine_symbol(story, found, number(pair)).is_some()
                    && (1..=i16::MAX as u16).contains(&number(&pair[2..]))
            })
            && data
                .as_chunks::<4>()
                .0
                .iter()
                .any(|pair| number(&pair[2..]) <= 255)
        {
            fields.extend((base + 2..end).step_by(4));
        }
        // Each row in a packed numeric matrix has its own length prefix.
        if data.len() >= 6 && data.len() == 2 + 2 * usize::from(number(data)) {
            let rows: Vec<_> = words_in(&data[2..]).map(u32::from).collect();
            let first = rows[0];
            if first < base && bounds.contains(&first) {
                let width = 2 + 2 * u32::from(memory.word(first)?);
                if (base - first).is_multiple_of(width)
                    && (base - first) / width == rows.len() as u32
                    && rows.iter().enumerate().all(|(idx, &r)| {
                        r == first + idx as u32 * width
                            && memory.word(r).ok() == memory.word(first).ok()
                    })
                {
                    for j in (2..width).step_by(2) {
                        if rows.iter().any(|&r| {
                            memory.word(r + j).is_ok_and(|n| {
                                n != 0
                                    && !dictionary.contains_key(&u32::from(n))
                                    && symbol(story, found, n).is_none()
                                    && !found.pointers.contains(&(r + j))
                            })
                        }) {
                            fields.extend(rows.iter().map(|&r| r + j));
                        }
                    }
                }
            }
        }
        if let Some(rows) = callback_records(data, bounds, |row, index| {
            let at = row + 2 * index as u32;
            let n = memory.word(at).ok()?;
            if found.pointers.contains(&at)
                || !matches!(found.types.field(row, index), Kind::Unknown | Kind::Routine)
                || super::routine_symbol(story, found, n).is_none()
            {
                return None;
            }
            Some(!dictionary.contains_key(&u32::from(n)))
        }) {
            callbacks.extend(rows);
        }
    }
    let mut object_tables = BTreeSet::new();
    for (i, n) in words_in(values).enumerate() {
        if found.types.object_tables.contains(&((i + 16) as u8)) {
            object_tables.insert(u32::from(n));
        }
        let value = if found.types.globals[i + 16] == Kind::Object
            && let Some(name) = object_ref(objects, n, found.actions.player)
        {
            name
        } else if let Some(name) = found
            .inform
            .as_ref()
            .and_then(|p| p.names.get(&u32::from(n)))
        {
            name.clone()
        } else if numeric.contains(&((i + 16) as u8))
            && !found.types.fixed_scans.contains(&((i + 16) as u8))
        {
            n.to_string()
        } else if bounds.contains(&u32::from(n))
            || found
                .parser
                .as_ref()
                .is_some_and(|p| p.actions.contains(&u32::from(n)))
        {
            format!("T{n:X}")
        } else {
            symbol(story, found, n).unwrap_or_else(|| n.to_string())
        };
        let value = evidence.word(story, found, layout.globals + 2 * i as u32, value);
        let start = out.len();
        writeln!(out, "<GLOBAL {} {value}>", found.global((i + 16) as u8)).unwrap();
        map.global(i as u8, start..out.len() - 1);
    }
    for &from in bounds {
        let pure = from >= layout.high;
        let stop = if pure {
            pure_end(layout, found, from).unwrap()
        } else {
            layout.static_base
        };
        let end = bounds
            .range(from + 1..)
            .next()
            .map_or(stop, |&n| n.min(stop));
        let bytes = memory.slice(from, end - from)?;
        let rotating_text = !pure && rotating_text(bytes, found);
        // A command record holds a callback, flag, optional help text and counted keyword.
        let command = bytes.len() > 7
            && number(&bytes[2..]) <= 1
            && (number(&bytes[4..]) == 0 || found.strings.contains(&number(&bytes[4..])))
            && usize::from(bytes[6]) + 7 == bytes.len()
            && padded_name(&bytes[6..])
            && super::routine_symbol(story, found, number(bytes)).is_some();
        let routine_vector = found.rulebooks.contains(&from) || callbacks.contains(&from);
        let object_vector = object_tables.contains(&from)
            && words_in(bytes).all(|n| usize::from(n) <= objects.len());
        write!(out, "<CONSTANT T{from:X} ").unwrap();
        if !pure && bytes.len() == 3 && found.pointers.contains(&(from + 1)) {
            write!(out, "<TABLE <BYTE {}> T{:X}", bytes[0], number(&bytes[1..])).unwrap();
        } else if !pure
            && bytes[0] != 0
            && bytes.len() == usize::from(bytes[0]) * 2 + 1
            && bytes[1..].iter().all(|&n| n == 0)
        {
            write!(out, "<ITABLE BYTE {}", bytes[0]).unwrap();
        } else if printed.contains(&from)
            || bytes.len() == 1
            || (!routine_vector
                && ((bytes[0] as usize + 1 == bytes.len() && bytes[1..].is_ascii())
                    || (found.byte_vectors.contains(&from)
                        && !found.text_tables.contains(&from)
                        && found.pointers.range(from..end).next().is_none())))
        {
            if !printed.contains(&from)
                && bytes.len() > 1
                && let Some(body) = evidence.byte_table(story, found, from, bytes)
            {
                out.push_str(if pure { "<TABLE (PURE)" } else { "<TABLE" });
                out.push_str(&body);
            } else {
                out.push_str(if pure {
                    "<TABLE (PURE BYTE)"
                } else {
                    "<TABLE (BYTE)"
                });
                for n in bytes {
                    write!(out, " {n}").unwrap();
                }
            }
        } else {
            out.push_str(if pure { "<TABLE (PURE)" } else { "<TABLE" });
            for (i, n) in words_in(bytes).enumerate() {
                let field = found.types.field(from, i);
                let item = if command && i == 0 {
                    super::routine_symbol(story, found, n).unwrap()
                } else if (found.forms.contains(&from) || command) && i >= 3 {
                    n.to_string()
                } else if routine_vector {
                    if found.pointers.contains(&(from + 2 * i as u32)) {
                        format!("T{n:X}")
                    } else {
                        super::routine_symbol(story, found, n).unwrap_or_else(|| n.to_string())
                    }
                } else if (field == Kind::Object || object_vector && field == Kind::Unknown)
                    && let Some(name) = object_ref(objects, n, found.actions.player)
                {
                    name
                } else if object_vector
                    || fields.contains(&(from + 2 * i as u32))
                    || (layout.version == 6 && i == 0 && 2 + 2 * usize::from(n) == bytes.len())
                {
                    n.to_string()
                } else if i == 0
                    && found.byte_vectors.contains(&u32::from(n))
                    && found.pointers.contains(&from)
                {
                    format!("T{n:X}")
                } else if (found.text_tables.contains(&from) || (rotating_text && i >= 2))
                    && found.strings.contains(&n)
                    && let Ok((text, _)) = story.text(layout.string(n))
                {
                    quote(&text)
                } else if let Some(name) = found
                    .inform
                    .as_ref()
                    .and_then(|p| p.names.get(&u32::from(n)))
                {
                    name.clone()
                } else if let Some(word) = dictionary.get(&u32::from(n)) {
                    format!("<VOC {}>", quote(&word.to_ascii_uppercase()))
                } else if found.pointers.contains(&(from + 2 * i as u32))
                    && (found.rulebooks.is_empty() || bounds.contains(&u32::from(n)))
                {
                    format!("T{n:X}")
                } else {
                    symbol(story, found, n).unwrap_or_else(|| n.to_string())
                };
                let item = evidence.word(story, found, from + 2 * i as u32, item);
                write!(out, " {item}").unwrap();
            }
            if let [last] = bytes.as_chunks::<2>().1 {
                write!(out, " <BYTE {last}>").unwrap();
            }
        }
        out.push_str(">>\n");
    }
    Ok(())
}

// A V3 direction slot can also store an ordinary word on a non-room object.
fn numeric_exit(story: &Story, p: &crate::Property) -> bool {
    let layout = story.layout();
    layout.version == 3 && p.data.len() == 2 && layout.string(number(&p.data)) < layout.high
}

/// In a pseudo-object list each word is paired with its handler. A
/// property whose handlers are all dictionary addresses is ambiguous.
fn pseudo_objects(
    objects: &[Object],
    dictionary: &BTreeMap<u16, String>,
    routine: impl Fn(u16) -> bool,
) -> BTreeSet<u8> {
    let mut supported = BTreeSet::new();
    let mut mixed = BTreeSet::new();
    for p in objects
        .iter()
        .flat_map(|o| &o.properties)
        .filter(|p| p.data.len() > 2)
    {
        let (pairs, rest) = p.data.as_chunks::<4>();
        if !rest.is_empty() {
            mixed.insert(p.id);
        }
        for pair in pairs {
            let handler = number(&pair[2..]);
            if !dictionary.contains_key(&number(pair)) || !routine(handler) {
                mixed.insert(p.id);
                break;
            }
            if !dictionary.contains_key(&handler) {
                supported.insert(p.id);
            }
        }
    }
    supported.retain(|id| !mixed.contains(id));
    supported
}

/// A compact direction table uses byte destinations, word callbacks and
/// padded messages. Validate the layout across all directions before using it.
fn compact_exits(
    story: &Story,
    found: &super::Symbols<'_>,
    objects: &[Object],
    directions: &[bool],
) -> Option<BTreeMap<u32, String>> {
    if story.layout().version < 4 {
        return None;
    }
    let mut exits = BTreeMap::new();
    let (mut room, mut callback) = (false, false);
    for p in objects
        .iter()
        .flat_map(|o| &o.properties)
        .filter(|p| directions[usize::from(p.id)])
    {
        let valid = |id: u8| id > 0 && usize::from(id) <= objects.len();
        let value = match p.data.as_slice() {
            [id] if valid(*id) => {
                room = true;
                format!("TO {id}")
            }
            [_, _] if !found.pointers.contains(&p.address) => {
                callback = true;
                format!(
                    "PER {}",
                    super::routine_symbol(story, found, number(&p.data))?
                )
            }
            [id, hi, lo] if valid(*id) => {
                let door = object_ref(
                    objects,
                    u16::from_be_bytes([*hi, *lo]),
                    found.actions.player,
                )?;
                format!("TO {id} IF {door} IS OPEN")
            }
            [_, _, 0, 0] => {
                let at = story.layout().string(number(&p.data));
                if at < story.layout().high {
                    return None;
                }
                quote(&story.text(at).ok()?.0)
            }
            _ => return None,
        };
        exits.insert(p.address, value);
    }
    (room && callback).then_some(exits)
}

/// The five standard DIRECTIONS records (ZILF Reference Guide, ROOM).
fn exit(
    story: &Story,
    found: &super::Symbols<'_>,
    objects: &[Object],
    data: &[u8],
    required: &mut u32,
) -> Option<String> {
    let object = |id: u16| {
        objects
            .get(usize::from(id.checked_sub(1)?))
            .map(|o| object_name(o, found.actions.player))
    };
    let string = |n| {
        story
            .text(story.layout().string(n))
            .ok()
            .map(|(s, _)| quote(&s))
    };
    let zip = found.found.version == 3;
    let width = if zip { 1 } else { 2 };
    let id = |b: &[u8]| if zip { u16::from(b[0]) } else { number(b) };
    let len = data.len().checked_sub(width)?;
    if len == 1 && (zip || data[2] == 0) {
        return string(number(data));
    }
    if len == 2 && data[2..].iter().all(|&b| b == 0) {
        let routine = super::routine_symbol(story, found, number(data))?;
        return Some(format!("PER {routine}"));
    }
    let mut out = format!("TO {}", object(id(data))?);
    let message = match len {
        0 => return Some(out),
        3 => {
            let n = if zip { data[1] } else { data[4] }.checked_sub(16)?;
            *required = (*required).max(u32::from(n) + 1);
            write!(out, " IF {}", found.global(n + 16)).unwrap();
            number(&data[2..])
        }
        4 if !zip || data[4] == 0 => {
            write!(out, " IF {} IS OPEN", object(id(&data[width..]))?).unwrap();
            number(&data[2 * width..])
        }
        _ => return None,
    };
    if message != 0 {
        write!(out, " ELSE {}", string(message)?).unwrap();
    }
    Some(out)
}

// Inform property 3 points to a mutable list of (id, byte count, words).
fn individual(story: &Story, found: &super::Symbols<'_>, address: u16) -> Option<String> {
    let mem = story.memory().until(story.layout().globals);
    let mut at = u32::from(address);
    let mut table = format!("<CONSTANT IF-PROPS-{address} <TABLE");
    loop {
        let id = mem.word(at).ok()?;
        if id == 0 {
            return (at > u32::from(address)).then(|| table + " 0>>\n");
        }
        let len = mem.byte(at + 2).ok()?;
        if id & 0x7fff < 64 || len == 0 || len % 2 != 0 {
            return None;
        }
        write!(table, " {id} <BYTE {len}>").unwrap();
        at += 3;
        for n in words_in(mem.slice(at, u32::from(len)).ok()?) {
            let value = found
                .inform
                .as_ref()
                .and_then(|parser| parser.property_word(story, found, id & 0x7fff, n))
                .or_else(|| symbol(story, found, n))
                .unwrap_or_else(|| n.to_string());
            write!(table, " {value}").unwrap();
        }
        at += u32::from(len);
    }
}

pub(super) fn emit(
    evidence: &mut super::evidence::Evidence,
    story: &Story,
    found: &super::Symbols<'_>,
    words: &[Word],
    limit: Option<u32>,
    map: &mut super::ir::DataMap,
) -> Result<String, Error> {
    let objects = story.objects()?;
    let dictionary: BTreeMap<_, _> = words
        .iter()
        .filter_map(|w| Some((u16::try_from(w.address).ok()?, w.text.to_ascii_uppercase())))
        .collect();
    let mut out = String::new();

    let (flags, properties) = if story.layout().version == 3 {
        (32, 31)
    } else {
        (48, 63)
    };
    let mut names: Vec<_> = (0..=properties).map(|i| format!("PROP{i}")).collect();
    if let Some(id) = found.actions.property {
        names[usize::from(id)] = "ACTION".into();
    }
    if let Some(parser) = &found.inform {
        out.push_str(&parser.source);
    } else if let Some(parser) = &found.parser {
        out.push_str(&parser.source);
    } else {
        if story.layout().version == 3 && words.iter().any(|w| w.data == [128, 0, 0]) {
            out.push_str("<SETG NEW-VOC? T>\n");
        }
        vocabulary(
            &mut out,
            words,
            &mut names,
            &found.actions.prepositions,
            &found.actions.separate_verbs,
        );
    }
    let mut individual_tables = BTreeSet::new();
    if story.layout().version >= 5 && super::inform::recognizes(story) {
        let start = story
            .object_table(&objects)?
            .properties
            .iter()
            .map(|&(_, end)| end)
            .max()
            .unwrap_or_default();
        for p in objects
            .iter()
            .flat_map(|o| &o.properties)
            .filter(|p| p.id == 3 && p.data.len() == 2)
        {
            let address = number(&p.data);
            if u32::from(address) >= start
                && !individual_tables.contains(&address)
                && let Some(table) = individual(story, found, address)
            {
                individual_tables.insert(address);
                out.push_str(&table);
            }
        }
    }
    out.push_str("<ORDER-OBJECTS? DEFINED>\n<ORDER-TREE? REVERSE-DEFINED>\n<ORDER-FLAGS? LAST");
    for id in (1..flags).rev() {
        let start = out.len() + 1;
        write!(out, " FLAG{id}").unwrap();
        map.flag(id, start..out.len());
    }
    out.push_str(">\n");
    if !objects.iter().any(|o| o.attributes.contains(&0)) {
        let start = out.len();
        out.push_str("<CONSTANT FLAG0 0>\n");
        map.flag(0, start..out.len() - 1);
    }
    let mut required = 0;
    let mut bytes = vec![false; properties + 1];
    let mut directions: Vec<_> = names
        .iter()
        .enumerate()
        .map(|(i, name)| {
            (found.actions.property != Some(i as u16) && name != &format!("PROP{i}"))
                || found
                    .parser
                    .as_ref()
                    .is_some_and(|p| p.directions.contains(&(i as u8)))
        })
        .collect();
    let pseudo = pseudo_objects(&objects, &dictionary, |n| {
        found
            .code
            .binary_search_by_key(&story.layout().routine(n), crate::Routine::start)
            .is_ok()
    });
    let compact = compact_exits(story, found, &objects, &directions);
    let compact_layout = compact.is_some();
    let mut exits = compact.unwrap_or_default();
    let mut mixed = BTreeSet::new();
    let mut indirect = BTreeSet::new();
    for prop in objects.iter().flat_map(|o| &o.properties) {
        let id = usize::from(prop.id);
        if compact_layout && directions[id] {
            continue;
        }
        if found.actions.directions.contains(&prop.id)
            && prop.data.len() == 2
            && found.pointers.contains(&prop.address)
        {
            directions[id] = false;
            indirect.insert(id);
        } else if directions[id] && numeric_exit(story, prop) {
            mixed.insert(id);
            exits.insert(prop.address, number(&prop.data).to_string());
        } else if directions[id] {
            if let Some(value) = exit(story, found, &objects, &prop.data, &mut required) {
                exits.insert(prop.address, value);
            } else {
                directions[id] = false;
            }
        }
        bytes[id] |= prop.data.len() % 2 != 0;
    }
    let object_vectors: BTreeSet<_> = (1..=properties)
        .filter(|&id| {
            let byte = bytes[id];
            (story.layout().version == 3 || !byte)
                && names[id] == format!("PROP{id}")
                && !directions[id]
                && (found.types.vectors.get(&(id as u16, byte)) == Some(&Kind::Object)
                    || found.types.properties.get(&(id as u16)) == Some(&Kind::Object))
                && objects
                    .iter()
                    .flat_map(|o| &o.properties)
                    .filter(|p| usize::from(p.id) == id)
                    .all(|p| {
                        let valid = |n: u16| (1..=objects.len()).contains(&usize::from(n));
                        !found.pointers.contains(&p.address)
                            && if byte {
                                p.data.iter().all(|&n| valid(u16::from(n)))
                            } else {
                                words_in(&p.data).all(valid)
                            }
                    })
        })
        .collect();
    if soft_globals(found, limit, required) {
        out.push_str("<FUNNY-GLOBALS?>\n");
    }
    globals(
        evidence,
        &mut out,
        story,
        found,
        &objects,
        used(found, limit, required),
        map,
    )?;
    for id in (1..=properties).rev() {
        let start = out.len();
        let n = story
            .memory()
            .word(story.layout().objects + 2 * (id as u32 - 1))?;
        let default = if found.types.properties.get(&(id as u16)) == Some(&Kind::Number) {
            n.to_string()
        } else {
            symbol(story, found, n).unwrap_or_else(|| n.to_string())
        };
        if found.actions.property != Some(id as u16) && names[id] != format!("PROP{id}") {
            if indirect.contains(&id) && !bytes[id] {
                writeln!(out, "<PUTPROP {} PROPSPEC>", names[id]).unwrap();
            } else {
                bytes[id] = true;
            }
            writeln!(out, "<CONSTANT P?PROP{id} {id}>").unwrap();
            if directions[id] && n == 0 && compact_layout {
                let name = &names[id];
                writeln!(
                    out,
                    r#"<PROPDEF {name} 0
 ({name} TO R:FIX = <BYTE .R>)
 ({name} PER F:FCN = <WORD .F>)
 ({name} TO R:FIX IF D:OBJECT IS OPEN = <BYTE .R> <OBJECT .D>)
 ({name} S:STRING = <STRING .S> <WORD 0>)>"#
                )
                .unwrap();
            } else if directions[id] && n == 0 && mixed.contains(&id) {
                let name = &names[id];
                writeln!(
                    out,
                    r#"<PROPDEF {name} 0
 ({name} N:FIX = <WORD .N>)
 ({name} TO R:OBJECT = <OBJECT .R>)
 ({name} S:STRING = <STRING .S>)
 ({name} PER F:FCN = <WORD .F> <BYTE 0>)
 ({name} TO R:OBJECT IF G:GLOBAL "OPT" ELSE S:STRING =
   <OBJECT .R> <GLOBAL .G> <STRING .S>)
 ({name} TO R:OBJECT IF D:OBJECT IS OPEN "OPT" ELSE S:STRING =
   <OBJECT .R> <OBJECT .D> <STRING .S> <BYTE 0>)>"#
                )
                .unwrap();
            }
            if directions[id] && n == 0 {
                map.default_word(id as u8, start..out.len() - 1);
                continue;
            }
            directions[id] = false;
        }
        let name = &names[id];
        write!(out, "<PROPDEF {name} {default}").unwrap();
        if directions[id] {
            write!(
                out,
                r#"
 ({name} TO R:OBJECT = <OBJECT .R>)
 ({name} S:STRING = <STRING .S> <BYTE 0>)
 ({name} PER F:FCN = <WORD .F> <WORD 0>)
 ({name} TO R:OBJECT IF G:GLOBAL "OPT" ELSE S:STRING =
   <OBJECT .R> <STRING .S> <GLOBAL .G>)
 ({name} TO R:OBJECT IF D:OBJECT IS OPEN "OPT" ELSE S:STRING =
   <OBJECT .R> <OBJECT .D> <STRING .S>)"#
            )
            .unwrap();
        } else if bytes[id] && object_vectors.contains(&id) {
            write!(out, " ({name} \"MANY\" B:OBJECT = \"MANY\" <OBJECT .B>)").unwrap();
        } else if bytes[id] {
            write!(out, " ({name} \"MANY\" B:FIX = \"MANY\" <BYTE .B>)").unwrap();
        }
        out.push_str(">\n");
        map.default_word(id as u8, start..out.len() - 1);
    }
    for o in &objects {
        let start = out.len();
        let room = o.parent != 0
            && o.properties
                .iter()
                .any(|p| directions[usize::from(p.id)] && !numeric_exit(story, p));
        let kind = if room { "ROOM" } else { "OBJECT" };
        write!(out, "<{kind} {}", object_name(o, found.actions.player)).unwrap();
        if let Some(p) = o
            .parent
            .checked_sub(1)
            .and_then(|i| objects.get(usize::from(i)))
        {
            write!(out, " (IN {})", object_name(p, found.actions.player)).unwrap();
        }
        if !o.name.is_empty() {
            write!(out, " (DESC {})", quote(&o.name)).unwrap();
        }
        if !o.attributes.is_empty() {
            out.push_str(" (FLAGS");
            for id in &o.attributes {
                write!(out, " FLAG{id}").unwrap();
            }
            out.push(')');
        }
        for p in &o.properties {
            let property = out.len() + 3;
            write!(out, "\n  ({}", names[usize::from(p.id)]).unwrap();
            if p.id == 3 && p.data.len() == 2 && individual_tables.contains(&number(&p.data)) {
                write!(out, " IF-PROPS-{}", number(&p.data)).unwrap();
            } else if directions[usize::from(p.id)] {
                write!(out, " {}", exits[&p.address]).unwrap();
            } else if object_vectors.contains(&usize::from(p.id)) {
                let item = |n| {
                    write!(
                        out,
                        " {}",
                        object_ref(&objects, n, found.actions.player).unwrap()
                    )
                    .unwrap()
                };
                if bytes[usize::from(p.id)] {
                    p.data.iter().map(|&n| u16::from(n)).for_each(item);
                } else {
                    words_in(&p.data).for_each(item);
                }
            } else if !bytes[usize::from(p.id)] && found.pointers.contains(&p.address) {
                for n in words_in(&p.data) {
                    let prefix = if names[usize::from(p.id)] == "IN" {
                        ","
                    } else {
                        ""
                    };
                    write!(out, " {prefix}T{n:X}").unwrap();
                }
            } else if found.parser.is_some()
                && p.data.len() > 2
                && !bytes[usize::from(p.id)]
                && found.types.indexed.contains(&u16::from(p.id))
                && words_in(&p.data).all(|n| (1..=objects.len()).contains(&usize::from(n)))
            {
                for n in words_in(&p.data) {
                    write!(out, " {n}").unwrap();
                }
            } else if bytes[usize::from(p.id)] {
                for n in &p.data {
                    write!(out, " {n}").unwrap();
                }
            } else {
                for (i, n) in words_in(&p.data).enumerate() {
                    let kind = found.types.properties.get(&u16::from(p.id));
                    let item =
                        if kind == Some(&Kind::Number) && p.data.len() == 2 {
                            n.to_string()
                        } else if kind == Some(&Kind::Text)
                            && n != 0
                            && found.strings.contains(&n)
                            && let Ok((text, _)) = story.text(story.layout().string(n))
                        {
                            quote(&text)
                        } else if (kind == Some(&Kind::Routine)
                            || (i % 2 == 1 && pseudo.contains(&p.id))
                            || (found.experimental_inform
                                && found.inform.is_some()
                                && found.types.methods.contains(&u16::from(p.id))))
                            && let Some(name) = super::routine_symbol(story, found, n)
                        {
                            name
                        } else if let Some(name) = found.inform.as_ref().and_then(|parser| {
                            parser.property_word(story, found, u16::from(p.id), n)
                        }) {
                            name
                        } else if let Some(word) = dictionary.get(&n) {
                            format!("<VOC {}>", quote(word))
                        } else {
                            symbol(story, found, n).unwrap_or_else(|| n.to_string())
                        };
                    let item = evidence.word(story, found, p.address + 2 * i as u32, item);
                    write!(out, " {item}").unwrap();
                }
            }
            out.push(')');
            map.property(o.id, p.address, property..out.len());
        }
        out.push_str(">\n");
        map.object(o.id, start..out.len() - 1);
    }
    if map.enabled() {
        map.names = names;
    }
    Ok(out)
}

/// MOVE prepends a child. Keep the longest suffix already in reverse definition order.
pub(super) fn reorder(objects: &[Object], player: Option<u16>) -> String {
    let mut out = String::new();
    let mut children = Vec::new();
    for parent in objects {
        children.clear();
        let mut next = parent.child;
        let mut prefix = 0;
        while let Some(child) = next
            .checked_sub(1)
            .and_then(|i| objects.get(usize::from(i)))
        {
            if child.parent != parent.id || children.len() >= objects.len() {
                break;
            }
            children.push(child);
            if child.sibling >= child.id {
                prefix = children.len();
            }
            next = child.sibling;
        }
        if next == 0 {
            for child in children[..prefix].iter().rev() {
                writeln!(
                    out,
                    "  <MOVE ,{} ,{}>",
                    object_name(child, player),
                    object_name(parent, player)
                )
                .unwrap();
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn name_padding_must_fill_the_gap_before_the_descriptor() {
        assert!(padded_name(b"\x03abc    "));
        assert!(padded_name(b"\x00    "));
        assert!(!padded_name(b"\x03ab"));
        assert!(!padded_name(b"\x03abcX"));
        assert!(!padded_name(b"\x03a\x00c"));
    }

    #[test]
    fn form_buffers_include_capacity_and_current_length() {
        let mut record = [0; 16];
        record[9] = 4;
        record[11] = 2;
        record[12..14].copy_from_slice(b"ok");
        assert!(form_record(&record));
        assert!(!form_record(&record[..15]));
        record[11] = 5;
        assert!(!form_record(&record));
    }

    #[test]
    fn phrase_lists_validate_counted_words_across_rows() {
        let mut bytes = vec![0; 256];
        bytes[0] = 5;
        bytes[7] = 64;
        bytes[64] = 0xba;
        bytes[96..103].copy_from_slice(b"\x02ab\x03cde");
        bytes[128..136].copy_from_slice(&[0, 1, 0, 96, 0, 1, 0, 99]);
        let story = Story::new(bytes).unwrap();
        let check = |end, rows: [u32; 2]| phrase_pool(story.memory(), &(96..end), rows.into_iter());
        assert_eq!(check(103, [128, 132]), Some(vec![(130, 96), (134, 99)]));
        assert_eq!(check(102, [128, 132]), None);
        assert_eq!(check(103, [132, 128]), None);
    }

    #[test]
    fn dictionary_labels_require_consistent_keys_lengths_and_padding() {
        let bytes = [
            0, 90, 0, 2, b'a', b'1', 0, 0, 0, 91, 0, 3, b'a', b'1', b'0', 0,
        ];
        let key = |n| matches!(n, 90 | 91);
        assert_eq!(labels(&bytes, key), Some((8, 2)));
        for i in [3, 7, 9, 11, 15] {
            let mut bad = bytes;
            bad[i] = 255;
            assert_eq!(labels(&bad, key), None);
        }
    }

    #[test]
    fn record_index_can_share_a_boundary_with_trailing_data() {
        let data = [0, 60, 0, 64, 0, 68, 1, 42];
        assert_eq!(record_prefix(&data, 72, 60), Some((60, 4, 3)));
        assert_eq!(record_prefix(&data, 73, 60), None);
        assert_eq!(record_prefix(&data, 76, 60), None);
        assert_eq!(record_prefix(&data[..5], 72, 60), None);
        assert_eq!(record_prefix(&[0, 60, 0, 60], 72, 60), None);
    }

    #[test]
    fn aliases_allow_missing_adjectives_and_reject_nonwords() {
        let mut bytes = vec![0; 256];
        bytes[0] = 5;
        bytes[7] = 64;
        bytes[64] = 0xba;
        for (i, n) in [1u16, 32, 2, 33, 34, 1, 35, 8, 96, 100, 0, 0, 106, 0, 1, 2]
            .into_iter()
            .enumerate()
        {
            bytes[96 + 2 * i..98 + 2 * i].copy_from_slice(&n.to_be_bytes());
        }
        let story = Story::new(bytes).unwrap();
        let check =
            |end, max| alias_lists(story.memory(), 96, 112, end, |n| (32..=max).contains(&n));
        assert_eq!(
            check(128, 35),
            Some(vec![(112, 96), (114, 100), (120, 106)])
        );
        assert!(check(128, 34).is_none());
        assert!(check(125, 35).is_none());
    }

    #[test]
    fn topic_lists_require_contiguous_subtables() {
        let mut bytes = vec![0; 256];
        bytes[0] = 5;
        bytes[7] = 64;
        bytes[64] = 0xba;
        // Two counted children, two titled topics, state pointers, topic index.
        for (i, n) in [
            1u16, 88, 2, 89, 90, 2, 91, 96, 2, 92, 100, 80, 81, 2, 106, 112,
        ]
        .into_iter()
        .enumerate()
        {
            bytes[96 + 2 * i..98 + 2 * i].copy_from_slice(&n.to_be_bytes());
        }
        let story = Story::new(bytes.clone()).unwrap();
        assert_eq!(
            nested_lists(story.memory(), 122, 96),
            Some(vec![(124, 106), (110, 96), (126, 112), (116, 100)])
        );
        bytes[117] = 102;
        assert!(nested_lists(Story::new(bytes).unwrap().memory(), 122, 96).is_none());
    }

    #[test]
    fn callback_vectors_require_complete_columns() {
        let data = [0, 3, 0, 1, 0, 20, 0, 24];
        let bounds = [20, 24, 28].into();
        assert_eq!(
            callback_records(&data, &bounds, |row, i| Some(i == 0 || row == 24)),
            Some(vec![20, 24])
        );
        assert!(callback_records(&data, &bounds, |_, i| Some(i == 0)).is_none());
        assert!(
            callback_records(&data, &bounds, |row, i| (row == 20 || i == 0)
                .then_some(true))
            .is_none()
        );
        assert!(callback_records(&data, &[20, 24, 30].into(), |_, _| Some(true)).is_none());
    }

    #[test]
    fn exit_records() {
        let objects = [Object {
            id: 1,
            name: "vault".into(),
            parent: 0,
            sibling: 0,
            child: 0,
            attributes: vec![],
            properties: vec![],
        }];
        for (version, scale) in [(3, 2), (4, 4), (5, 4), (8, 8)] {
            let mut bytes = vec![0; 256];
            bytes[0] = version;
            bytes[7] = 64;
            bytes[64] = 0xba;
            bytes[97] = 0xb0;
            bytes[128..130].copy_from_slice(&[0x98, 0xe8]);
            let story = Story::new(bytes).unwrap();
            let found = crate::disassemble(&story, &[96], false);
            let found = super::super::Symbols::new(&story, &found).unwrap();
            let mut required = 0;
            let mut form = |v3: &[u8], later: &[u8]| {
                exit(
                    &story,
                    &found,
                    &objects,
                    if version == 3 { v3 } else { later },
                    &mut required,
                )
            };
            let (text, f) = (128 / scale, 96 / scale);
            assert_eq!(form(&[1], &[0, 1]).as_deref(), Some("TO O1-VAULT"));
            assert_eq!(form(&[0, text], &[0, text, 0]).as_deref(), Some("\"abc\""));
            assert_eq!(form(&[0, f, 0], &[0, f, 0, 0]).as_deref(), Some("PER R60"));
            assert_eq!(
                form(&[1, 21, 0, text], &[0, 1, 0, text, 21]).as_deref(),
                Some("TO O1-VAULT IF G5 ELSE \"abc\"")
            );
            assert_eq!(
                form(&[1, 1, 0, 0, 0], &[0, 1, 0, 1, 0, 0]).as_deref(),
                Some("TO O1-VAULT IF O1-VAULT IS OPEN")
            );
            assert_eq!(form(&[0], &[0, 0]), None);
            assert_eq!(required, 6);

            let mut map = objects.clone();
            let fields = [vec![1], vec![0, f], vec![1, 0, 1], vec![0, text, 0, 0]];
            map[0].properties = fields
                .into_iter()
                .enumerate()
                .map(|(i, data)| crate::Property {
                    id: (i + 1) as u8,
                    address: 160 + i as u32 * 4,
                    data,
                })
                .collect();
            let compact = |objects: &[Object]| compact_exits(&story, &found, objects, &[true; 5]);
            if version == 3 {
                assert!(compact(&map).is_none());
                continue;
            }
            let values = compact(&map).unwrap();
            assert_eq!(values[&160], "TO 1");
            assert_eq!(values[&164], "PER R60");
            assert_eq!(values[&168], "TO 1 IF O1-VAULT IS OPEN");
            assert_eq!(values[&172], r#""abc""#);
            map[0].properties[1].data = vec![0, 1];
            assert!(compact(&map).is_none());
        }
    }

    #[test]
    fn paired_handlers_need_an_unambiguous_routine_and_consistent_records() {
        let dictionary = [(1, "NAME".into()), (2, "OTHER".into())].into();
        let handlers = |data: Vec<u8>| {
            let object = Object {
                id: 1,
                name: "hall".into(),
                parent: 0,
                sibling: 0,
                child: 0,
                attributes: vec![],
                properties: vec![crate::Property {
                    id: 7,
                    address: 100,
                    data,
                }],
            };
            pseudo_objects(&[object], &dictionary, |n| n == 2 || n == 3)
        };
        assert_eq!(handlers(vec![0, 1, 0, 2, 0, 2, 0, 3]), [7].into());
        assert!(handlers(vec![0, 1, 0, 2]).is_empty());
        assert!(handlers(vec![0, 1, 0, 3, 0, 1, 0, 1]).is_empty());
        assert!(handlers(vec![0, 1, 0, 3, 0, 2]).is_empty());
    }

    #[test]
    fn reserved_direction_slots_keep_their_property_names() {
        let words = [Word {
            address: 1,
            text: "out".into(),
            data: vec![19, 30, 0],
        }];
        let mut names = vec![String::new(); 32];
        names[31] = "ACTION".into();
        let mut out = String::new();
        vocabulary(
            &mut out,
            &words,
            &mut names,
            &BTreeMap::new(),
            &BTreeSet::new(),
        );
        assert!(out.contains("<DIRECTIONS ACTION OUT>"));
        assert!(out.contains("<PUTPROP ACTION PROPSPEC>"));
    }

    #[test]
    fn terminated_records_must_tile_the_preceding_table() {
        let vector = [0, 80, 0, 86, 0, 92, 0, 0];
        assert_eq!(record_vector(&vector, 98, 70), Some((80, 6, 3)));
        assert_eq!(record_vector(&vector, 99, 70), None);
        assert_eq!(record_vector(&vector, 98, 81), None);
        assert_eq!(record_vector(&vector[..6], 98, 70), None);
        assert_eq!(record_vector(&[0, 80, 0, 86, 0, 91, 0, 0], 98, 70), None);
    }

    #[test]
    fn reserve_adjective_numbers_before_the_synonym_group() {
        let words = [("bright", 255), ("shiny", 253), ("glossy", 253)].map(|(text, id)| Word {
            address: u32::from(text.as_bytes()[0]),
            text: text.into(),
            data: vec![34, id, 0],
        });
        let mut out = String::new();
        vocabulary(
            &mut out,
            &words,
            &mut [],
            &BTreeMap::new(),
            &BTreeSet::new(),
        );
        assert!(
            out.contains("<VOC \"SHINY\" ADJ>\n<VOC \"GLOSSY\" ADJ>\n<ADJ-SYNONYM GLOSSY SHINY>")
        );
    }

    #[test]
    fn direction_synonyms_can_be_adjectives_too() {
        let word = |address, text: &str, data: [u8; 3]| Word {
            address,
            text: text.into(),
            data: data.to_vec(),
        };
        let words = [
            word(10, "n", [50, 255, 31]),
            word(17, "north", [50, 255, 31]),
            word(18, "red", [34, 253, 0]),
            word(24, "grab", [65, 246, 0]),
            word(31, "take", [65, 246, 0]),
            word(38, "go", [65, 247, 0]),
            word(45, "coin", [128, 1, 0]),
            word(52, "inside", [24, 249, 30]),
        ];
        let mut names = vec![String::new(); 32];
        let mut out = String::new();
        vocabulary(
            &mut out,
            &words,
            &mut names,
            &BTreeMap::new(),
            &BTreeSet::new(),
        );
        assert_eq!(&names[30..], ["INSIDE", "NORTH"]);
        assert!(out.contains("<DIRECTIONS NORTH INSIDE>"));
        assert!(out.contains("<DIR-SYNONYM NORTH N>"));
        assert!(out.contains("<ADJ-SYNONYM NORTH N>"));
        assert!(out.contains("<VOC \"N\" ADJ>\n<VOC \"RED\" ADJ>"));
        assert!(out.contains("<VERB-SYNONYM GRAB TAKE>"));
        assert!(out.contains("<VOC \"COIN\" NOUN>"));
    }

    #[test]
    fn parser_table_selects_the_preposition_head() {
        let words = ["by", "using", "with"].map(|text| Word {
            address: u32::from(text.as_bytes()[0]),
            text: text.into(),
            data: vec![8, 255, 0],
        });
        let mut out = String::new();
        vocabulary(
            &mut out,
            &words,
            &mut [],
            &[(255, words[2].address)].into(),
            &BTreeSet::new(),
        );
        assert_eq!(
            out,
            "<VOC \"WITH\" PREP>\n<PREP-SYNONYM WITH BY>\n<PREP-SYNONYM WITH USING>\n"
        );
    }

    #[test]
    fn moves_only_the_disordered_prefix() {
        let object = |id, parent, sibling, child, name: &str| Object {
            id,
            name: name.into(),
            parent,
            sibling,
            child,
            attributes: vec![],
            properties: vec![],
        };
        let mut objects = [
            object(1, 0, 0, 2, "hall!"),
            object(2, 1, 4, 0, "red key"),
            object(3, 1, 0, 0, "red key"),
            object(4, 1, 3, 0, ""),
        ];
        assert_eq!(reorder(&objects, None), "  <MOVE ,O2-RED-KEY ,O1-HALL>\n");
        objects[2].sibling = 2;
        assert!(reorder(&objects, None).is_empty());
    }
}
