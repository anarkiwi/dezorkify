//! Candidate roles for calls in an action dispatcher. PC edges in the body
//! distinguish conditional alternatives, early returns and repeated calls.
use super::{Body, Instruction, Producer, Syntax, SyntaxTable};
use crate::{Facts, Op, Operand};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Serialize)]
pub struct Dispatch {
    /// Unique verified dispatcher, when available.
    pub perform: Option<u32>,
    pub candidates: Vec<Dispatcher>,
    /// Role evidence, including ambiguous and unbound sites.
    pub evidence: Vec<Evidence>,
}

#[derive(Debug, Serialize)]
pub struct Evidence {
    pub kind: String,
    pub id: u32,
    pub index: i32,
}

#[derive(Debug, Serialize)]
pub struct Dispatcher {
    pub routine: u32,
    pub action: Vec<u8>,
    pub direct: Vec<u8>,
    pub indirect: Vec<u8>,
    pub actor: Vec<u8>,
    pub room: Vec<u8>,
    pub entry: Continuation,
    pub stages: Vec<Stage>,
}

#[derive(Debug, Serialize)]
pub struct Stage {
    /// Locate the corresponding call, its arguments, guards and continuation.
    pub pc: u32,
    pub sources: Vec<Handler>,
    pub continuation: Continuation,
}

/// Reachable stops before another call executes. Consult the body's
/// branches for the path conditions and values returned at each exit.
#[derive(Debug, Default, Serialize)]
pub struct Continuation {
    pub stages: Vec<u32>,
    pub exits: Vec<u32>,
}

fn follow(by_pc: &BTreeMap<u32, &Instruction>, mut pending: Vec<u32>) -> Continuation {
    let mut seen = BTreeSet::new();
    let mut result = Continuation::default();
    while let Some(pc) = pending.pop() {
        if !seen.insert(pc) {
            continue;
        }
        let Some(ins) = by_pc.get(&pc) else {
            continue;
        };
        if ins.call.as_ref().is_some_and(|call| !call.callback) {
            result.stages.push(pc);
            continue;
        }
        if ins.successors.is_empty()
            || ins
                .insn
                .branch
                .is_some_and(|b| matches!(b.to, crate::Target::Return(_)))
        {
            result.exits.push(pc);
        }
        pending.extend(&ins.successors);
    }
    result
}

#[derive(Debug, Serialize)]
pub struct Handler {
    /// PC reading the target from a property or table.
    pub read: u32,
    /// None for a direct application. Otherwise the one-based argument
    /// through which the potential handler is passed to a helper.
    pub argument: Option<usize>,
    pub phase: Phase,
    pub property: Option<u16>,
    pub receiver: Operand,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Actor,
    Room,
    Preaction,
    Indirect,
    Container,
    Direct,
    Default,
    Unknown,
}

fn matches_table(operand: Operand, table: &SyntaxTable) -> bool {
    match operand {
        Operand::Variable(id) => table.global == Some(id),
        literal => literal.constant().map(u32::from) == Some(table.address),
    }
}

fn variable(op: Operand) -> Option<u8> {
    if let Operand::Variable(v @ 1..) = op {
        Some(v)
    } else {
        None
    }
}

