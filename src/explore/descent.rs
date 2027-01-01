//! Work backwards to an executed prerequisite, then replay forward from its witness.
use super::{Explorer, Found, References, Side, Sides, Targets, Turn};
use crate::{Coverage, Machine, Op, Operand};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::Ordering::Relaxed;

#[derive(Default)]
struct Evidence {
    entered: BTreeSet<u32>,
    branches: BTreeMap<Side, Vec<usize>>,
    tables: BTreeMap<u32, Vec<usize>>,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Goal {
    Guard(Side),
    Context(Side),
    Call(u32, u32),
}

impl Evidence {
    fn record(&mut self, refs: &References, n: usize, coverage: &Coverage, sides: &Sides) {
        for &(pc, target) in coverage.calls() {
            self.entered.insert(target);
            if refs.tables.contains_key(&pc) {
                let turns = self.tables.entry(pc).or_default();
                if turns.last() != Some(&n) {
                    turns.push(n);
                }
            }
        }
        for side in sides.iter() {
            self.branches.entry(side).or_default().push(n);
        }
    }

    fn frontier(&self, refs: &References, missing: &BTreeSet<u32>) -> BTreeMap<Goal, &[usize]> {
        let mut goals = BTreeMap::new();
        let mut pending = missing.clone();
        let mut visited = BTreeSet::new();
        while let Some(pc) = pending.pop_first() {
            if !visited.insert(pc) {
                continue;
            }
            let (owner, guards) = &refs.calls[&pc];
            for &side in guards {
                let opposite = Side {
                    pc: side.pc,
                    taken: !side.taken,
                };
                if let Some(turns) = self.branches.get(&opposite) {
                    if !self.branches.contains_key(&side) {
                        goals.insert(Goal::Guard(side), turns.as_slice());
                    } else if missing.contains(&pc) {
                        goals.insert(Goal::Context(side), turns.as_slice());
                    }
                }
            }
            if self.entered.contains(owner) {
                continue;
            }
            for &caller in refs.callers.get(owner).into_iter().flatten() {
                if let Some(turns) = self.tables.get(&caller) {
                    goals.insert(Goal::Call(caller, *owner), turns.as_slice());
                } else {
                    pending.insert(caller);
                }
            }
        }
        goals
    }
}

impl Explorer<'_> {
    /// Invert only the contiguous run of table entries supported by the IR.
    fn select(
        &self,
        machine: &mut Machine,
        turn: &Turn,
        refs: &References,
        pc: u32,
        target: u32,
    ) -> Option<Turn> {
        let (load, known) = &refs.tables[&pc];
        let cells = self.cells(machine, turn, load.pc, true);
        if cells.is_empty() || machine.pc() != load.pc {
            return None;
        }
        let base = match load.operands()[0] {
            Operand::Variable(v @ 1..) => machine.peek_variable(v)?,
            op => op.constant()?,
        };
        let layout = self.program.story().layout();
        let globals = layout.globals..layout.globals + 2 * (256 - 16);
        let (words, _) = machine.memory().get(usize::from(base)..)?.as_chunks::<2>();
        let index = words
            .iter()
            .map(|&w| layout.routine(u16::from_be_bytes(w)))
            .take_while(|t| known.contains(t))
            .position(|t| t == target)? as u16;
        for cell in cells {
            if cell.size != 2
                || !globals.contains(&cell.address)
                || (cell.address - globals.start) % 2 != 0
                || cell.value == index
            {
                continue;
            }
            let variable = 16 + ((cell.address - globals.start) / 2) as u8;
            let candidate = self.with_global(turn, cell.step, variable, cell.value, index);
            if let Some(turn) = self.reach_call(machine, candidate, refs, pc, target) {
                return Some(turn);
            }
        }
        None
    }

    /// A new selector can change the outcome of a call tested before the table read.
    fn reach_call(
        &self,
        machine: &mut Machine,
        mut turn: Turn,
        refs: &References,
        pc: u32,
        target: u32,
    ) -> Option<Turn> {
        let mut tried = BTreeSet::new();
        loop {
            if self.plan.cancel.load(Relaxed) {
                return None;
            }
            let mut trace = (Coverage::default(), Sides::default());
            if !self.enter(machine, &turn, &mut trace) {
                return None;
            }
            machine.run(&mut trace, self.plan.budget);
            let (seen, sides) = trace;
            if seen.calls().contains(&(pc, target)) {
                return Some(turn);
            }
            let mut pending = vec![refs.calls[&pc].1.as_slice()];
            let mut visited = BTreeSet::new();
            let mut next = None;
            while let Some(path) = pending.pop() {
                let Some(&side) = path
                    .iter()
                    .find(|s| !sides.0[usize::from(s.taken)].contains(s.pc))
                else {
                    continue;
                };
                if !visited.insert(side) || !sides.0[usize::from(!side.taken)].contains(side.pc) {
                    continue;
                }
                if let Some(&call) = refs.tested_calls.get(&side.pc) {
                    let nonzero =
                        self.program.story().decode(side.pc).ok()?.branch?.when != side.taken;
                    for &(_, callee) in seen.calls().range((call, 0)..=(call, u32::MAX)) {
                        if let Some(paths) = refs.returns.get(&(callee, nonzero)) {
                            pending.extend(paths.iter().map(Vec::as_slice));
                        }
                    }
                } else if tried.insert(side)
                    && let Some(candidate) = self.prerequisite(machine, &turn, refs, side)
                {
                    next = Some(candidate);
                    break;
                }
            }
            turn = next?;
        }
    }

