//! Old parser tables shared by Infocom and ZILF.
use super::{data, routine_symbol};
use crate::{Insn, Op, Operand, Story, Word};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write,
};

const SEARCH: [(u8, &str); 8] = [
    (128, "HELD"),
    (64, "CARRIED"),
    (32, "IN-ROOM"),
    (16, "ON-GROUND"),
    (8, "TAKE"),
    (4, "MANY"),
    (2, "HAVE"),
    (1, "BIT0"),
];

pub(super) struct Grammar {
    pub base: Option<u32>,
    addresses: [u32; 4],
    action_offset: u16,
    pub syntax: String,
    dispatch: Vec<u8>,
}

#[derive(Default)]
pub(super) struct Actions {
    global: Option<u8>,
    pub perform: Option<u32>,
    pub directions: BTreeSet<u8>,
    objects: BTreeMap<u16, u8>,
    names: BTreeMap<u16, String>,
    pub player: Option<u16>,
    pub property: Option<u16>,
    pub handlers: BTreeMap<u32, String>,
}

impl Actions {
    pub fn new(story: &Story, actions: u32, labels: BTreeMap<u16, (&str, bool)>) -> Option<Self> {
        let mut names = BTreeMap::new();
        let mut used = BTreeSet::new();
        let mut handlers = BTreeMap::new();
        for (id, (verb, unique)) in labels {
            let name = if unique && used.insert(verb) {
                verb.to_owned()
            } else {
                format!("{verb}-{id}")
            };
            let packed = story.memory().word(actions + 2 * u32::from(id)).ok()?;
            if packed != 0 {
                handlers
                    .entry(story.layout().routine(packed))
                    .and_modify(|v| *v = None)
                    .or_insert(Some(format!("V-{name}")));
            }
            names.insert(id, name);
        }
        let handlers: BTreeMap<_, _> = handlers
            .into_iter()
            .filter_map(|(at, name)| Some((at, name?)))
            .collect();
        Some(Self {
            names,
            handlers,
            ..Self::default()
        })
    }

    pub fn bind(mut self, found: &mut super::Symbols<'_>, table: (bool, u32), syntax: &mut String) {
        let action_global = found
            .types
            .dispatch
            .get(&table)
            .filter(|vars| vars.len() == 1)
            .and_then(|vars| vars.first().copied())
            .filter(|&v| v >= 16);
        if let Some(v) = action_global {
            found.global_names.insert(v, "PRSA");
            if let Some(at) = found.types.dispatcher(table, v)
                && let Some([direct, indirect]) = found.types.parser_objects(at, v)
                && let Ok(i) = found.code.binary_search_by_key(&at, crate::Routine::start)
                && found.code[i].entry != found.found.initial_pc
                && !self.handlers.contains_key(&at)
            {
                self.perform = Some(at);
                self.handlers.insert(at, "PERFORM".into());
                found.global_names.insert(direct, "PRSO");
                found.global_names.insert(indirect, "PRSI");
            }
            if let Some((actor, room, player, property)) = found.types.actor(v)
                && !found.global_names.contains_key(&actor)
                && !found.global_names.contains_key(&room)
            {
                found.global_names.insert(actor, "WINNER");
                found.global_names.insert(room, "HERE");
                self.player = Some(player);
                self.property = Some(property);
                writeln!(syntax, "<CONSTANT P?ACTION {property}>").unwrap();
            }
            for (id, name) in &self.names {
                writeln!(syntax, "<CONSTANT ACT-{name} {id}>").unwrap();
            }
        }
        self.global = action_global;
        found.actions = self;
    }

    pub fn syntax(&mut self, action: u16, count: u8) {
        self.objects
            .entry(action)
            .and_modify(|n| *n = (*n).min(count))
            .or_insert(count);
    }

    /// A parser slot may hold a direction instead of an object. Overlapping
    /// property IDs require a known vocabulary and agreement of all syntaxes.
    pub fn object_slot(
        &self,
        id: u16,
        last_property: u16,
        action: Option<u16>,
        slot: usize,
    ) -> bool {
        id > last_property
            || (!self.directions.is_empty()
                && !self.directions.contains(&(id as u8))
                && action
                    .and_then(|a| self.objects.get(&a))
                    .is_some_and(|&n| slot <= usize::from(n)))
    }

    pub fn action(&self, id: u16) -> Option<&str> {
        self.names.get(&id).map(String::as_str)
    }