impl Dispatcher {
    fn stages(&mut self, body: &Body, syntax: Option<&Syntax>) {
        let by_pc: BTreeMap<_, _> = body
            .instructions
            .iter()
            .map(|ins| (ins.insn.pc, ins))
            .collect();
        self.entry = follow(&by_pc, vec![body.entry]);
        let results = |ins: &Instruction, i: usize| -> Vec<&Instruction> {
            ins.origins
                .get(i)
                .into_iter()
                .flatten()
                .filter_map(|origin| match origin {
                    Producer::Result(pc) => by_pc.get(pc).copied(),
                    _ => None,
                })
                .collect()
        };
        let mut properties = BTreeSet::new();
        let mut parents = BTreeSet::new();
        for ins in &body.instructions {
            if let (Op::GetProp, [obj, prop]) = (ins.insn.op, ins.insn.operands())
                && let Some(id) = prop.constant()
            {
                if let Some(v @ 16..) = variable(*obj) {
                    properties.insert((v, id));
                }
                for loc in results(ins, 0) {
                    if loc.insn.op == Op::GetParent
                        && let Some(v @ 16..) = variable(loc.insn.operands()[0])
                    {
                        parents.insert((v, id));
                    }
                }
            }
        }
        self.actor
            .extend(properties.intersection(&parents).map(|&(v, _)| v));
        self.actor.sort_unstable();
        self.actor.dedup();
        for ins in &body.instructions {
            let Some(call) = &ins.call else { continue };
            if call.callback {
                continue;
            }
            let mut sources = Vec::new();
            for i in 0..ins.origins.len() {
                for read in results(ins, i) {
                    let [receiver, key] = read.insn.operands() else {
                        continue;
                    };
                    let phase = match read.insn.op {
                        Op::Loadw
                            if syntax.is_some_and(|s| matches_table(*receiver, &s.actions)) =>
                        {
                            Phase::Default
                        }
                        Op::Loadw
                            if syntax.is_some_and(|s| matches_table(*receiver, &s.preactions)) =>
                        {
                            Phase::Preaction
                        }
                        Op::GetProp => {
                            let parent = results(read, 0);
                            let base = if let [loc] = parent.as_slice()
                                && loc.insn.op == Op::GetParent
                            {
                                Some(loc.insn.operands()[0])
                            } else {
                                None
                            };
                            let v = variable(base.unwrap_or(*receiver));
                            match v {
                                Some(n) if self.actor.contains(&n) => {
                                    if base.is_some() {
                                        Phase::Room
                                    } else {
                                        Phase::Actor
                                    }
                                }
                                Some(n) if base.is_none() && self.room.contains(&n) => Phase::Room,
                                Some(n) if n == 2 || self.direct.contains(&n) => {
                                    if base.is_some() {
                                        Phase::Container
                                    } else {
                                        Phase::Direct
                                    }
                                }
                                Some(n)
                                    if base.is_none() && (n == 3 || self.indirect.contains(&n)) =>
                                {
                                    Phase::Indirect
                                }
                                _ => Phase::Unknown,
                            }
                        }
                        _ => continue,
                    };
                    sources.push(Handler {
                        read: read.insn.pc,
                        argument: (i != 0).then_some(i),
                        phase,
                        property: if read.insn.op == Op::GetProp {
                            key.constant()
                        } else {
                            None
                        },
                        receiver: *receiver,
                    });
                }
            }
            self.stages.push(Stage {
                pc: ins.insn.pc,
                sources,
                continuation: follow(&by_pc, ins.successors.clone()),
            });
        }
    }
}

pub(super) fn build(
    routines: &[Body],
    facts: &Facts,
    syntax: Option<&Syntax>,
    perform: Option<u32>,
) -> Dispatch {
    let evidence: Vec<_> = facts
        .types
        .iter()
        .filter(|(kind, ..)| kind.starts_with("dispatch-"))
        .map(|(kind, id, index, _)| Evidence {
            kind: kind.clone(),
            id: *id,
            index: *index,
        })
        .collect();
    let mut addresses = BTreeSet::new();
    for row in &evidence {
        if matches!(
            row.kind.as_str(),
            "dispatch-routine-global" | "dispatch-routine-table"
        ) && syntax
            .is_none_or(|s| s.actions.key() == (row.kind == "dispatch-routine-global", row.id))
        {
            addresses.insert(row.index as u32);
        }
    }
    let mut candidates = Vec::new();
    for body in routines.iter().filter(|body| addresses.contains(&body.id)) {
        let slots = |kind: &str| {
            evidence
                .iter()
                .filter(|r| r.kind == kind && r.id == body.id)
                .map(|r| r.index as u8)
                .collect()
        };
        let action: Vec<_> = evidence
            .iter()
            .filter(|r| r.kind == "dispatch-routine" && r.index as u32 == body.id)
            .map(|r| r.id as u8)
            .collect();
        let roles = |kind: &str| {
            evidence
                .iter()
                .filter(|r| r.kind == kind && action.contains(&(r.id as u8)))
                .map(|r| r.index as u8)
                .collect()
        };
        let mut dispatcher = Dispatcher {
            routine: body.id,
            actor: roles("dispatch-actor"),
            room: roles("dispatch-room"),
            action,
            direct: slots("dispatch-direct-slot"),
            indirect: slots("dispatch-indirect-slot"),
            entry: Continuation::default(),
            stages: Vec::new(),
        };
        dispatcher.actor.extend(slots("dispatch-actor-slot"));
        dispatcher.stages(body, syntax);
        candidates.push(dispatcher);
    }
    // A history slot can prevent global renaming even when the scoped
    // binding and both handler tables identify a dispatcher.
    let perform = perform.or_else(|| {
        let [candidate] = candidates.as_slice() else {
            return None;
        };
        let ([a], [d], [i]) = (
            candidate.action.as_slice(),
            candidate.direct.as_slice(),
            candidate.indirect.as_slice(),
        ) else {
            return None;
        };
        let has = |phase| {
            candidate
                .stages
                .iter()
                .flat_map(|s| &s.sources)
                .any(|s| s.phase == phase && s.argument.is_none())
        };
        (a != d
            && a != i
            && d != i
            && has(Phase::Default)
            && has(Phase::Preaction)
            && has(Phase::Direct)
            && has(Phase::Indirect))
        .then_some(candidate.routine)
    });
    Dispatch {
        perform,
        candidates,
        evidence,
    }
}
