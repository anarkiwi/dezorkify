//! LALR parser tables in high static memory.
use super::Symbols;
use crate::{Op, Routine, Story, Word};
use std::{collections::BTreeSet, fmt::Write};

pub(super) fn emit(
    story: &Story,
    found: &Symbols<'_>,
    words: &[Word],
) -> Option<(String, [u32; 2])> {
    let word = |at| story.memory().word(at).ok().map(u32::from);
    let last = words.last()?;
    let base = last.address + 6 + last.data.len() as u32;
    let high = story.layout().high;
    let indexed: BTreeSet<_> = found
        .code
        .iter()
        .flat_map(|r| &r.code)
        .filter(|l| l.insn.op == Op::Loadw)
        .filter_map(|l| l.insn.operands().first()?.constant().map(u32::from))
        .filter(|at| (base..high).contains(at))
        .collect();
    let reductions = *indexed.iter().find(|&&at| word(at) == Some(base))?;
    let stride = word(reductions + 2)?.checked_sub(base)?;
    if !matches!(stride, 10 | 12) || !(reductions - base).is_multiple_of(stride) {
        return None;
    }
    let states = *indexed.iter().find(|&&at| {
        at > reductions
            && word(at).is_some_and(|n| {
                n > 0 && at + 2 + 2 * n <= high && word(at + 2 * n) == Some(at - 4)
            })
    })?;
    let mut out = String::new();
    for record in (base..reductions).step_by(stride as usize) {
        let routine = story.layout().routine(word(record + 2)? as u16);
        found
            .code
            .binary_search_by_key(&routine, Routine::start)
            .ok()?;
        write!(
            out,
            "<CONSTANT T{record:X} <TABLE (PURE) {} {}",
            word(record)?,
            found.routine_name(routine)
        )
        .unwrap();
        for at in (record + 4..record + stride).step_by(2) {
            write!(out, " {}", word(at)?).unwrap();
        }
        out.push_str(">>\n");
    }
    write!(out, "<CONSTANT T{reductions:X} <TABLE (PURE)").unwrap();
    let mut end = reductions;
    while end < states
        && (base..reductions).contains(&word(end)?)
        && (word(end)? - base).is_multiple_of(stride)
    {
        write!(out, " T{:X}", word(end)?).unwrap();
        end += 2;
    }
    out.push_str(">>\n");
    let count = word(states)?;
    let mut labels = BTreeSet::new();
    let mut pointers = BTreeSet::new();
    let mask = match last.data.len() {
        3 => 2,
        4 => 4,
        _ => return None,
    };
    // Each state points to terminal actions and an optional byte-coded goto list.
    for i in 1..=count {
        let state = word(states + 2 * i)?;
        if !(end..states).contains(&state) {
            return None;
        }
        labels.insert(state);
        pointers.insert(state);
        if word(state + 2)? != 0 {
            pointers.insert(state + 2);
        }
        let mut at = word(state)?;
        while at < state && story.memory().slice(at, mask).ok()?.iter().any(|&b| b != 0) {
            if word(at + mask)? > 255 {
                pointers.insert(at + mask);
            }
            at += mask + 2;
        }
    }
    for &ptr in &pointers {
        let target = word(ptr)?;
        if !(end..states).contains(&target) {
            return None;
        }
        labels.insert(target);
    }
    // Shared lists can begin at odd addresses.
    for (&start, &stop) in labels.iter().zip(labels.iter().skip(1).chain([&states])) {
        write!(out, "<CONSTANT T{start:X} <TABLE (PURE)").unwrap();
        let mut at = start;
        while at < stop {
            if pointers.contains(&at) {
                write!(out, " T{:X}", word(at)?).unwrap();
                at += 2;
            } else {
                write!(out, " <BYTE {}>", story.memory().byte(at).ok()?).unwrap();
                at += 1;
            }
        }
        out.push_str(">>\n");
    }
    write!(out, "<CONSTANT T{states:X} <TABLE (PURE) {count}").unwrap();
    for i in 1..=count {
        write!(out, " T{:X}", word(states + 2 * i)?).unwrap();
    }
    out.push_str(">>\n");
    Some((out, [reductions, states]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_reductions_and_byte_aligned_transitions() {
        let mut b = vec![0; 0x500];
        b[0] = 6;
        for (at, n) in [
            (4, 0x400u16),
            (6, 0x100),
            (8, 0x200),
            (14, 0x200),
            (0x20f, 0x104),
            (0x219, 0x104),
            (0x221, 0x20d),
            (0x223, 0x217),
            (0x225, 0x217),
            (0x22a, 1),
            (0x22c, 0x227),
            (0x232, 0x22a),
            (0x234, 0x230),
            (0x236, 1),
            (0x238, 0x232),
        ] {
            b[at..at + 2].copy_from_slice(&n.to_be_bytes());
        }
        b[0x200..0x20a].copy_from_slice(&[0, 9, 0, 1, 0x18, 0xa5, 0x14, 0xa5, 0x94, 0xa5]);
        b[0x227..0x22a].copy_from_slice(&[2, 3, 4]);
        b[0x400..0x40e].copy_from_slice(&[
            1, 0xcf, 0x1f, 2, 0x21, 0, 1, 0xcf, 0x1f, 2, 0x36, 1, 1, 0xba,
        ]);
        b[0x410..0x412].copy_from_slice(&[0, 0xb0]);
        let story = Story::new(b).unwrap();
        let found = crate::disassemble(&story, &[], true);
        let symbols = Symbols::new(&story, &found).unwrap();
        let (out, roots) = emit(&story, &symbols, &story.dictionary().unwrap()).unwrap();
        assert_eq!(roots, [0x221, 0x236]);
        assert!(out.contains("T20D T217 T217"));
        assert!(out.contains("T20D <TABLE (PURE) 0 R410"));
        assert!(out.contains("T22A <TABLE (PURE) <BYTE 0> <BYTE 1> T227"));
        assert!(out.contains("T232 <TABLE (PURE) T22A T230"));
    }
}