    fn prerequisite(
        &self,
        machine: &mut Machine,
        turn: &Turn,
        refs: &References,
        side: Side,
    ) -> Option<Turn> {
        let insn = self.program.story().decode(side.pc).ok()?;
        let want = insn.branch?.when == side.taken;
        if matches!(insn.op, Op::TestAttr | Op::Jin) {
            let mut at = super::At {
                reader: side.pc,
                step: 0,
            };
            if !self.enter(machine, turn, &mut at)
                || machine.run(&mut at, self.plan.budget) != crate::Stop::Observer
            {
                return None;
            }
            let value = |op: Operand| match op {
                Operand::Variable(v) => machine.peek_variable(v),
                _ => op.constant(),
            };
            let [a, b] = insn.operands() else { return None };
            let objects = machine.objects();
            let (var, new) = match (insn.op, *a, *b) {
                (Op::Jin, _, Operand::Variable(g @ 16..)) if want => {
                    (g, objects.parent(value(*a)?))
                }
                (op, Operand::Variable(g @ 16..), _) => {
                    let arg = value(*b)?;
                    let id = (1..=objects.count()).find(|&id| {
                        let test = if op == Op::Jin {
                            objects.parent(id) == arg
                        } else {
                            objects.attribute(id, arg)
                        };
                        test == want
                    })?;
                    (g, id)
                }
                _ => return None,
            };
            let old = machine.global(var);
            if old == new {
                return None;
            }
            let candidate = self.with_global(turn, at.step, var, old, new);
            let done = self.turn(machine, &candidate)?;
            return done.sides.0[usize::from(side.taken)]
                .contains(side.pc)
                .then_some(candidate);
        }
        self.redirect(machine, turn, side, refs.models.get(&side))
            .map(|(turn, _)| turn)
    }

    pub(super) fn descend(
        &self,
        refs: &References,
        turns: &mut Vec<Turn>,
        targets: &Targets,
        progress: &impl Fn(usize, usize, usize),
    ) -> Option<Found> {
        let mut missing: BTreeSet<_> = targets
            .iter()
            .filter(|(_, v)| v.is_empty())
            .map(|(&pc, _)| pc)
            .collect();
        let mut machine = self.machine();
        let mut evidence = Evidence::default();
        let mut found = Found::default();
        let mut tried = BTreeMap::<Goal, usize>::new();
        let initial = turns.len();
        let mut paths = vec![BTreeSet::new(); initial];
        let mut next = 0;
        while !missing.is_empty() {
            for (n, turn) in turns.iter().enumerate().skip(next) {
                if self.plan.cancel.load(Relaxed) {
                    return None;
                }
                progress(self.plan.rounds, n - next + 1, turns.len() - next);
                let mut trace = (Coverage::default(), Sides::default());
                if !self.enter(&mut machine, turn, &mut trace) {
                    continue;
                }
                machine.run(&mut trace, self.plan.budget);
                evidence.record(refs, n, &trace.0, &trace.1);
                for &site in &missing {
                    if let Some(relation) = refs.relations.get(&site)
                        && trace.0.executed().any(|pc| pc == relation.reader.pc)
                        && let Some((target, candidate)) =
                            self.joint(&mut machine, turn, refs, site, relation)
                    {
                        found.calls.entry((site, target)).or_insert(candidate.way);
                    }
                }
                for &(pc, _) in found.calls.keys() {
                    missing.remove(&pc);
                }
                if n < initial {
                    continue;
                }
                for &edge in trace.0.calls() {
                    if refs.sites.contains(edge.0) {
                        found.calls.entry(edge).or_insert_with(|| turn.way.clone());
                    }
                }
                for probe in &refs.receivers {
                    if missing.contains(&probe.site)
                        && trace.0.executed().any(|pc| pc == probe.reader)
                    {
                        let result = self.receiver(&mut machine, std::slice::from_ref(turn), probe);
                        for (edge, way) in result.calls {
                            found.calls.entry(edge).or_insert(way);
                        }
                    }
                }
                for &(pc, _) in found.calls.keys() {
                    missing.remove(&pc);
                }
            }
            next = turns.len();
            let frontier = evidence.frontier(refs, &missing);
            for (i, (goal, witnesses)) in frontier.iter().enumerate() {
                progress(self.plan.rounds, i + 1, frontier.len());
                let goal = *goal;
                let cursor = tried.entry(goal).or_default();
                while let Some(&n) = witnesses.get(*cursor) {
                    if self.plan.cancel.load(Relaxed) {
                        return None;
                    }
                    *cursor += 1;
                    let turn = &turns[n];
                    let result = match goal {
                        Goal::Context(side) => {
                            if paths[n].contains(&side) {
                                continue;
                            }
                            let alternatives = self.contexts(&mut machine, turn, side);
                            if alternatives.is_empty() {
                                continue;
                            }
                            let mut path = paths[n].clone();
                            path.insert(side);
                            paths.extend(std::iter::repeat_n(path, alternatives.len()));
                            turns.extend(alternatives);
                            break;
                        }
                        Goal::Guard(side) => self.prerequisite(&mut machine, turn, refs, side),
                        Goal::Call(pc, target) => self.select(&mut machine, turn, refs, pc, target),
                    };
                    if let Some(candidate) = result {
                        paths.push(paths[n].clone());
                        turns.push(candidate);
                        break;
                    }
                }
            }
            if turns.len() == next {
                break;
            }
        }
        Some(found)
    }
}
