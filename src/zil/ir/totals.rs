//! Numeric state updates and traversal-derived value evidence.
use super::{Body, Effect, Guard, Instruction, Producer, paths::index};
use crate::{Op, Operand, Target, idioms::flow::GLOBAL};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Serialize)]
pub struct Totals {
    pub word_bits: u8,
    pub evidence: &'static str,
    pub counters: Vec<Counter>,
    pub walks: Vec<Walk>,
    pub ancestry: Vec<Ancestry>,
}

#[derive(Debug, Serialize)]
pub struct Counter {
    pub variable: u8,
    pub setters: Vec<Setter>,
    pub gates: Vec<Site>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub choices: Vec<CounterChoice>,
}

#[derive(Debug, Serialize)]
pub struct CounterChoice {
    pub guard: Site,
    pub when_true: BTreeSet<u32>,
    pub when_false: BTreeSet<u32>,
}

#[derive(Debug, Serialize, Clone, Copy)]
pub struct Site {
    pub routine: u32,
    pub pc: u32,
}

#[derive(Debug, Serialize)]
pub struct Setter {
    #[serde(flatten)]
    pub site: Site,
    pub expression: Option<Producer>,
    pub delta: Option<i16>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub arguments: Vec<Contribution>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub helpers: Vec<Helper>,
}

#[derive(Debug, Serialize)]
pub struct Contribution {
    #[serde(flatten)]
    pub site: Site,
    pub argument: u8,
    pub value: Option<Producer>,
    pub delta: Option<i16>,
    pub reset: Option<u32>,
}

#[derive(Debug, Serialize)]
pub struct Helper {
    pub call: u32,
    pub routine: u32,
    pub returns: Vec<u32>,
}

