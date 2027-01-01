//! Bind the operands of one dynamic property read to a compatible live field.
use super::{Change, Explorer, References, Trace, Turn, plan::Relation};
use crate::{Coverage, Machine, Op, Operand, Stop};
use std::sync::atomic::Ordering::Relaxed;

impl Trace<'_> {
    /// Equal reads of the same global at the same instruction must agree.
    fn bind(&self, machine: &Machine, turn: &mut Turn, place: usize, value: u16) -> bool {
        let Some(insn) = self.now else { return false };
        let op = insn.operands()[place];
        let current = match op {
            Operand::Variable(v) => machine.peek_variable(v),
            _ => op.constant(),
        };
        let [cell] = self.given[place].as_slice() else {
            return current == Some(value);
        };
        let turn_no = cell.turn;
        let changes = &mut turn.way.changes;
        let new = value.to_be_bytes();
        if let Some(edit) = changes
            .iter()
            .find(|c| c.turn == turn_no && c.step == cell.step && c.address == cell.address)
        {
            return edit.new == new;
        }
        if cell.value != value {
            changes.push(Change {
                turn: turn_no,
                step: cell.step,
                address: cell.address,
                old: cell.value.to_be_bytes().to_vec(),
                new: new.to_vec(),
            });
        }
        true
    }
}

