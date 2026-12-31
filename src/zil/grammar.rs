//! Old parser tables shared by Infocom and ZILF.
use super::{
    data,
    ir::{Syntax, SyntaxAlternative, SyntaxSlot, SyntaxWord},
    routine_symbol,
};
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
    pub syntax_ir: Syntax,
    dispatch: Vec<u8>,
}

#[derive(Default)]
pub(super) struct Actions {
    global: Option<u8>,
    pub perform: Option<u32>,
    pub directions: BTreeSet<u8>,
    pub prepositions: BTreeMap<u8, u32>,
    pub separate_verbs: BTreeSet<u32>,
    objects: BTreeMap<u16, u8>,
    names: BTreeMap<u16, String>,
    pub player: Option<u16>,
    pub property: Option<u16>,
    pub parser_targets: BTreeSet<u32>,
    pub named_callbacks: usize,
    pub unresolved_callbacks: usize,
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
        let mut winner = None;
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
                winner = Some(actor);
                found.global_names.insert(room, "HERE");
                self.player = Some(player);
                self.property = Some(property);
            }
            if let Some(at) = self.perform
                && let Some(properties) = found.types.action_properties.get(&at)
            {
                self.property = properties.first().copied().filter(|&id| {
                    properties.len() == 1 && self.property.is_none_or(|other| other == id)
                });
            }
            for (id, name) in &self.names {
                writeln!(syntax, "<CONSTANT ACT-{name} {id}>").unwrap();
            }
        }
        let last = if found.found.version == 3 { 31 } else { 63 };
        self.property = self
            .property
            .filter(|&id| (1..=last).contains(&id) && !self.directions.contains(&(id as u8)));
        if let Some(at) = self.perform
            && let Some(actors) = found.types.actor_slots.get(&at)
        {
            winner = actors.first().copied().filter(|&actor| {
                self.property.is_some()
                    && actors.len() == 1
                    && actor >= 16
                    && winner.is_none_or(|other| actor == other)
                    && !found.global_names.contains_key(&actor)
            });
        }
        if let Some(actor) = winner {
            found.global_names.insert(actor, "WINNER");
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

const COMPACT_WIDTHS: [usize; 3] = [2, 4, 7];

fn compact_lines(mut bytes: &[u8], count: u32) -> Option<Vec<[u8; 8]>> {
    let prep = |n: u8| if n & 63 == 0 { 0 } else { n | 192 };
    let mut lines = Vec::new();
    for _ in 0..count {
        let n = *bytes.first()? >> 6;
        let length = *COMPACT_WIDTHS.get(usize::from(n))?;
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

fn names(words: &[Word], bit: u8) -> BTreeMap<u8, (String, Vec<SyntaxWord>)> {
    let mut names = BTreeMap::new();
    for w in words {
        if let Some(n) = data::role(w, bit)
            && data::grammar_word(w)
        {
            names
                .entry(n)
                .or_insert_with(|| (data::atom(w), vec![]))
                .1
                .push(w.into());
        }
    }
    names
}

fn global_tables(story: &Story, stride: u32, vocabulary_end: Option<u32>) -> Option<[u32; 5]> {
    let layout = story.layout();
    let memory = story.memory();
    let word = |at| memory.word(at).ok().map(u32::from);
    // Infocom packs only used verbs. ZILF reserves all 255 slots.
    (0..=236).find_map(|base| {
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
            && vocabulary_end == Some(p)
            && a > v
            && (a - v).is_multiple_of(2)
            && a - v <= 510
            && word(v) == Some(b + (b - a));
        (compact || full || vocabulary_first).then_some([base, a, b, v, p])
    })
}

/// Validate both compact handler arrays against the disassembler's routine headers.
pub(super) fn handler_range(
    story: &Story,
    code: &[crate::Routine],
) -> Option<std::ops::Range<usize>> {
    let layout = story.layout();
    let [_, actions, before, verbs, prep] = global_tables(story, 4, None)?;
    if verbs >= actions || prep != before + (before - actions) {
        return None;
    }
    let mut range = code.len()..0;
    for at in (actions..prep).step_by(2) {
        let packed = story.memory().word(at).ok()?;
        if packed == 0 {
            continue;
        }
        let address = layout.routine(packed);
        let i = code
            .binary_search_by_key(&address, crate::Routine::start)
            .ok()?;
        if code[i].address.is_none() || code[i].code.is_empty() {
            return None;
        }
        range.start = range.start.min(i);
        range.end = range.end.max(i + 1);
    }
    (!range.is_empty()).then_some(range)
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
    let vocabulary_end = words
        .last()
        .map(|w| w.address + (w.data.len() + encoded) as u32);
    let tables = global_tables(story, stride, vocabulary_end)
        .map(|[base, a, b, v, p]| (Some(base), a, b, v, p))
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
    let mut prepositions = BTreeMap::new();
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
            && data::grammar_word(&words[index])
        {
            if short {
                let data = &mut words[index].data;
                let slot = if data[0] & 3 == 0 { 1 } else { 2 };
                data[slot] = id;
            }
            let (name, aliases) = preps
                .entry(id)
                .or_insert_with(|| (data::atom(&words[index]), vec![]));
            if data::role(&words[index], 8) == Some(id)
                && let std::collections::btree_map::Entry::Vacant(entry) = prepositions.entry(id)
            {
                entry.insert(address);
                *name = data::atom(&words[index]);
            }
            if !aliases.iter().any(|word| word.address == address) {
                aliases.push((&words[index]).into());
            }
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
    let action_offset = if packed { 1 } else { 7 };
    let mut syntax_ir = Syntax::new([actions, before], base.map(|n| (n + 17) as u8));
    let mut rows = Vec::new();
    let mut labels = BTreeMap::new();
    let mut old = Vec::new();
    let mut null_action = false;
    // ZILF prepends lines and numbers actions by first appearance.
    // Parsers also compare verb IDs directly against numeric literals.
    for (&number, (verb, aliases)) in verbs.iter().rev() {
        let verb_offset = table + 2 * (255 - u32::from(number));
        let at = word(verb_offset)?;
        if at < layout.static_base || at >= limit {
            return None;
        }
        let count = u32::from(memory.byte(at).ok()?);
        let mut end = at + 1 + count * 8;
        let lines = if packed {
            end = lines_end(verb_offset + 2)?;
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
        for (order, line) in lines.into_iter().enumerate().rev() {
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
            let width = if packed {
                COMPACT_WIDTHS[usize::from(line[0])] as u32
            } else {
                8
            };
            let data = end - width..end;
            end -= width;
            rows.push((verb, aliases, number, verb_offset, order, data, line));
        }
    }
    let mut names = Actions::new(story, actions, labels)?;
    names.prepositions = prepositions;
    names.directions = words.iter().filter_map(|w| data::role(w, 16)).collect();
    let mut new = vec![0; ((before - actions) / 2) as usize];
    for (i, &n) in old.iter().enumerate() {
        new[usize::from(n)] = i as u8;
    }
    // ZILF copies all parts of speech even for VERB-SYNONYM. Distinct
    // numbered adjectives need separate syntax entries to retain their IDs.
    let mut separate = BTreeMap::new();
    if layout.version == 3 {
        let mut heads = BTreeMap::new();
        for word in words.iter().filter(|w| data::grammar_word(w)) {
            if let Some(id) = data::role(word, 64) {
                let adj = data::role(word, 32);
                let head = *heads.entry(id).or_insert(adj);
                if head.is_some() && adj.is_some() && head != adj {
                    names.separate_verbs.insert(word.address);
                    separate
                        .entry(id)
                        .or_insert_with(Vec::new)
                        .push(data::atom(word));
                }
            }
        }
    }
    for (verb, aliases, number, verb_offset, order, data, line) in rows {
        let start = syntax.len();
        let mut slots = Vec::with_capacity(usize::from(line[0]));
        names.syntax(line[7].into(), line[0]);
        write!(syntax, "<SYNTAX {verb}").unwrap();
        for i in 0..usize::from(line[0]) {
            let (prep, flag, mask) = (line[1 + i], line[3 + i], line[5 + i]);
            let words = if prep != 0 {
                let (name, words) = preps.get(&prep)?;
                write!(syntax, " {name}").unwrap();
                words.clone()
            } else {
                vec![]
            };
            syntax.push_str(" OBJECT");
            if flag != 0 {
                write!(syntax, " (FIND FLAG{flag})").unwrap();
            }
            let options: Vec<_> = SEARCH
                .iter()
                .filter_map(|&(bit, name)| (mask & bit != 0).then_some(name))
                .collect();
            if !options.is_empty() {
                syntax.push_str(" (");
                syntax.push_str(&options.join(" "));
                syntax.push(')');
            }
            slots.push(SyntaxSlot {
                preposition: (prep != 0).then_some(u32::from(prep)),
                aliases: words,
                find: (flag != 0).then_some(flag),
                search_mask: mask,
                search_flags: Some(options),
            });
        }
        syntax.push_str(" =");
        let action = u16::from(line[7]);
        let handler = syntax_ir.actions.handler(story, action)?;
        let preaction = syntax_ir.preactions.handler(story, action)?;
        for entry in [handler, preaction] {
            let n = entry.packed;
            if n == 0 {
                if entry.offset == preaction.offset {
                    syntax.push_str(" <>");
                } else {
                    null_action = true;
                    syntax.push_str(" NULL-ACTION");
                }
                continue;
            }
            names.parser_targets.insert(layout.routine(n));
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
        let end = syntax.len() - 1;
        if let Some(others) = separate.get(&number) {
            let tail = syntax[start + "<SYNTAX ".len() + verb.len()..].to_owned();
            for other in others {
                write!(syntax, "<SYNTAX {other}{tail}").unwrap();
            }
        }
        syntax_ir.alternatives.push(SyntaxAlternative {
            verb: u32::from(number),
            verb_offset,
            aliases: aliases.clone(),
            order: order as u32,
            arity: line[0],
            slots,
            action,
            action_offset: data.start + u32::from(action_offset),
            relocated_action: Some(u16::from(new[usize::from(action)])),
            handler,
            preaction,
            data,
            span: start..end,
        });
    }
    if null_action {
        syntax.push_str("<ROUTINE NULL-ACTION () <RFALSE>>\n");
    }
    let action = syntax_ir.actions.key();
    let globals = found.types.dispatch.get(&action);
    let mut dispatch = Vec::new();
    if old.iter().enumerate().any(|(i, &n)| i != usize::from(n)) {
        if let Some(globals) = globals {
            dispatch.extend(globals.iter().copied());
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
        action_offset,
        syntax,
        syntax_ir,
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
    fn compact_syntax_preserves_original_order_aliases_and_dispatch() {
        let mut bytes = vec![0; 0x306];
        bytes[0] = 3;
        for (at, value) in [
            (4, 0x300u16),
            (6, 0x300),
            (8, 0x21a),
            (12, 0x40),
            (14, 0x200),
            (0x40, 0x214),
            (0x42, 0x20c),
            (0x44, 0x210),
            (0x46, 0x200),
            (0x200, 0x202),
            (0x20e, 0x181),
            (0x212, 0x182),
            (0x214, 1),
            (0x216, 0x233),
            (0x218, 193),
        ] {
            bytes[at..at + 2].copy_from_slice(&value.to_be_bytes());
        }
        bytes[0x202..0x20c].copy_from_slice(&[2, 0, 0, 128, 1, 22, 128, 1, 29, 6]);
        bytes[0x300..].copy_from_slice(&[0xba, 0, 0, 0xb0, 0, 0xb1]);
        let story = crate::Story::new(bytes).unwrap();
        let found = crate::disassemble(&story, &[0x302, 0x304], false);
        let facts = crate::mlir::recover(&story, &found).unwrap();
        let mut symbols = crate::zil::Symbols::new(&story, &found).unwrap();
        let word = |address, text: &str, data: [u8; 3]| crate::Word {
            address,
            text: text.into(),
            data: data.into(),
        };
        let mut words = [
            word(0x21e, "link", [65, 255, 0]),
            word(0x225, "plug", [65, 255, 0]),
            word(0x22c, "by", [8, 193, 0]),
            word(0x233, "with", [8, 193, 0]),
        ];
        let grammar = super::find(&story, &mut symbols, &mut words, &facts).unwrap();
        let prefix = "Ω";
        let text = format!("{prefix}{}", grammar.syntax);
        let ir = grammar.syntax_ir.export(prefix.len());
        assert_eq!(ir.actions.key(), (true, 17));
        assert_eq!(ir.preactions.key(), (true, 18));
        let [empty, pair] = ir.alternatives.as_slice() else {
            panic!()
        };
        assert_eq!((empty.action, empty.relocated_action), (0, Some(1)));
        assert_eq!(empty.handler.address, None);
        assert_eq!(empty.data, 0x203..0x205);
        assert_eq!((pair.verb, pair.order, pair.arity), (255, 1, 2));
        assert_eq!((pair.action, pair.relocated_action), (1, Some(0)));
        assert_eq!(pair.data, 0x205..0x20c);
        assert_eq!(pair.aliases[1].text, "plug");
        assert_eq!(pair.slots[0].find, Some(22));
        assert_eq!(pair.slots[1].aliases[0].address, 0x22c);
        assert_eq!(pair.slots[1].aliases[1].address, 0x233);
        assert_eq!(symbols.actions.prepositions[&193], 0x233);
        assert_eq!(pair.slots[1].search_mask, 6);
        assert_eq!(pair.action_offset, 0x206);
        assert_eq!(pair.handler.offset, 0x20e);
        assert_eq!(pair.handler.address, Some(0x302));
        assert_eq!(pair.preaction.address, Some(0x304));
        assert_eq!(
            &text[pair.span.clone()],
            "<SYNTAX LINK OBJECT (FIND FLAG22) (HELD) WITH OBJECT (FIND FLAG29) (MANY HAVE) = V-LINK-1 R304 ACT1>"
        );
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