    pub fn action_name(&self, operands: &[Operand], i: usize, id: u16) -> Option<&str> {
        let global = Operand::Variable(self.global?);
        // JE compares its first operand with each alternative independently.
        if operands.first() == Some(&global) || (i == 0 && operands.get(1..) == Some(&[global])) {
            self.action(id)
        } else {
            None
        }
    }
}
impl Grammar {
    pub fn translates(&self, ins: Insn) -> bool {
        ins.op == Op::Loadb
            && ins.operands().get(1).and_then(|v| v.constant()) == Some(self.action_offset)
            && ins.store.is_some_and(|v| self.dispatch.contains(&v))
    }
    pub fn action_table(&self, ins: Insn) -> bool {
        !self.dispatch.is_empty()
            && ins.op == Op::Loadw
            && matches!(
                ins.operands().first().and_then(|&op| self.table(op)),
                Some("ACTIONS" | "PREACTIONS")
            )
    }

    pub fn table(&self, op: Operand) -> Option<&'static str> {
        let index = match op {
            Operand::Variable(v) => u32::from(v).checked_sub(self.base? + 16)? as usize,
            Operand::Large(n) if self.base.is_none() => {
                self.addresses.iter().position(|&a| a == u32::from(n))?
            }
            _ => return None,
        };
        ["PREPOSITIONS", "ACTIONS", "PREACTIONS", "VERBS"]
            .get(index)
            .copied()
    }
}

fn compact_lines(mut bytes: &[u8], count: u32) -> Option<Vec<[u8; 8]>> {
    let prep = |n: u8| if n & 63 == 0 { 0 } else { n | 192 };
    let mut lines = Vec::new();
    for _ in 0..count {
        let n = *bytes.first()? >> 6;
        let length = *[2, 4, 7].get(usize::from(n))?;
        let (row, rest) = bytes.split_at_checked(length)?;
        let mut line = [n, prep(row[0]), 0, 0, 0, 0, 0, row[1]];
        if n > 0 {
            line[3] = row[2];
            line[5] = row[3];
        }
        if n == 2 {
            line[2] = prep(row[4]);
            line[4] = row[5];
            line[6] = row[6];
        }
        lines.push(line);
        bytes = rest;
    }
    bytes.is_empty().then_some(lines)
}

fn names(words: &[Word], bit: u8) -> BTreeMap<u8, String> {
    let mut names = BTreeMap::new();
    for w in words {
        if let Some(n) = data::role(w, bit)
            && data::word_name(w).is_some()
        {
            names.entry(n).or_insert_with(|| data::atom(w));
        }
    }
    names
}

