//! Routine-relative snapshots for branch tests and object transfers.
use super::{
    Body, Effect, Instruction, OriginPath, code,
    paths::{index, states},
};
use crate::{
    Op,
    idioms::flow::{GLOBAL, Origin, Origins, State},
};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Term {
    Constant(u16),
    Variable(u8),
    Result(u32),
    Item(u32),
}

#[derive(Debug, Serialize)]
pub struct Traversal {
    pub child: u32,
    pub sibling: u32,
    pub owner: Option<Term>,
    pub moves: Vec<u32>,
}

#[derive(Debug, Serialize)]
pub struct Alternative {
    pub join: u32,
    pub incoming: u32,
    pub operands: Vec<Option<Term>>,
}

#[derive(Debug, Serialize)]
pub struct Expression {
    pub pc: u32,
    #[serde(serialize_with = "crate::decode::name")]
    pub op: Op,
    pub operands: Vec<Option<Term>>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub alternatives: Vec<Alternative>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub invalidated_by: Vec<u32>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub stale_at: Vec<u32>,
}

fn supported(op: Op) -> bool {
    use Op::*;
    matches!(
        op,
        Je | Jz
            | Jl
            | Jg
            | Jin
            | Test
            | TestAttr
            | CheckArgCount
            | GetChild
            | GetSibling
            | GetParent
            | GetProp
            | GetPropAddr
            | GetNextProp
            | GetPropLen
            | Loadw
            | Loadb
            | And
            | Or
            | Not
            | Add
            | Sub
            | Mul
            | Div
            | Mod
            | LogShift
            | ArtShift
            | InsertObj
            | RemoveObj
    )
}

struct Analysis<'a> {
    body: &'a Body,
    before: Vec<Option<State>>,
    cursors: BTreeMap<Origins, u32>,
}

impl Analysis<'_> {
    fn terms(&self, values: Vec<Origins>) -> Vec<Option<Term>> {
        values
            .iter()
            .map(|set| {
                if set.len() != 1 {
                    return self.cursors.get(set).copied().map(Term::Item);
                }
                match *set.first()? {
                    Origin::Constant(n) => Some(Term::Constant(n)),
                    Origin::Variable(n) => Some(Term::Variable(n)),
                    Origin::Result(pc)
                        if supported(self.body.instructions[index(self.body, pc)?].insn.op) =>
                    {
                        Some(Term::Result(pc))
                    }
                    _ => None,
                }
            })
            .collect()
    }

    fn cursor(&self, i: usize) -> Option<(Origins, u32)> {
        let ins = &self.body.instructions[i].insn;
        let mut set = self.before[i].clone()?.operands(ins).pop()?;
        if set.len() != 2 || !set.remove(&Origin::Result(ins.pc)) {
            return None;
        }
        let Origin::Result(child) = *set.first()? else {
            return None;
        };
        if self.body.instructions[index(self.body, child)?].insn.op != Op::GetChild {
            return None;
        }
        set.insert(Origin::Result(ins.pc));
        Some((set, child))
    }

    // Replay the straight continuation with routine-entry definitions.
    fn replay(&self, row: &OriginPath, target: usize) -> Option<Vec<Origins>> {
        let code = &self.body.instructions;
        let from = index(self.body, row.incoming)?;
        let mut state = self.before[from].clone()?;
        code::step(&mut state, &code[from]);
        let mut at = index(self.body, row.join)?;
        while at != target {
            code::step(&mut state, &code[at]);
            let [next] = code[at].successors[..] else {
                return None;
            };
            at = index(self.body, next)?;
        }
        Some(state.operands(&code[target].insn))
    }

    fn expression(&self, i: usize) -> Option<Expression> {
        let line = &self.body.instructions[i];
        let ins = &line.insn;
        let operands = self.terms(self.before[i].clone()?.operands(ins));
        let alternatives = line
            .origin_paths
            .iter()
            .map(|row| Alternative {
                join: row.join,
                incoming: row.incoming,
                operands: self
                    .replay(row, i)
                    .map(|v| self.terms(v))
                    .unwrap_or_else(|| vec![None; operands.len()]),
            })
            .collect();
        Some(Expression {
            pc: ins.pc,
            op: ins.op,
            operands,
            alternatives,
            invalidated_by: vec![],
            stale_at: vec![],
        })
    }
}

impl Expression {
    fn terms(&self) -> impl Iterator<Item = Term> + '_ {
        self.operands
            .iter()
            .chain(self.alternatives.iter().flat_map(|a| &a.operands))
            .flatten()
            .copied()
    }
}

