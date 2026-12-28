//! Declarations for the object tree, dictionary and global data.
use super::{Kind, quote, symbol};
use crate::{Error, Object, Op, Operand, Story, Word};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write,
};

pub(super) fn object_name(object: &Object) -> String {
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

pub(super) fn word_name(word: &Word) -> Option<String> {
    let text = &word.text;
    (text.starts_with(|c: char| c.is_ascii_alphabetic() || matches!(c, '$' | '#'))
        && text
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'$' | b'#' | b'\'')))
    .then(|| format!("W?{}", atom(word)))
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

pub(super) fn atom(word: &Word) -> String {
    word.text
        .to_ascii_uppercase()
        .replace('#', "\\#")
        .replace('\'', "\\'")
}

fn vocabulary(out: &mut String, words: &[Word], names: &mut [String]) {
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
                && (bit == 4 || word_name(word).is_some())
            {
                groups.entry(usize::from(id)).or_default().push(word);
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
                for id in first..names.len() {
                    if !groups.contains_key(&id) {
                        writeln!(out, "<PUTPROP PROP{id} PROPSPEC>").unwrap();
                    }
                }
            }
        }
        // A word defined before it becomes a synonym leaves its old number
        // vacant. Reserve those slots so literal IDs still match.
        let mut aliases: Vec<&str> = Vec::new();
        let mut previous = 256;
        let mut synonyms = String::new();
        for (id, group) in groups.into_iter().rev() {
            if matches!(bit, 32 | 8 | 64) {
                for _ in id + 1..previous {
                    let Some(alias) = aliases.pop() else { break };
                    writeln!(out, "<VOC {} {kind}>", quote(&alias.to_ascii_uppercase())).unwrap();
                }
                previous = id;
                aliases.extend(group[1..].iter().map(|w| w.text.as_str()));
            }
            let main = atom(group[0]);
            if bit == 16 {
                if names.get(id) != Some(&main) {
                    continue;
                }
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
            | (Op::ScanTable, 1)
    )
}

#[derive(Default)]
pub(super) struct PropertyUses {
    printed: BTreeSet<u16>,
    indexed: BTreeSet<u16>,
    called: BTreeSet<u16>,
    vectors: BTreeSet<u16>,
    object_tables: BTreeSet<u8>,
    text_tables: BTreeSet<u8>,
    dynamic_address: bool,
}

