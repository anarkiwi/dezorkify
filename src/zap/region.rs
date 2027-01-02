//! Where Infocom and ZILF pack the code of a story.
use crate::{Basis, Disassembly, Routine, Story};
use std::ops::Range;

/// The tables of the grammar that four globals one after the other name: the actions, the
/// preactions, the verbs and the prepositions.
fn grammar_tables(story: &Story) -> Option<[u32; 4]> {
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
        let end = p + 2 + 4 * word(p)?;
        let compact = v < a && p == b + (b - a) && end == layout.dictionary;
        let full = end == v && a == v + 510;
        (compact || full).then_some([a, b, v, p])
    })
}

/// The routines that both arrays of handlers name, if each is a routine with a header and code.
fn handler_range(story: &Story, code: &[Routine]) -> Option<Range<usize>> {
    let [actions, before, verbs, prep] = grammar_tables(story)?;
    if verbs >= actions || prep != before + (before - actions) {
        return None;
    }
    let mut range = code.len()..0;
    for at in (actions..prep).step_by(2) {
        let packed = story.memory().word(at).ok()?;
        if packed == 0 {
            continue;
        }
        let address = story.layout().routine(packed);
        let i = code.binary_search_by_key(&address, Routine::start).ok()?;
        if code[i].address.is_none() || code[i].code.is_empty() {
            return None;
        }
        range.start = range.start.min(i);
        range.end = range.end.max(i + 1);
    }
    (!range.is_empty()).then_some(range)
}

/// The routines of the one region of code. The sweep can also decode parts of the string pools on
/// either side as candidate routines.
pub(super) fn packed_code(story: &Story, found: &Disassembly) -> Option<Range<usize>> {
    let all = &found.routines;
    let root = |r: &Routine| r.basis == Basis::Decoded && !r.code.is_empty();
    let mut first = all.iter().position(root)?;
    let mut end = all.iter().rposition(root)? + 1;
    let layout = story.layout();
    if layout.version == 3
        && let Some(handlers) = handler_range(story, all)
    {
        first = first.min(handlers.start);
        end = end.max(handlers.end);
    }
    let limit = |r: &Routine| r.code.last().map_or(r.entry, |l| l.insn.next);
    let adjacent = |i: usize| layout.routines_from(limit(&all[i - 1])).next() == all[i].address;
    // A direct call can bridge padding or dead code between runs of routines.
    let mut pending = vec![(first, end)];
    while let Some((start, stop)) = pending.pop() {
        let (lo, hi) = (first, end);
        for line in all[start..stop].iter().flat_map(|r| &r.code) {
            if let Some(at) = line.insn.routine_address(layout)
                && (at < all[first].start() || at > all[end - 1].start())
                && let Ok(i) = all.binary_search_by_key(&at, Routine::start)
                && !all[i].code.is_empty()
            {
                first = first.min(i);
                end = end.max(i + 1);
            }
        }
        while first > 0 && adjacent(first) {
            first -= 1;
        }
        while end < all.len() && adjacent(end) {
            end += 1;
        }
        if first < lo {
            pending.push((first, lo));
        }
        if end > hi {
            pending.push((hi, end));
        }
    }
    Some(first..end)
}
