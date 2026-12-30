//! Shared command paths and evidence for the story's clock.
use super::{
    Body, Guard, Instruction, Ir, Producer, Queue, Registration,
    paths::{index, relevant},
};
use crate::{Op, Target};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Serialize)]
pub struct Outcomes {
    pub alternatives: Vec<CommandChoice>,
    pub receiver_roots: Vec<usize>,
    pub frames: Vec<OutcomeFrame>,
    pub clocks: Vec<QueueClock>,
    pub unknown: Vec<&'static str>,
}

#[derive(Debug, Serialize)]
pub struct CommandChoice {
    pub syntax: usize,
    pub action: u16,
    pub roots: Vec<usize>,
}

/// Local control graph. At a call, resume only on a normal return.
#[derive(Debug, Serialize)]
pub struct OutcomeFrame {
    pub routine: u32,
    pub first: Option<Target>,
    pub events: Vec<OutcomeEvent>,
}

#[derive(Debug, Serialize)]
pub struct OutcomeEvent {
    pub pc: u32,
    pub kind: EventKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next: Option<Target>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch: Option<OutcomeBranch>,
}

#[derive(Debug, Serialize, PartialEq, Copy, Clone)]
#[serde(rename_all = "snake_case")]
pub enum EventKind {
    Input,
    Stop,
    Stage,
    Dispatch,
    Scan,
    Call,
    Effect,
    Test,
    Exit,
    StateTransfer,
}

#[derive(Debug, Serialize)]
pub struct OutcomeBranch {
    /// Call producing the tested word of a zero test, when known.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub zero_test_of: Option<u32>,
    pub when_true: Option<Target>,
    pub when_false: Option<Target>,
}

#[derive(Debug, Serialize)]
pub struct QueueClock {
    pub queue: usize,
    pub subtract_per_countdown: Option<u16>,
    pub changes: Vec<ClockChange>,
}

#[derive(Debug, Serialize)]
pub struct ClockChange {
    pub registration: usize,
    pub write: usize,
    pub kind: ClockOperation,
    pub from_callback: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub call_guards: Vec<Guard>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub via_guards: Vec<Guard>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub guards: Vec<Guard>,
    pub values: Vec<ClockValue>,
}

#[derive(Debug, Serialize, PartialEq, Copy, Clone)]
#[serde(rename_all = "snake_case")]
pub enum ClockOperation {
    Enable,
    Disable,
    SetEnabled,
    Schedule,
    ClearDelay,
    SetDelay,
}

#[derive(Debug, Serialize)]
pub struct ClockValue {
    pub routine: u32,
    pub pc: u32,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub guards: Vec<Guard>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub edge: Option<[u32; 2]>,
    pub range: Option<[u16; 2]>,
    pub random: Option<u32>,
}

fn at(body: &Body, pc: u32) -> Option<&Instruction> {
    index(body, pc).map(|i| &body.instructions[i])
}

fn event(
    line: &Instruction,
    dispatcher: bool,
    perform: Option<u32>,
    scanners: &BTreeSet<u32>,
) -> Option<EventKind> {
    use EventKind::*;
    match line.insn.op {
        Op::Aread | Op::Sread | Op::ReadChar => Some(Input),
        Op::Quit => Some(Stop),
        Op::Restart | Op::Throw | Op::Save | Op::Restore | Op::SaveUndo | Op::RestoreUndo => {
            Some(StateTransfer)
        }
        _ if let Some(call) = &line.call => {
            let target = match call.targets.as_deref() {
                Some([id]) if !call.callback => Some(*id),
                _ => None,
            };
            Some(if target.is_some() && target == perform {
                Dispatch
            } else if target.is_some_and(|id| scanners.contains(&id)) {
                Scan
            } else if dispatcher && !call.callback {
                Stage
            } else {
                Call
            })
        }
        _ if line.insn.branch.is_some() => Some(Test),
        _ if line.successors.is_empty() => Some(Exit),
        _ if relevant(line) || line.insn.op == Op::Random => Some(Effect),
        _ => None,
    }
}

fn frame(
    body: &Body,
    perform: Option<u32>,
    scanners: &BTreeSet<u32>,
    contexts: &BTreeSet<u32>,
) -> Option<OutcomeFrame> {
    let dispatcher = Some(body.id) == perform;
    let markers: BTreeMap<_, _> = body
        .instructions
        .iter()
        .filter_map(|line| Some((line.insn.pc, event(line, dispatcher, perform, scanners)?)))
        .collect();
    if !dispatcher
        && !contexts.contains(&body.id)
        && !scanners.contains(&body.id)
        && !markers.values().any(|kind| {
            matches!(
                kind,
                EventKind::Input
                    | EventKind::Dispatch
                    | EventKind::Scan
                    | EventKind::Stop
                    | EventKind::StateTransfer
            )
        })
    {
        return None;
    }
    // Only contract straight continuations. An instruction-only cycle has no next event.
    let follow = |mut pc| {
        let mut seen = BTreeSet::new();
        while !markers.contains_key(&pc) {
            if !seen.insert(pc) {
                return None;
            }
            let [next] = at(body, pc)?.successors[..] else {
                return None;
            };
            pc = next;
        }
        Some(Target::Address(pc))
    };
    let first = follow(body.entry);
    let mut events = vec![];
    for (&pc, kind) in &markers {
        let line = at(body, pc)?;
        let mut next = None;
        let branch = if let Some(b) = line.insn.branch {
            let zero_test_of = if line.insn.op == Op::Jz
                && let [Producer::Result(call)] = line.origins[0][..]
                && line.join.is_empty()
                && at(body, call).is_some_and(|i| i.call.is_some() && i.insn.next == pc)
            {
                Some(call)
            } else {
                None
            };
            let taken = match b.to {
                Target::Address(addr) => follow(addr),
                ret => Some(ret),
            };
            let pass = follow(line.insn.next);
            Some(OutcomeBranch {
                zero_test_of,
                when_true: if b.when { taken } else { pass },
                when_false: if b.when { pass } else { taken },
            })
        } else {
            if let [to] = line.successors[..] {
                next = follow(to)
            }
            None
        };
        events.push(OutcomeEvent {
            pc,
            kind: *kind,
            next,
            branch,
        });
    }
    Some(OutcomeFrame {
        routine: body.id,
        first,
        events,
    })
}