pub(super) fn find(
    story: &Story,
    found: &mut super::Symbols<'_>,
    words: &mut [Word],
    facts: &crate::Facts,
) -> Option<Grammar> {
    let short =
        story.layout().version >= 4 && !words.is_empty() && words.iter().all(|w| w.data.len() == 2);
    let stride = if short { 3 } else { 4 };
    let encoded = if story.layout().version == 3 { 4 } else { 6 };
    let layout = story.layout();
    let memory = story.memory();
    let word = |at| memory.word(at).ok().map(u32::from);
    // Infocom packs only used verbs. ZILF reserves all 255 slots.
    let tables = (0..=236)
        .find_map(|base| {
            let g = layout.globals + base * 2;
            let [p, a, b, v] = [word(g)?, word(g + 2)?, word(g + 4)?, word(g + 6)?];
            if p < layout.static_base
                || v < layout.static_base
                || b <= a
                || b - a > 512
                || (b - a) % 2 != 0
            {
                return None;
            }
            let end = p + 2 + stride * word(p)?;
            let compact = v < a && p == b + (b - a) && end == layout.dictionary;
            let full = end == v && a == v + 510;
            // ZAPF can place the vocabulary first and allocate only the used
            // verb slots. Syntax records start after the two action arrays.
            let vocabulary_first = end == v
                && layout.dictionary == layout.static_base
                && words
                    .last()
                    .is_some_and(|w| w.address + (w.data.len() + encoded) as u32 == p)
                && a > v
                && (a - v).is_multiple_of(2)
                && a - v <= 510
                && word(v) == Some(b + (b - a));
            (compact || full || vocabulary_first).then_some((Some(base), a, b, v, p))
        })
        .or_else(|| {
            // Some compilers inline the table addresses instead of reserving globals.
            let v = layout.static_base;
            let indexed: std::collections::BTreeSet<_> = found
                .code
                .iter()
                .filter_map(|r| facts.frames.get(&r.address))
                .flat_map(|frame| frame.load_bases.iter().copied())
                .filter(|&addr| (v..layout.dictionary).contains(&addr))
                .collect();
            if !indexed.contains(&v) {
                return None;
            }
            for &a in indexed.range(v + 1..) {
                for &b in indexed.range(a + 1..=a + 512) {
                    let p = b + (b - a);
                    if (b - a) % 2 == 0
                        && p < layout.dictionary
                        && p + 2 + stride * word(p)? == layout.dictionary
                    {
                        return Some((None, a, b, v, p));
                    }
                }
            }
            None
        })?;
    let (base, actions, before, table, prep) = tables;
    if short {
        for w in words.iter_mut() {
            w.data.push(0);
        }
    }
    let verbs = names(words, 64);
    if verbs.is_empty() {
        return None;
    }
    let mut preps = if short {
        BTreeMap::new()
    } else {
        names(words, 8)
    };
    // A synonym can replace a word's dictionary ID after syntax was compiled.
    for i in 0..word(prep)? {
        let entry = prep + 2 + stride * i;
        let address = word(entry)?;
        let id = if short {
            memory.byte(entry + 2).ok()?
        } else {
            u8::try_from(word(entry + 2)?).ok()?
        };
        if let Ok(index) = words.binary_search_by_key(&address, |w| w.address)
            && data::word_name(&words[index]).is_some()
        {
            if short {
                let data = &mut words[index].data;
                let slot = if data[0] & 3 == 0 { 1 } else { 2 };
                data[slot] = id;
            }
            preps.entry(id).or_insert_with(|| data::atom(&words[index]));
        }
    }
    // A zero search mask is distinct from the compiler's default scope.
    let mut syntax = String::from(
        "<CONSTANT SEARCH-ALL 0>\n<CONSTANT SEARCH-DO-TAKE 8>\n<CONSTANT SEARCH-MUST-HAVE 2>\n<CONSTANT SEARCH-MANY 4>\n<SETG NEW-SFLAGS [HELD 128 CARRIED 64 IN-ROOM 32 ON-GROUND 16 BIT0 1]>\n",
    );
    if short {
        syntax.push_str("<SETG COMPACT-VOCABULARY? T>\n");
    }
    let first = word(table)?;
    let limit = if prep > layout.dictionary {
        layout.high
    } else {
        layout.dictionary
    };
    let lines_end = |next| {
        if next == first || next == actions || word(next)? == 0 {
            Some(if first < actions { actions } else { limit })
        } else {
            word(next)
        }
    };
    let end = lines_end(table + 2)?;
    let packed = first < end && end < first + 1 + 8 * u32::from(memory.byte(first).ok()?);
    if packed {
        syntax.push_str("<SETG COMPACT-SYNTAXES? T>\n");
    }
    let mut rows = Vec::new();
    let mut labels = BTreeMap::new();
    let mut old = Vec::new();
    let mut null_action = false;
    // ZILF prepends lines and numbers actions by first appearance.
    // Parsers also compare verb IDs directly against numeric literals.
    for (&number, verb) in verbs.iter().rev() {
        let at = word(table + 2 * (255 - u32::from(number)))?;
        if at < layout.static_base || at >= limit {
            return None;
        }
        let count = u32::from(memory.byte(at).ok()?);
        let lines = if packed {
            let next = table + 2 * (256 - u32::from(number));
            let end = lines_end(next)?;
            compact_lines(memory.slice(at + 1, end.checked_sub(at + 1)?).ok()?, count)?
        } else {
            memory
                .slice(at + 1, count * 8)
                .ok()?
                .as_chunks::<8>()
                .0
                .to_vec()
        };
        // A verb with a single action identifies it independently of its objects.
        let unique = lines.windows(2).all(|pair| pair[0][7] == pair[1][7])
            && verb.bytes().all(|b| b.is_ascii_alphanumeric());
        for line in lines.into_iter().rev() {
            let action = line[7];
            if line[0] > 2 || actions + 2 * u32::from(action) >= before {
                return None;
            }
            let label = labels.entry(u16::from(action)).or_insert_with(|| {
                old.push(action);
                (verb.as_str(), unique)
            });
            if unique && !label.1 {
                *label = (verb.as_str(), true);
            }
            rows.push((verb, line));
        }
    }
    let mut names = Actions::new(story, actions, labels)?;
    names.directions = words.iter().filter_map(|w| data::role(w, 16)).collect();
    for (verb, line) in rows {
        names.syntax(line[7].into(), line[0]);
        write!(syntax, "<SYNTAX {verb}").unwrap();
        for i in 0..usize::from(line[0]) {
            let (prep, flag, mask) = (line[1 + i], line[3 + i], line[5 + i]);
            if prep != 0 {
                write!(syntax, " {}", preps.get(&prep)?).unwrap();
            }
            syntax.push_str(" OBJECT");
            if flag != 0 {
                write!(syntax, " (FIND FLAG{flag})").unwrap();
            }
            if mask != 0 {
                syntax.push_str(" (");
                let options: Vec<_> = SEARCH
                    .iter()
                    .filter_map(|&(bit, name)| (mask & bit != 0).then_some(name))
                    .collect();
                syntax.push_str(&options.join(" "));
                syntax.push(')');
            }
        }
        syntax.push_str(" =");
        let action = line[7];
        let offset = 2 * u32::from(action);
        for start in [actions, before] {
            let n = memory.word(start + offset).ok()?;
            if n == 0 {
                if start == before {
                    syntax.push_str(" <>");
                } else {
                    null_action = true;
                    syntax.push_str(" NULL-ACTION");
                }
                continue;
            }
            let name = routine_symbol(story, found, n)?;
            write!(
                syntax,
                " {}",
                names.handlers.get(&layout.routine(n)).unwrap_or(&name)
            )
            .unwrap();
        }
        // Several actions may share the same implementation.
        writeln!(syntax, " ACT{action}>").unwrap();
    }
    if null_action {
        syntax.push_str("<ROUTINE NULL-ACTION () <RFALSE>>\n");
    }
    let action = base.map_or((false, actions), |n| (true, n + 17));
    let globals = found.types.dispatch.get(&action);
    let mut dispatch = Vec::new();
    if old.iter().enumerate().any(|(i, &n)| i != usize::from(n)) {
        if let Some(globals) = globals {
            dispatch.extend(globals.iter().copied());
        }
        let mut new = vec![0; ((before - actions) / 2) as usize];
        for (i, &n) in old.iter().enumerate() {
            new[usize::from(n)] = i as u8;
        }
        for (name, values) in [("ACTION-TO-ID", old), ("ID-TO-ACTION", new)] {
            write!(syntax, "<CONSTANT {name} <TABLE (PURE BYTE)").unwrap();
            for n in values {
                write!(syntax, " {n}").unwrap();
            }
            syntax.push_str(">>\n");
        }
    }
    names.bind(found, action, &mut syntax);
    Some(Grammar {
        base,
        addresses: [prep, actions, before, table],
        action_offset: if packed { 1 } else { 7 },
        syntax,
        dispatch,
    })
}

