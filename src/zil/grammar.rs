//! Old parser tables shared by Infocom and ZILF.
use super::{data, symbol};
use crate::{Insn, Op, Operand, Story, Word};
use std::{collections::BTreeMap, fmt::Write};

const SEARCH: [(u8, &str); 7] = [
    (128, "HELD"),
    (64, "CARRIED"),
    (32, "IN-ROOM"),
    (16, "ON-GROUND"),
    (8, "TAKE"),
    (4, "MANY"),
    (2, "HAVE"),
];

pub(super) struct Grammar {
    pub base: u32,
    pub compact: bool,
    pub syntax: String,
    dispatch: Vec<u8>,
}

impl Grammar {
    pub fn translates(&self, ins: Insn) -> bool {
        ins.op == Op::Loadb
            && ins.operands().get(1).and_then(|v| v.constant()) == Some(7)
            && ins.store.is_some_and(|v| self.dispatch.contains(&v))
    }
    pub fn action_table(&self, ins: Insn) -> bool {
        !self.dispatch.is_empty()
            && ins.op == Op::Loadw
            && matches!(ins.operands().first(),Some(Operand::Variable(v)) if matches!(self.global(*v),Some("ACTIONS"|"PREACTIONS")))
    }

    pub fn global(&self, v: u8) -> Option<&'static str> {
        let index = u32::from(v).checked_sub(self.base + 16)?;
        ["PREPOSITIONS", "ACTIONS", "PREACTIONS", "VERBS"]
            .get(index as usize)
            .copied()
    }
}

fn names(words: &[Word], bit: u8) -> BTreeMap<u8, String> {
    let mut names = BTreeMap::new();
    for w in words {
        if let Some(n) = data::role(w, bit)
            && data::word_name(w).is_some()
        {
            names
                .entry(n)
                .or_insert_with(|| w.text.to_ascii_uppercase().replace('#', "\\#"));
        }
    }
    names
}

pub(super) fn find(story: &Story, found: &super::Symbols<'_>, words: &[Word]) -> Option<Grammar> {
    let verbs = names(words, 64);
    let preps = names(words, 8);
    if verbs.is_empty() {
        return None;
    }
    let layout = story.layout();
    let memory = story.memory();
    let word = |at| memory.word(at).ok().map(u32::from);
    // Infocom packs only used verbs. ZILF reserves all 255 slots.
    let tables = (0..=236).find_map(|base| {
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
        let end = p + 2 + 4 * word(p)?;
        let compact = v < a && p == b + (b - a) && end == layout.dictionary;
        let full = end == v && a == v + 510;
        (compact || full).then_some((base, a, b, v, compact))
    })?;
    let (base, actions, before, table, compact) = tables;
    let mut syntax = String::new();
    let mut seen = BTreeMap::new();
    let mut old = Vec::new();
    // ZILF prepends lines and numbers actions by first appearance.
    let mut order: Vec<_> = verbs.iter().collect();
    if !compact {
        order.reverse();
    }
    for (&number, verb) in order {
        let at = word(table + 2 * (255 - u32::from(number)))?;
        if at < layout.static_base || at >= layout.dictionary {
            return None;
        }
        let count = u32::from(memory.byte(at).ok()?);
        for line in memory.slice(at + 1, count * 8).ok()?.rchunks_exact(8) {
            if line[0] > 2 {
                return None;
            }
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
                if mask != 0 && mask != 240 {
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
            if actions + offset >= before {
                return None;
            }
            for start in [actions, before] {
                let n = memory.word(start + offset).ok()?;
                if n == 0 && start == before {
                    continue;
                }
                let name = symbol(story, found, n)?;
                if !name.starts_with('R') {
                    return None;
                }
                if start == actions {
                    let next = seen.len();
                    let id = *seen.entry(n).or_insert(next);
                    if id == next {
                        old.push(action);
                    }
                    if old[id] != action {
                        return None;
                    }
                }
                write!(syntax, " {name}").unwrap();
            }
            syntax.push_str(">\n");
        }
    }
    let mut dispatch = Vec::new();
    if old.iter().enumerate().any(|(i, &n)| i != usize::from(n)) {
        // The dispatcher saves its action argument in the same global that
        // the parser sets from the last byte of an eight-byte syntax record.
        let action = u8::try_from(base + 17).ok()?;
        for r in found.code {
            for l in &r.code {
                if let (Op::Loadw, [Operand::Variable(v), index]) = (l.insn.op, l.insn.operands())
                    && *v == action
                {
                    for line in &r.code {
                        if let (Op::Store, [dst, value]) = (line.insn.op, line.insn.operands())
                            && value == index
                            && let Some(n) = dst.constant()
                            && (16..=255).contains(&n)
                        {
                            dispatch.push(n as u8);
                        }
                    }
                }
            }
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
    Some(Grammar {
        base,
        syntax,
        compact,
        dispatch,
    })
}