// Follow GETP and GETPT results along fallthrough edges until a local is
// overwritten or a stack result is consumed.
pub(super) fn property_uses(code: &[crate::Routine]) -> PropertyUses {
    let mut uses = PropertyUses::default();
    let word_readers: BTreeSet<_> = code
        .iter()
        .filter_map(|r| {
            let ins = r.code.first()?.insn;
            (ins.op == Op::Loadw && ins.operands().first() == Some(&Operand::Variable(1)))
                .then_some(r.address?)
        })
        .collect();
    for routine in code {
        let mut properties = [None; 16];

        for line in &routine.code {
            let ins = line.insn;
            uses.dynamic_address |= ins.op == Op::GetPropAddr
                && matches!(ins.operands().get(1), Some(Operand::Variable(_)));
            for (i, &operand) in ins.operands().iter().enumerate() {
                if let Operand::Variable(v @ 0..=15) = operand
                    && let Some((op, id)) = properties[usize::from(v)]
                {
                    if op == Op::Loadw {
                        if ins.op == Op::PrintPaddr {
                            uses.text_tables.insert(id as u8);
                        }
                        if i == 0
                            && matches!(
                                ins.op,
                                Op::TestAttr
                                    | Op::SetAttr
                                    | Op::ClearAttr
                                    | Op::GetProp
                                    | Op::GetPropAddr
                                    | Op::PutProp
                                    | Op::PrintObj
                            )
                        {
                            uses.object_tables.insert(id as u8);
                        }
                    } else if op == Op::GetPropAddr {
                        if i == 0 && matches!(ins.op, Op::Loadw | Op::CopyTable) {
                            uses.vectors.insert(id);
                        }
                    } else if ins.op == Op::PrintPaddr {
                        uses.printed.insert(id);
                    } else if address_operand(ins.op, i) {
                        uses.indexed.insert(id);
                    } else if i == 0 && ins.routine().is_some() {
                        uses.called.insert(id);
                    }
                    if v == 0 {
                        properties[0] = None;
                    }
                }
            }
            if matches!(
                ins.op,
                Op::Store | Op::Inc | Op::Dec | Op::IncChk | Op::DecChk | Op::Pull
            ) && let Some(v @ 0..=15) = ins.operands().first().and_then(|op| op.constant())
            {
                properties[usize::from(v)] = None;
            }
            properties[0] = None;
            if let Some(v @ 0..=15) = ins.store {
                let vector = if ins.op == Op::Loadw {
                    ins.operands().first()
                } else if line.call.is_some_and(|at| word_readers.contains(&at)) {
                    ins.operands().get(1)
                } else {
                    None
                };
                properties[usize::from(v)] = if let Some(Operand::Variable(base @ 16..)) = vector {
                    Some((Op::Loadw, u16::from(*base)))
                } else if matches!(ins.op, Op::GetProp | Op::GetPropAddr) {
                    ins.operands()
                        .get(1)
                        .and_then(|op| op.constant())
                        .map(|id| (ins.op, id))
                } else {
                    None
                };
            }
            if !line.successors.contains(&ins.next) {
                properties.fill(None);
            }
        }
    }
    uses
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

// A counted vector follows its length-prefixed rows in declaration order.
fn counted_rows(memory: crate::layout::Memory<'_>, at: u32, start: u32) -> Option<Vec<u32>> {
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
    (next == at).then_some(rows)
}

pub(super) struct Tables {
    pub bounds: BTreeSet<u32>,
    pub pointers: BTreeSet<u32>,
    pub text_tables: BTreeSet<u32>,
    pub rulebooks: BTreeSet<u32>,
}

pub(super) fn tables(
    story: &Story,
    found: &super::Symbols<'_>,
    objects: &[Object],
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
    let dynamic = start..layout.static_base;
    let in_data = |at: &u32| {
        dynamic.contains(at) || (*at >= layout.high && pure_end(layout, found, *at).is_some())
    };
    let mut bounds: BTreeSet<_> = words_in(values).map(u32::from).filter(in_data).collect();
    let checked = found.inform.as_ref().map(|parser| &parser.checked);
    if layout.version == 6 || checked.is_some() {
        bounds.extend(
            super::v6::computed_bases(found.code, checked.unwrap_or(&BTreeMap::new()))
                .into_iter()
                .filter(in_data),
        );
    }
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
    // A table used at routine entry also types the corresponding call argument.
    let mut parameters = BTreeMap::new();
    if let Some(loads) = checked {
        parameters.extend(loads.iter().map(|(&at, &op)| ((at, 1), op)));
    }
    for routine in found.code {
        let (Some(at), Some(first)) = (routine.address, routine.code.first()) else {
            continue;
        };
        for (i, arg) in first.insn.operands().iter().enumerate() {
            if let Operand::Variable(v @ 1..=15) = arg
                && address_operand(first.insn.op, i)
            {
                parameters.insert((at, usize::from(*v)), first.insn.op);
            }
        }
    }
    for line in found.code.iter().flat_map(|r| &r.code) {
        let ins = line.insn;
        for (i, &op) in ins.operands().iter().enumerate() {
            let access = line.call.and_then(|at| parameters.get(&(at, i)));
            if !address_operand(ins.op, i) && access.is_none() {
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
                if access == Some(&Op::Loadb) {
                    byte_indexed.insert(at);
                }
                if ins.op == Op::Loadw || access == Some(&Op::Loadw) {
                    words.insert(at);
                }
            }
        }
    }
    let uses = &found.properties;
    let mut pointers = BTreeSet::new();
    for p in objects.iter().flat_map(|object| &object.properties) {
        if p.data.len() == 2 && uses.indexed.contains(&u16::from(p.id)) {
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
    let mut text_tables = BTreeSet::new();
    for &v in &uses.text_tables {
        if u32::from(v) - 16 < used {
            let base = memory.word(layout.globals + 2 * (u32::from(v) - 16))?;
            text_tables.insert(u32::from(base));
        }
    }
    // A vector of counted tables follows the last of its children.
    let mut roots = BTreeSet::new();
    for root in bounds.range(layout.high..).copied().collect::<Vec<_>>() {
        let limit = pure_end(layout, found, root).unwrap();
        let mut group = Vec::new();
        let mut end = None;
        let mut cursor = root;
        while cursor + 2 <= limit {
            let target = u32::from(memory.word(cursor)?);
            if target >= root {
                break;
            }
            let Some(rows) = counted_rows(memory, target, layout.high) else {
                break;
            };
            if end.is_some_and(|prev| prev != rows[0])
                || pure_end(layout, found, rows[0]) != Some(limit)
            {
                break;
            }
            end = Some(target + 2 + 2 * rows.len() as u32);
            group.push((cursor, target, rows));
            if end == Some(root) {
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
    // Word tables can hold byte addresses of buffers or other tables.
    // Tables are emitted before the vectors naming them. A vector
    // establishes boundaries for earlier, otherwise anonymous, data.
    for at in words.into_iter().rev() {
        let end = if dynamic.contains(&at) {
            dynamic.end
        } else {
            pure_end(layout, found, at).unwrap()
        };
        let end = bounds.range(at + 1..).next().map_or(end, |&n| n.min(end));
        let data = memory.slice(at, end - at)?;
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
    if layout.version == 6 {
        super::v6::vectors(story, found.code[0].start(), &mut bounds, &mut pointers);
    }
    // Shared table bases identify inline pointer vectors by property number.
    // Other instances can name tables that have no direct references.
    let vectors = objects.iter().flat_map(|o| &o.properties).filter(|p| {
        p.data.len() > 2
            && p.data.len().is_multiple_of(2)
            && (uses.dynamic_address || uses.vectors.contains(&u16::from(p.id)))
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
    let rulebooks = if found.experimental_inform && found.inform.is_some() {
        super::inform::rulebook_tables(story, found, &dynamic, &mut bounds, &mut pointers)
    } else {
        BTreeSet::new()
    };
    Ok(Tables {
        rulebooks,
        bounds,
        pointers,
        text_tables,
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

fn object_ref(objects: &[Object], n: u16) -> Option<String> {
    objects.get(usize::from(n.checked_sub(1)?)).map(object_name)
}

fn globals(
    evidence: &mut super::evidence::Evidence,
    out: &mut String,
    story: &Story,
    found: &super::Symbols<'_>,
    objects: &[Object],
    limit: Option<u32>,
    required: u32,
) -> Result<(), Error> {
    let used = used(found, limit, required);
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
    let fields = scalar_fields(story, found, objects)?;
    let mut object_tables = BTreeSet::new();
    for (i, n) in words_in(values).enumerate() {
        if found.properties.object_tables.contains(&((i + 16) as u8)) {
            object_tables.insert(u32::from(n));
        }
        let value = if found.types.globals[i + 16] == Kind::Object
            && let Some(name) = object_ref(objects, n)
        {
            name
        } else if let Some(name) = found
            .inform
            .as_ref()
            .and_then(|p| p.names.get(&u32::from(n)))
        {
            name.clone()
        } else if numeric.contains(&((i + 16) as u8)) {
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
        writeln!(out, "<GLOBAL G{i} {value}>").unwrap();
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
            || (!found.rulebooks.contains(&from)
                && bytes[0] as usize + 1 == bytes.len()
                && bytes[1..].is_ascii())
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
                let item = if found.rulebooks.contains(&from) {
                    if found.pointers.contains(&(from + 2 * i as u32)) {
                        format!("T{n:X}")
                    } else {
                        symbol(story, found, n)
                            .filter(|name| name.starts_with('R'))
                            .unwrap_or_else(|| n.to_string())
                    }
                } else if (field == Kind::Object || object_vector && field == Kind::Unknown)
                    && let Some(name) = object_ref(objects, n)
                {
                    name
                } else if object_vector
                    || fields.contains(&(from + 2 * i as u32))
                    || (layout.version == 6 && i == 0 && 2 + 2 * usize::from(n) == bytes.len())
                {
                    n.to_string()
                } else if found.text_tables.contains(&from)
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
            .map(object_name)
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
        let routine = symbol(story, found, number(data))?;
        return routine.starts_with('R').then(|| format!("PER {routine}"));
    }
    let mut out = format!("TO {}", object(id(data))?);
    let message = match len {
        0 => return Some(out),
        3 => {
            let n = if zip { data[1] } else { data[4] }.checked_sub(16)?;
            *required = (*required).max(u32::from(n) + 1);
            write!(out, " IF G{n}").unwrap();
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
                .and_then(|parser| parser.names.get(&u32::from(n)))
                .cloned()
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
) -> Result<String, Error> {
    let objects = story.objects()?;
    let mut called = found.properties.called.clone();
    if found.experimental_inform && found.inform.is_some() {
        called.extend(super::inform::called_properties(found.code));
    }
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
    if let Some(parser) = &found.inform {
        out.push_str(&parser.source);
    } else if let Some(parser) = &found.parser {
        out.push_str(&parser.source);
    } else {
        vocabulary(&mut out, words, &mut names);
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
        write!(out, " FLAG{id}").unwrap();
    }
    out.push_str(">\n");
    if !objects.iter().any(|o| o.attributes.contains(&0)) {
        out.push_str("<CONSTANT FLAG0 0>\n");
    }
    let mut exits = BTreeMap::new();
    let mut required = 0;
    let mut bytes = vec![false; properties + 1];
    let mut directions: Vec<_> = names
        .iter()
        .enumerate()
        .map(|(i, name)| {
            name != &format!("PROP{i}")
                || found
                    .parser
                    .as_ref()
                    .is_some_and(|p| p.directions.contains(&(i as u8)))
        })
        .collect();
    for prop in objects.iter().flat_map(|o| &o.properties) {
        let id = usize::from(prop.id);
        if directions[id] {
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
    globals(evidence, &mut out, story, found, &objects, limit, required)?;
    for id in (1..=properties).rev() {
        let n = story
            .memory()
            .word(story.layout().objects + 2 * (id as u32 - 1))?;
        let default = symbol(story, found, n).unwrap_or_else(|| n.to_string());
        let name = &names[id];
        if name != &format!("PROP{id}") {
            bytes[id] = true;
            writeln!(out, "<CONSTANT P?PROP{id} {id}>").unwrap();
            if directions[id] && n == 0 {
                continue;
            }
            directions[id] = false;
        }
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
    }
    for o in &objects {
        let room = o.parent != 0 && o.properties.iter().any(|p| directions[usize::from(p.id)]);
        let kind = if room { "ROOM" } else { "OBJECT" };
        write!(out, "<{kind} {}", object_name(o)).unwrap();
        if let Some(p) = o
            .parent
            .checked_sub(1)
            .and_then(|i| objects.get(usize::from(i)))
        {
            write!(out, " (IN {})", object_name(p)).unwrap();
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
            write!(out, "\n  ({}", names[usize::from(p.id)]).unwrap();
            if p.id == 3 && p.data.len() == 2 && individual_tables.contains(&number(&p.data)) {
                write!(out, " IF-PROPS-{}", number(&p.data)).unwrap();
            } else if directions[usize::from(p.id)] {
                write!(out, " {}", exits[&p.address]).unwrap();
            } else if object_vectors.contains(&usize::from(p.id)) {
                let item = |n| write!(out, " {}", object_ref(&objects, n).unwrap()).unwrap();
                if bytes[usize::from(p.id)] {
                    p.data.iter().map(|&n| u16::from(n)).for_each(item);
                } else {
                    words_in(&p.data).for_each(item);
                }
            } else if !bytes[usize::from(p.id)] && found.pointers.contains(&p.address) {
                for n in words_in(&p.data) {
                    write!(out, " T{n:X}").unwrap();
                }
            } else if found.parser.is_some()
                && p.data.len() > 2
                && !bytes[usize::from(p.id)]
                && found.properties.vectors.contains(&u16::from(p.id))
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
                    let item = if found.properties.printed.contains(&u16::from(p.id))
                        && n != 0
                        && found.strings.contains(&n)
                        && let Ok((text, _)) = story.text(story.layout().string(n))
                    {
                        quote(&text)
                    } else if called.contains(&u16::from(p.id))
                        && let Some(name) = symbol(story, found, n)
                        && name.starts_with('R')
                    {
                        name
                    } else if let Some(name) = found
                        .inform
                        .as_ref()
                        .and_then(|p| p.names.get(&u32::from(n)))
                    {
                        name.clone()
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
        }
        out.push_str(">\n");
    }
    Ok(out)
}

/// MOVE prepends a child. Keep the longest suffix already in reverse definition order.
pub(super) fn reorder(objects: &[Object]) -> String {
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
                    object_name(child),
                    object_name(parent)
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
        }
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
        vocabulary(&mut out, &words, &mut names);
        assert_eq!(&names[30..], ["INSIDE", "NORTH"]);
        assert!(out.contains("<DIRECTIONS NORTH INSIDE>"));
        assert!(out.contains("<DIR-SYNONYM NORTH N>"));
        assert!(out.contains("<ADJ-SYNONYM NORTH N>"));
        assert!(out.contains("<VOC \"N\" ADJ>\n<VOC \"RED\" ADJ>"));
        assert!(out.contains("<VERB-SYNONYM GRAB TAKE>"));
        assert!(out.contains("<VOC \"COIN\" NOUN>"));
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
        assert_eq!(reorder(&objects), "  <MOVE ,O2-RED-KEY ,O1-HALL>\n");
        objects[2].sibling = 2;
        assert!(reorder(&objects).is_empty());
    }
}