fn values(body: &Body, line: &Instruction, k: usize) -> Vec<ClockValue> {
    let value = |origin, guards, edge| {
        let mut random = None;
        let range = match origin {
            Some(Producer::Constant(v)) => Some([v, v]),
            Some(Producer::Result(pc))
                if let Some(read) = at(body, pc)
                    && read.insn.op == Op::Random =>
            {
                random = Some(pc);
                read.insn.operands()[0]
                    .constant()
                    .map(|n| if n as i16 > 0 { [1, n] } else { [0, 0] })
            }
            _ => None,
        };
        ClockValue {
            routine: body.id,
            pc: line.insn.pc,
            guards,
            edge,
            range,
            random,
        }
    };
    if !line.origin_paths.is_empty() {
        return line
            .origin_paths
            .iter()
            .map(|p| value(p.origins[k], p.guards.clone(), Some([p.incoming, p.join])))
            .collect();
    }
    let origin = if let [one] = line.origins[k][..] {
        Some(one)
    } else {
        None
    };
    vec![value(origin, vec![], None)]
}

type Bodies<'a> = BTreeMap<u32, &'a Body>;

fn assignment(
    bodies: &Bodies,
    r: &Registration,
    routine: u32,
    store: &Instruction,
) -> Vec<ClockValue> {
    if r.via.as_ref().is_some_and(|via| via.routine == routine)
        && let [Producer::Variable(arg @ 1..=15)] = store.origins[2][..]
        && let Some(caller) = bodies.get(&r.routine)
        && let Some(call) = at(caller, r.pc)
        && usize::from(arg) < call.origins.len()
    {
        return values(caller, call, usize::from(arg));
    }
    values(bodies[&routine], store, 2)
}

fn clock(ir: &Ir, bodies: &Bodies, queue: usize, q: &Queue) -> QueueClock {
    let scanner = bodies[&q.scanner];
    let subtract_per_countdown = at(scanner, q.countdown).and_then(|line| {
        let [Producer::Result(pc)] = line.origins[2][..] else {
            return None;
        };
        at(scanner, pc)?.insn.operands()[1].constant()
    });
    let mut changes = vec![];
    for (registration, r) in q.registrations.iter().enumerate() {
        let from_callback = r
            .context
            .is_some_and(|c| ir.effect_paths.contexts[c].routine == r.routine);
        for (write, w) in r.writes.iter().enumerate() {
            let store = at(bodies[&w.routine], w.pc).unwrap();
            use ClockOperation::*;
            let kind = match (w.offset == q.enabled.offset, w.value) {
                (true, Some(0)) => Disable,
                (true, Some(_)) => Enable,
                (true, None) => SetEnabled,
                (false, Some(0)) => ClearDelay,
                (false, Some(_)) => Schedule,
                (false, None) => SetDelay,
            };
            changes.push(ClockChange {
                registration,
                write,
                kind,
                from_callback,
                call_guards: at(bodies[&r.routine], r.pc).unwrap().guards.clone(),
                via_guards: r
                    .via
                    .as_ref()
                    .map(|v| at(bodies[&v.routine], v.pc).unwrap().guards.clone())
                    .unwrap_or_default(),
                guards: store.guards.clone(),
                values: assignment(bodies, r, w.routine, store),
            });
        }
    }
    QueueClock {
        queue,
        subtract_per_countdown,
        changes,
    }
}

pub(super) fn build(ir: &Ir) -> Outcomes {
    let paths = &ir.effect_paths;
    let mut by_action = BTreeMap::<_, Vec<usize>>::new();
    let mut receiver_roots = Vec::new();
    for (i, r) in paths.roots.iter().enumerate() {
        match r.action {
            Some(a) => by_action.entry(a).or_default().push(i),
            None => receiver_roots.push(i),
        }
    }
    let alternatives = ir
        .syntax
        .iter()
        .flat_map(|s| &s.alternatives)
        .enumerate()
        .map(|(syntax, row)| CommandChoice {
            syntax,
            action: row.action,
            roots: by_action.get(&row.action).cloned().unwrap_or_default(),
        })
        .collect();
    let bodies = ir.routines.iter().map(|b| (b.id, b)).collect();
    let scanners = paths.queues.iter().map(|q| q.scanner).collect();
    let contexts = paths.contexts.iter().map(|c| c.routine).collect();
    let frames = ir
        .routines
        .iter()
        .filter_map(|body| frame(body, ir.dispatch.perform, &scanners, &contexts))
        .collect();
    let clocks = paths
        .queues
        .iter()
        .enumerate()
        .map(|(i, q)| clock(ir, &bodies, i, q))
        .collect();
    let mut unknown = vec![
        "parser_acceptance",
        "dynamic_targets",
        "ticks_per_action",
        "callback_order",
        "prompt_to_prompt",
    ];
    if ir.syntax.is_none() {
        unknown.push("syntax")
    }
    if ir.dispatch.perform.is_none() {
        unknown.push("dispatcher")
    }
    Outcomes {
        alternatives,
        receiver_roots,
        frames,
        clocks,
        unknown,
    }
}
