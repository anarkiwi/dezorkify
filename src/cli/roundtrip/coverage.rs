//! Archive paths and prompt-level object snapshots.
use crate::{Disassembly, Machine, Observer, Pcs};
use serde_json::{Value, json};

#[derive(Default)]
pub(in crate::cli) struct Paths {
    pub(in crate::cli) executed: Pcs,
    outcomes: [Pcs; 2],
}

impl Observer for Paths {
    const STEPS: bool = true;
    const FLOW: bool = true;

    fn step(&mut self, _: &Machine, pc: u32) -> bool {
        self.executed.insert(pc);
        true
    }

    fn branch(&mut self, pc: u32, taken: bool) {
        self.outcomes[usize::from(taken)].insert(pc);
    }
}

impl Paths {
    pub(in crate::cli) fn detail(&self, found: &Disassembly) -> Value {
        let mut report = self.report(found);
        report["unvisited"] = json!(
            found
                .routines
                .iter()
                .map(|r| r.entry)
                .filter(|&pc| !self.executed.contains(pc))
                .collect::<Vec<_>>()
        );
        report["executed"] = json!(self.executed.iter().collect::<Vec<_>>());
        report
    }

    pub(in crate::cli) fn report(&self, found: &Disassembly) -> Value {
        let mut decoded = Pcs::default();
        let mut blocks = Pcs::default();
        let mut branches = Pcs::default();
        let mut entries = Pcs::default();
        for routine in &found.routines {
            entries.insert(routine.entry);
            blocks.insert(routine.entry);
            for line in &routine.code {
                let insn = &line.insn;
                decoded.insert(insn.pc);
                if insn.branch.is_some() {
                    branches.insert(insn.pc);
                }
                if insn.branch.is_some() || line.successors != [insn.next] {
                    for &target in &line.successors {
                        blocks.insert(target);
                    }
                }
            }
        }
        let hits = |set: &Pcs| set.iter().filter(|&pc| self.executed.contains(pc)).count();
        let counts = |set: &Pcs| json!({"hit":hits(set),"total":set.len()});
        let outcomes: usize = self
            .outcomes
            .iter()
            .map(|set| branches.iter().filter(|&pc| set.contains(pc)).count())
            .sum();
        let missing: Vec<_> = self
            .executed
            .iter()
            .filter(|&pc| !decoded.contains(pc))
            .collect();
        json!({"routines":counts(&entries),"instructions":counts(&decoded),"blocks":counts(&blocks),
            "branch_outcomes":{"hit":outcomes,"total":2*branches.len()},"undecoded":missing})
    }
}

pub(super) type State = Vec<(u16, u16, u16, u64)>;

pub(super) fn state(machine: &Machine) -> State {
    let objects = machine.objects();
    (1..=objects.count())
        .map(|id| {
            let attributes = objects
                .attributes(id)
                .iter()
                .fold(0, |bits, &byte| (bits << 8) | u64::from(byte));
            (
                objects.parent(id),
                objects.sibling(id),
                objects.child(id),
                attributes,
            )
        })
        .collect()
}

pub(super) fn differences(expected: &[State], actual: &[State]) -> Value {
    let mut mismatches = Vec::new();
    let mut first = None;
    for (stop, (left, right)) in expected.iter().zip(actual).enumerate() {
        if left != right {
            mismatches.push(stop);
            first.get_or_insert_with(|| {
                let i = left
                    .iter()
                    .zip(right)
                    .position(|(a, b)| a != b)
                    .unwrap_or(left.len().min(right.len()));
                json!({"stop":stop,"object":i+1,"expected":left.get(i),"actual":right.get(i)})
            });
        }
    }
    mismatches.extend(expected.len().min(actual.len())..expected.len().max(actual.len()));
    json!({"mismatches":mismatches,"first":first})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hidden_changes_and_missing_stops() {
        let a = vec![(0, 0, 2, 0), (1, 0, 0, 4)];
        let b = vec![(0, 0, 2, 0), (1, 0, 0, 0)];
        let delta = differences(&[a.clone(), a.clone(), a.clone()], &[a, b]);
        assert_eq!(delta["mismatches"], json!([1, 2]));
        assert_eq!(delta["first"]["object"], 2);
        assert_eq!(delta["first"]["expected"], json!([1, 0, 0, 4]));
        let game = |indices: Value| json!({"lamp":{"recovered":{"runs":{"look":{"pass":true,"objects":{"mismatches":indices}}}}}});
        let old = game(json!([]));
        let new = game(delta["mismatches"].clone());
        assert_eq!(
            super::super::regressions(&old, &new),
            ["lamp recovered look"]
        );
        assert!(super::super::regressions(&new, &old).is_empty());
    }
}