#[cfg(test)]
mod tests {
    use super::{Actions, compact_lines};

    #[test]
    fn overlapping_object_numbers_need_unambiguous_syntax() {
        let mut actions = Actions::default();
        actions.syntax(6, 2);
        assert!(actions.object_slot(32, 31, None, 1));
        assert!(!actions.object_slot(15, 31, Some(6), 1));
        actions.directions.insert(27);
        assert!(actions.object_slot(15, 31, Some(6), 2));
        assert!(!actions.object_slot(27, 31, Some(6), 1));
        assert!(!actions.object_slot(15, 31, None, 1));
        actions.syntax(6, 1);
        assert!(actions.object_slot(15, 31, Some(6), 1));
        assert!(!actions.object_slot(15, 31, Some(6), 2));
    }

    #[test]
    fn compact_record_boundaries() {
        let bytes = [0, 5, 65, 6, 31, 16, 130, 7, 4, 8, 63, 9, 2];
        assert_eq!(
            compact_lines(&bytes, 3).unwrap(),
            [
                [0, 0, 0, 0, 0, 0, 0, 5],
                [1, 193, 0, 31, 0, 16, 0, 6],
                [2, 194, 255, 4, 9, 8, 2, 7],
            ]
        );
        assert!(compact_lines(&bytes[..12], 3).is_none());
        assert!(compact_lines(&bytes, 2).is_none());
        assert!(compact_lines(&[192, 0], 1).is_none());
    }
}
