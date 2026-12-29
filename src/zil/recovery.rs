//! Address-sensitive runtime checks.
use crate::{Op, Operand, Routine, Story};
use std::collections::BTreeSet;

// Inform's region classifier compares the same value with the packed
// string and routine bases using its unsigned comparison routine.
pub(super) fn string_bounds(
    story: &Story,
    code: &[Routine],
    strings: &BTreeSet<u16>,
) -> BTreeSet<u32> {
    let mut sites = BTreeSet::new();
    let layout = story.layout();
    let Some(start) = layout.packed_routine(layout.high) else {
        return sites;
    };
    for r in code {
        for pair in r.code.windows(6) {
            let [text, lt, string, routine, lt2, function] = pair else {
                unreachable!()
            };
            let [_, Operand::Variable(v), Operand::Large(value)] = text.insn.operands() else {
                continue;
            };
            let [_, Operand::Variable(w), Operand::Large(base)] = routine.insn.operands() else {
                continue;
            };
            if text.call.is_some()
                && text.call == routine.call
                && v == w
                && *base == start
                && strings.contains(value)
                && layout.string(*value) >= layout.high
                && [lt, lt2].iter().all(|line| {
                    line.insn.op == Op::Jl
                        && line.insn.operands() == [Operand::Variable(0), Operand::Small(0)]
                })
                && string.insn.op == Op::Ret
                && string.insn.operands()[0].constant() == Some(3)
                && function.insn.op == Op::Ret
                && function.insn.operands()[0].constant() == Some(2)
                && text.insn.store == Some(0)
                && routine.insn.store == Some(0)
            {
                sites.insert(text.insn.pc);
            }
        }
    }
    sites
}