impl Explorer<'_> {
    /// Replay the prefix when a receiver depends on a word written before this prompt.
    fn history(&self, turn: &Turn) -> Option<(crate::Snapshot, Trace<'_>)> {
        let mut vm = Machine::new(
            self.program.clone(),
            crate::Config {
                seed: turn.way.seed,
                ..self.config.clone()
            },
        );
        let mut trace = self.trace(&vm, u32::MAX);
        trace.exact = true;
        for n in 0..turn.way.inputs.len() {
            if self.plan.cancel.load(Relaxed) {
                return None;
            }
            if n > 0 {
                vm.give(&turn.way.inputs[n - 1]).ok()?
            }
            trace.turn = n;
            trace.count = 0;
            if !Self::apply(&mut vm, &mut trace, &turn.way, n)
                || !matches!(
                    vm.run(&mut trace, self.plan.budget),
                    Stop::Key { .. } | Stop::Line { .. }
                )
            {
                return None;
            }
        }
        Some((vm.snapshot(), trace))
    }

    fn operands(
        &self,
        machine: &mut Machine,
        turn: &Turn,
        pc: u32,
        history: bool,
    ) -> Option<Trace<'_>> {
        machine.restore(&turn.from).ok()?;
        let mut trace = if history && !turn.way.inputs.is_empty() {
            let (snapshot, trace) = self.history(turn)?;
            if snapshot != turn.from {
                return None;
            }
            trace
        } else {
            self.trace(machine, u32::MAX)
        };
        trace.count = 0;
        trace.turn = turn.way.inputs.len();
        trace.exact = true;
        if !self.enter(machine, turn, &mut trace) {
            return None;
        }
        trace.goal = pc;
        Some(trace)
    }

    fn order_edits(&self, candidate: &mut Turn, start: usize) -> bool {
        let earlier = candidate.way.changes[start..]
            .iter()
            .any(|c| c.turn < candidate.way.inputs.len());
        candidate.way.changes.sort_by_key(|c| (c.turn, c.step));
        if earlier {
            let Some((from, _)) = self.history(candidate) else {
                return false;
            };
            candidate.from = from;
        }
        true
    }

    pub(super) fn joint(
        &self,
        machine: &mut Machine,
        turn: &Turn,
        refs: &References,
        site: u32,
        relation: &Relation,
    ) -> Option<(u32, Turn)> {
        let mut trace = self.operands(machine, turn, relation.reader.pc, relation.history)?;
        let mut trial = self.machine();
        let end = trace.count.saturating_add(self.plan.budget);
        let index = relation
            .load
            .map_or(Some(0), |load| load.operands()[1].constant());
        while trace.count < end {
            let left = end - trace.count;
            if machine.run(&mut trace, left) != Stop::Observer {
                break;
            }
            let objects = machine.objects();
            let parent = trace.given[0].first().is_some_and(|c| c.parent);
            for &(object, key) in &relation.fields {
                if self.plan.cancel.load(Relaxed) {
                    return None;
                }
                let Some(bytes) = objects.property(object, key) else {
                    continue;
                };
                for (i, &word) in bytes.as_chunks::<2>().0.iter().enumerate() {
                    if index.is_some_and(|k| usize::from(k) != i) {
                        continue;
                    }
                    let packed = u16::from_be_bytes(word);
                    let target = self.program.story().layout().routine(packed);
                    if packed == 0 || !refs.routines.contains(&target) {
                        continue;
                    }
                    let ids = if parent {
                        1..=objects.count()
                    } else {
                        object..=object
                    };
                    for id in ids {
                        if parent && objects.parent(id) != object {
                            continue;
                        }
                        let mut candidate = turn.clone();
                        if !trace.bind(machine, &mut candidate, 0, id)
                            || !trace.bind(machine, &mut candidate, 1, key.into())
                        {
                            continue;
                        }
                        if !self.order_edits(&mut candidate, turn.way.changes.len()) {
                            continue;
                        }
                        if let Some(load) = relation.load.filter(|_| index.is_none()) {
                            let Some(mut at) =
                                self.operands(&mut trial, &candidate, load.pc, relation.history)
                            else {
                                continue;
                            };
                            let start = candidate.way.changes.len();
                            let end = at.count.saturating_add(self.plan.budget);
                            while at.count < end {
                                let left = end - at.count;
                                if trial.run(&mut at, left) != Stop::Observer {
                                    break;
                                }
                                if at.count > trace.count {
                                    break;
                                }
                            }
                            if trial.pc() != load.pc
                                || at.count <= trace.count
                                || !at.bind(&trial, &mut candidate, 1, i as u16)
                            {
                                continue;
                            }
                            if !self.order_edits(&mut candidate, start) {
                                continue;
                            }
                        }
                        if candidate.way.changes.len() == turn.way.changes.len() {
                            continue;
                        }
                        let mut seen = Coverage::default();
                        if self.enter(&mut trial, &candidate, &mut seen) {
                            trial.run(&mut seen, self.plan.budget);
                            if seen.calls().contains(&(site, target)) {
                                return Some((target, candidate));
                            }
                        }
                    }
                }
            }
        }
        None
    }

    /// Try each invocation, even if another invocation already satisfied this guard.
    pub(super) fn contexts(
        &self,
        machine: &mut Machine,
        turn: &Turn,
        side: super::Side,
    ) -> Vec<Turn> {
        let mut results = Vec::new();
        let Some(mut trace) = self.operands(machine, turn, side.pc, false) else {
            return results;
        };
        let mut trial = self.machine();
        let end = trace.count.saturating_add(self.plan.budget);
        while trace.count < end && !self.plan.cancel.load(Relaxed) {
            let left = end - trace.count;
            if machine.run(&mut trace, left) != Stop::Observer {
                break;
            }
            let Some(insn) = trace.now else { break };
            let Some(branch) = insn.branch else { break };
            let want = branch.when == side.taken;
            let value = |op: Operand| match op {
                Operand::Variable(v) => machine.peek_variable(v),
                _ => op.constant(),
            };
            let Some([cell]) = trace.given.first().map(Vec::as_slice) else {
                continue;
            };
            if cell.parent {
                continue;
            }
            let chosen = match insn.op {
                Op::Jz => {
                    if (cell.value == 0) == want {
                        continue;
                    }
                    u16::from(!want)
                }
                Op::Je => {
                    let keys: Vec<_> = insn.operands()[1..]
                        .iter()
                        .copied()
                        .filter_map(value)
                        .collect();
                    if keys.contains(&cell.value) == want {
                        continue;
                    }
                    if want {
                        let Some(&v) = keys.first() else { continue };
                        v
                    } else {
                        let Some(v) = (0..=keys.len() as u16).find(|v| !keys.contains(v)) else {
                            continue;
                        };
                        v
                    }
                }
                Op::TestAttr | Op::Jin => {
                    let Some(arg) = value(insn.operands()[1]) else {
                        continue;
                    };
                    let objects = machine.objects();
                    let satisfies = |id| {
                        if insn.op == Op::Jin {
                            objects.parent(id) == arg
                        } else {
                            objects.attribute(id, arg)
                        }
                    };
                    if satisfies(cell.value) == want {
                        continue;
                    }
                    let Some(v) = (1..=objects.count()).find(|&v| satisfies(v) == want) else {
                        continue;
                    };
                    v
                }
                _ => break,
            };
            let mut changed = turn.clone();
            if !trace.bind(machine, &mut changed, 0, chosen)
                || changed.way.changes.len() == turn.way.changes.len()
            {
                continue;
            }
            changed.way.changes.sort_by_key(|c| (c.turn, c.step));
            let last = changed.way.changes.last().unwrap().step;
            let Some(before) = (trace.count - 1).checked_sub(last) else {
                continue;
            };
            if !self.enter(&mut trial, &changed, &mut ())
                || trial.run(&mut (), before) != Stop::Budget
                || trial.pc() != side.pc
            {
                continue;
            }
            let mut sides = super::Sides::default();
            trial.run(&mut sides, 1);
            if sides.0[usize::from(side.taken)].contains(side.pc) {
                results.push(changed)
            }
        }
        results
    }
}