pub(super) fn build(body: &mut Body) {
    if !body.instructions.iter().any(|line| {
        line.insn.branch.is_some() || matches!(line.insn.op, Op::InsertObj | Op::RemoveObj)
    }) {
        return;
    }
    let mut analysis = Analysis {
        body,
        before: states(body, State::default(), State::merge_symbolic),
        cursors: BTreeMap::new(),
    };
    let mut items = BTreeMap::new();
    let mut work = vec![];
    let mut predecessors = vec![vec![]; body.instructions.len()];
    for (i, line) in body.instructions.iter().enumerate() {
        let ins = &line.insn;
        for &pc in &line.successors {
            if let Some(to) = index(body, pc) {
                predecessors[to].push(i)
            }
        }
        if ins.op == Op::GetSibling
            && let Some((pair, child)) = analysis.cursor(i)
        {
            analysis.cursors.insert(pair, ins.pc);
            items.insert(ins.pc, child);
        }
        if supported(ins.op)
            && (ins.branch.is_some() || matches!(ins.op, Op::InsertObj | Op::RemoveObj))
        {
            work.push(i);
        }
    }
    let mut nodes = BTreeMap::new();
    while let Some(i) = work.pop() {
        let pc = body.instructions[i].insn.pc;
        if nodes.contains_key(&pc) {
            continue;
        }
        if let Some(node) = analysis.expression(i) {
            for term in node.terms() {
                if let Term::Result(at) = term {
                    work.push(index(body, at).unwrap());
                }
            }
            nodes.insert(pc, node);
        }
    }
    body.traversals = items
        .iter()
        .map(|(&sibling, &child)| Traversal {
            sibling,
            child,
            owner: nodes[&child].operands[0],
            moves: nodes
                .values()
                .filter(|n| {
                    matches!(n.op, Op::InsertObj | Op::RemoveObj)
                        && n.operands[0] == Some(Term::Item(sibling))
                })
                .map(|n| n.pc)
                .collect(),
        })
        .collect();
    let guards: BTreeSet<_> = body
        .instructions
        .iter()
        .flat_map(|l| l.guards.iter().map(|g| g.pc))
        .collect();
    for pc in guards {
        if nodes.contains_key(&pc) {
            let reads = dependencies(&nodes, &items, pc);
            invalidate(body, &predecessors, nodes.get_mut(&pc).unwrap(), &reads);
        }
    }
    body.guard_expressions = nodes.into_values().collect();
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Read {
    Global(u8),
    Tree,
    Attribute(Option<u16>),
    Property(Option<u16>),
    Memory,
}
type Reads = BTreeSet<(Option<u32>, Read)>;

fn dependencies(nodes: &BTreeMap<u32, Expression>, items: &BTreeMap<u32, u32>, pc: u32) -> Reads {
    use Op::*;
    let mut work = vec![pc];
    let mut seen = BTreeSet::new();
    let mut reads = Reads::new();
    while let Some(at) = work.pop() {
        if !seen.insert(at) {
            continue;
        }
        let n = &nodes[&at];
        let field = match n.operands.get(1) {
            Some(Some(Term::Constant(v))) => Some(*v),
            _ => None,
        };
        let read = match n.op {
            Jin | GetChild | GetSibling | GetParent => Some(Read::Tree),
            TestAttr => Some(Read::Attribute(field)),
            GetProp => Some(Read::Property(field)),
            Loadw | Loadb | GetPropAddr | GetPropLen | GetNextProp => Some(Read::Memory),
            _ => None,
        };
        if let Some(r) = read {
            reads.insert((Some(at), r));
        }
        for term in n.terms() {
            match term {
                Term::Variable(v) if v >= GLOBAL => {
                    reads.insert((None, Read::Global(v)));
                }
                Term::Result(p) => work.push(p),
                Term::Item(s) => work.push(items[&s]),
                _ => {}
            }
        }
    }
    reads
}

impl Read {
    fn changed(self, line: &Instruction) -> bool {
        let global = |v: u8| v >= GLOBAL && (self == Self::Memory || self == Self::Global(v));
        let aliases = |a: Option<u16>, b: Option<u16>| a.is_none() || b.is_none() || a == b;
        line.effects.iter().any(|e| match e {
            Effect::MayClobber | Effect::Table { value: Some(_), .. } => true,
            Effect::Result { variable } => global(*variable),
            Effect::Variable { variable, .. } | Effect::Adjust { variable, .. } => variable
                .constant()
                .map_or(matches!(self, Self::Global(_) | Self::Memory), |v| {
                    global(v as u8)
                }),
            Effect::Move { .. } => matches!(self, Self::Memory | Self::Tree),
            Effect::Attribute { attribute, .. } => {
                self == Self::Memory
                    || matches!(self,Self::Attribute(a) if aliases(a,attribute.constant()))
            }
            Effect::Property {
                property,
                value: Some(_),
                ..
            } => {
                self == Self::Memory
                    || matches!(self,Self::Property(p) if aliases(p,property.constant()))
            }
            _ => false,
        })
    }
}

/// Walk back to each sampled read, then propagate possible changes through
/// the region dominated by the guard outcome. Writes take effect on exit.
fn invalidate(body: &Body, pred: &[Vec<usize>], node: &mut Expression, reads: &Reads) {
    if reads.is_empty() {
        return;
    }
    let code = &body.instructions;
    let start = index(body, node.pc).unwrap();
    let mut writes = BTreeSet::new();
    let mut stale = BTreeSet::new();
    for &(anchor, read) in reads {
        if anchor == Some(node.pc) {
            continue;
        }
        let mut work = pred[start].clone();
        let mut seen = BTreeSet::new();
        while let Some(i) = work.pop() {
            if !seen.insert(i) {
                continue;
            }
            let pc = code[i].insn.pc;
            if read.changed(&code[i]) {
                writes.insert(pc);
                stale.insert(node.pc);
            } else if Some(pc) != anchor {
                work.extend(&pred[i]);
            }
        }
    }
    let mut work = vec![(start, !stale.is_empty())];
    let mut seen = BTreeSet::new();
    while let Some((i, old)) = work.pop() {
        if !seen.insert((i, old)) {
            continue;
        }
        let line = &code[i];
        if old {
            stale.insert(line.insn.pc);
        }
        let changed = reads.iter().any(|(_, r)| r.changed(line));
        if changed {
            writes.insert(line.insn.pc);
        }
        for &pc in &line.successors {
            if let Some(next) = index(body, pc)
                && code[next].guards.iter().any(|g| g.pc == node.pc)
            {
                work.push((next, old || changed));
            }
        }
    }
    node.invalidated_by = writes.into_iter().collect();
    node.stale_at = stale.into_iter().collect();
}