#[derive(Debug, Serialize)]
pub struct Walk {
    pub routine: u32,
    pub sibling: u32,
    pub reductions: Vec<Reduction>,
    pub exits: Vec<Guard>,
    pub quantifier: Option<Quantifier>,
    pub unresolved: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Quantifier {
    Any,
    All,
}

#[derive(Debug, Serialize)]
pub struct Reduction {
    pub pc: u32,
    pub accumulator: u8,
    pub term: Option<Producer>,
    pub delta: Option<i16>,
    pub property: Option<u16>,
    pub returns: Vec<u32>,
}

#[derive(Debug, Serialize)]
pub struct Ancestry {
    #[serde(flatten)]
    pub site: Site,
    pub parents: Vec<u32>,
    pub repeated: bool,
}

fn at(body: &Body, pc: u32) -> Option<&Instruction> {
    Some(&body.instructions[index(body, pc)?])
}

fn origin(line: &Instruction, operand: usize) -> Option<Producer> {
    let [single] = line.origins.get(operand)?.as_slice() else {
        return None;
    };
    Some(*single)
}

fn assignment(line: &Instruction) -> Option<(u8, Option<Producer>)> {
    line.effects.iter().find_map(|effect| {
        let (variable, term) = match effect {
            Effect::Result { variable } => (*variable, Some(Producer::Result(line.insn.pc))),
            Effect::Variable { variable, .. } => {
                (u8::try_from(variable.constant()?).ok()?, origin(line, 1))
            }
            Effect::Adjust { variable, .. } => (
                u8::try_from(variable.constant()?).ok()?,
                Some(Producer::Result(line.insn.pc)),
            ),
            _ => return None,
        };
        (variable >= GLOBAL).then_some((variable, term))
    })
}

/// The word added to a variable, and whether it is subtracted.
fn update(line: &Instruction, variable: u8) -> Option<(Option<Producer>, bool)> {
    let args = line.insn.operands();
    let v = Operand::Variable(variable);
    match line.insn.op {
        Op::Add if args[1] == v => Some((origin(line, 0), false)),
        Op::Add | Op::Sub if args[0] == v => Some((origin(line, 1), line.insn.op == Op::Sub)),
        Op::Inc | Op::IncChk | Op::Dec | Op::DecChk
            if args[0].constant() == Some(variable.into()) =>
        {
            Some((
                Some(Producer::Constant(1)),
                matches!(line.insn.op, Op::Dec | Op::DecChk),
            ))
        }
        _ => None,
    }
}

fn signed(term: Option<Producer>, minus: bool) -> Option<i16> {
    let Producer::Constant(n) = term? else {
        return None;
    };
    Some(if minus { n.wrapping_neg() } else { n } as i16)
}

fn result(body: &Body, term: Option<Producer>) -> Option<&Instruction> {
    let Producer::Result(pc) = term? else {
        return None;
    };
    at(body, pc)
}

fn reset(body: &Body, call: &Instruction, arg: usize, value: Option<Producer>) -> Option<u32> {
    let [next] = call.successors[..] else {
        return None;
    };
    let next = at(body, next)?;
    let args = next.insn.operands();
    match (next.insn.op, args) {
        (Op::Store, [dest, zero]) if zero.constant() == Some(0) => {
            let Operand::Variable(n) = *call.insn.operands().get(arg)? else {
                return None;
            };
            (n >= GLOBAL && dest.constant() == Some(n.into())).then_some(next.insn.pc)
        }
        (Op::PutProp, [obj, prop, zero]) if zero.constant() == Some(0) => {
            let get = result(body, value)?;
            (get.insn.op == Op::GetProp && get.insn.operands() == [*obj, *prop])
                .then_some(next.insn.pc)
        }
        _ => None,
    }
}

type Callers<'a> = BTreeMap<u32, Vec<(&'a Body, &'a Instruction)>>;

fn setter(
    body: &Body,
    line: &Instruction,
    variable: u8,
    expression: Option<Producer>,
    callers: &Callers,
    bodies: &BTreeMap<u32, &Body>,
) -> Setter {
    let site = Site {
        routine: body.id,
        pc: line.insn.pc,
    };
    let change = update(line, variable);
    let mut arguments = vec![];
    if let Some((Some(Producer::Variable(n)), minus)) = change
        && (1..GLOBAL).contains(&n)
    {
        for &(caller, call) in callers.get(&body.id).into_iter().flatten() {
            let arg = n as usize;
            let value = if arg < call.origins.len() {
                origin(call, arg)
            } else {
                body.locals.get(arg - 1).copied().map(Producer::Constant)
            };
            arguments.push(Contribution {
                site: Site {
                    routine: caller.id,
                    pc: call.insn.pc,
                },
                argument: n,
                value,
                delta: signed(value, minus),
                reset: reset(caller, call, arg, value),
            });
        }
    }
    let mut helpers = vec![];
    let mut work = vec![expression];
    let mut seen = BTreeSet::new();
    while let Some(term) = work.pop() {
        let Some(node) = result(body, term) else {
            continue;
        };
        if !seen.insert(node.insn.pc) {
            continue;
        }
        if let Some(call) = &node.call {
            if call.callback {
                continue;
            }
            for &id in call.targets.iter().flatten() {
                let returns = bodies
                    .get(&id)
                    .into_iter()
                    .flat_map(|b| &b.instructions)
                    .filter(|i| {
                        i.returns.is_some()
                            || i.insn
                                .branch
                                .is_some_and(|b| matches!(b.to, Target::Return(_)))
                    })
                    .map(|i| i.insn.pc)
                    .collect();
                helpers.push(Helper {
                    call: node.insn.pc,
                    routine: id,
                    returns,
                });
            }
        } else {
            work.extend((0..node.origins.len()).map(|i| origin(node, i)));
        }
    }
    Setter {
        site,
        expression,
        delta: change.and_then(|(t, m)| signed(t, m)),
        arguments,
        helpers,
    }
}

fn component(body: &Body, start: u32) -> BTreeSet<u32> {
    let mut work = vec![start];
    let mut reverse: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
    while let Some(pc) = work.pop() {
        let Some(line) = at(body, pc) else { continue };
        for &dest in &line.successors {
            let edges = reverse.entry(dest).or_default();
            if edges.is_empty() && dest != start {
                work.push(dest);
            }
            edges.push(pc);
        }
    }
    let mut nodes = BTreeSet::new();
    work.push(start);
    while let Some(pc) = work.pop() {
        if nodes.insert(pc) {
            work.extend(reverse.remove(&pc).unwrap_or_default());
        }
    }
    nodes
}

fn cursor(line: &Instruction, walk: &super::Traversal) -> bool {
    let Some(origins) = line.origins.first() else {
        return false;
    };
    origins.len() == 2
        && [walk.child, walk.sibling]
            .iter()
            .all(|p| origins.contains(&Producer::Result(*p)))
}

fn reduction(body: &Body, line: &Instruction, walk: &super::Traversal) -> Option<Reduction> {
    let accumulator = line.insn.store.or_else(|| {
        line.effects.iter().find_map(|e| {
            if let Effect::Adjust { variable, .. } = e {
                u8::try_from(variable.constant()?).ok()
            } else {
                None
            }
        })
    })?;
    if accumulator == 0 {
        return None;
    }
    let (term, minus) = update(line, accumulator)?;
    let property = result(body, term)
        .filter(|p| p.insn.op == Op::GetProp && cursor(p, walk))
        .and_then(|p| p.insn.operands()[1].constant());
    let pc = line.insn.pc;
    let returns = body
        .instructions
        .iter()
        .filter(|i| i.return_origins.contains(&Producer::Result(pc)))
        .map(|i| i.insn.pc)
        .collect();
    Some(Reduction {
        pc,
        accumulator,
        term,
        delta: signed(term, minus),
        property,
        returns,
    })
}

fn walk(body: &Body, t: &super::Traversal) -> Walk {
    let nodes = component(body, t.sibling);
    let mut reductions = vec![];
    let mut exits = vec![];
    let mut unresolved = nodes.contains(&t.child);
    let mut exhausted = BTreeSet::new();
    let mut early = BTreeSet::new();
    for &pc in &nodes {
        let line = at(body, pc).unwrap();
        if let Some(r) = reduction(body, line, t) {
            reductions.push(r);
        }
        unresolved |= line.effects.iter().any(|e| {
            matches!(
                e,
                Effect::MayClobber
                    | Effect::Move { .. }
                    | Effect::Table { value: Some(_), .. }
                    | Effect::Property { value: Some(_), .. }
                    | Effect::Attribute { .. }
            )
        });
        let Some(branch) = line.insn.branch else {
            continue;
        };
        for (when, to) in [
            (branch.when, branch.to),
            (!branch.when, Target::Address(line.insn.next)),
        ] {
            let result = match to {
                Target::Address(dest) if nodes.contains(&dest) => continue,
                Target::Return(b) => Some(u16::from(b)),
                Target::Address(dest) => at(body, dest)
                    .and_then(|i| i.returns)
                    .and_then(|o| o.constant()),
            };
            exits.push(Guard { pc, when });
            if (pc == t.sibling && !when) || (line.insn.op == Op::Jz && when && cursor(line, t)) {
                exhausted.insert(result);
            } else {
                early.insert(result);
            }
        }
    }
    unresolved |= exhausted.is_empty() || !early.is_empty() && early.contains(&None);
    if let Some(child) = at(body, t.child)
        && let Some(b) = child.insn.branch
    {
        let empty = if b.when {
            Target::Address(child.insn.next)
        } else {
            b.to
        };
        match empty {
            Target::Address(pc) if !nodes.contains(&pc) => {
                exhausted.insert(
                    at(body, pc)
                        .and_then(|i| i.returns)
                        .and_then(|v| v.constant()),
                );
            }
            Target::Return(v) => {
                exhausted.insert(Some(u16::from(v)));
            }
            _ => {}
        }
    }
    unresolved |= exhausted.len() > 1;
    let quantifier = match (exhausted.pop_first(), early.pop_first()) {
        (Some(Some(0)), Some(Some(1))) if exhausted.is_empty() && early.is_empty() => {
            Some(Quantifier::Any)
        }
        (Some(Some(1)), Some(Some(0))) if exhausted.is_empty() && early.is_empty() => {
            Some(Quantifier::All)
        }
        _ => None,
    };
    Walk {
        routine: body.id,
        sibling: t.sibling,
        reductions,
        exits,
        quantifier,
        unresolved,
    }
}

fn ancestry(body: &Body, line: &Instruction) -> Option<Ancestry> {
    let mut parents = BTreeSet::new();
    let mut work = vec![line];
    let mut repeated = false;
    while let Some(test) = work.pop() {
        for origin in &test.origins[0] {
            if let Producer::Result(pc) = origin
                && let Some(p) = at(body, *pc)
                && p.insn.op == Op::GetParent
            {
                repeated |= *pc == test.insn.pc;
                if parents.insert(*pc) {
                    work.push(p);
                }
            }
        }
    }
    (!parents.is_empty()).then(|| Ancestry {
        site: Site {
            routine: body.id,
            pc: line.insn.pc,
        },
        parents: parents.into_iter().collect(),
        repeated,
    })
}

/// Sites requiring opposite outcomes of the same dynamic branch.
fn choices(setters: &[Setter], bodies: &BTreeMap<u32, &Body>) -> Vec<CounterChoice> {
    let mut arms = BTreeMap::<_, [BTreeSet<u32>; 2]>::new();
    for site in setters
        .iter()
        .flat_map(|s| std::iter::once(s.site).chain(s.arguments.iter().map(|a| a.site)))
    {
        if let Some(line) = at(bodies[&site.routine], site.pc) {
            for g in &line.guards {
                arms.entry((site.routine, g.pc)).or_default()[usize::from(g.when)].insert(site.pc);
            }
        }
    }
    arms.into_iter()
        .filter_map(|((routine, pc), [when_false, when_true])| {
            (!when_true.is_empty() && !when_false.is_empty()).then_some(CounterChoice {
                guard: Site { routine, pc },
                when_true,
                when_false,
            })
        })
        .collect()
}

pub(super) fn build(bodies: &[Body]) -> Totals {
    let mut writes: BTreeMap<_, Vec<_>> = BTreeMap::new();
    let mut callers = Callers::new();
    let mut walks = vec![];
    let mut ancestry_reads = vec![];
    let mut gates: BTreeMap<_, Vec<_>> = BTreeMap::new();
    let mut numeric = BTreeSet::new();
    let by_id = bodies.iter().map(|b| (b.id, b)).collect();
    for body in bodies {
        walks.extend(body.traversals.iter().map(|t| walk(body, t)));
        for line in &body.instructions {
            if let Some(call) = &line.call
                && !call.callback
            {
                for &id in call.targets.iter().flatten() {
                    callers.entry(id).or_default().push((body, line));
                }
            }
            if let Some((v, term)) = assignment(line) {
                if result(body, term).is_some_and(|i| {
                    matches!(
                        i.insn.op,
                        Op::Add | Op::Sub | Op::Inc | Op::Dec | Op::IncChk | Op::DecChk
                    )
                }) {
                    numeric.insert(v);
                }
                writes.entry(v).or_default().push((body, line, term));
            }
            if matches!(
                line.insn.op,
                Op::Je | Op::Jz | Op::Jl | Op::Jg | Op::IncChk | Op::DecChk
            ) {
                for (i, arg) in line.insn.operands().iter().enumerate() {
                    let name = if i == 0 && matches!(line.insn.op, Op::IncChk | Op::DecChk) {
                        arg.constant().and_then(|v| u8::try_from(v).ok())
                    } else if let Operand::Variable(n) = *arg {
                        Some(n)
                    } else {
                        None
                    };
                    if let Some(n) = name
                        && n >= GLOBAL
                    {
                        gates.entry(n).or_default().push(Site {
                            routine: body.id,
                            pc: line.insn.pc,
                        });
                    }
                }
            }
            if matches!(line.insn.op, Op::GetParent | Op::Jin)
                && let Some(a) = ancestry(body, line)
            {
                ancestry_reads.push(a);
            }
        }
    }
    let counters = numeric
        .into_iter()
        .map(|variable| {
            let setters: Vec<_> = writes[&variable]
                .iter()
                .map(|&(body, line, term)| setter(body, line, variable, term, &callers, &by_id))
                .collect();
            Counter {
                variable,
                choices: choices(&setters, &by_id),
                setters,
                gates: gates.remove(&variable).unwrap_or_default(),
            }
        })
        .collect();
    Totals {
        word_bits: 16,
        evidence: "candidates",
        counters,
        walks,
        ancestry: ancestry_reads,
    }
}
