//! Story-managed turn queues. All field offsets and strides are bytes.
use super::{Body, Builder, Guard, Instruction, Producer};
use crate::{Op, Operand};
use serde::Serialize;
use std::collections::BTreeMap;

#[derive(Debug, Serialize)]
pub struct Queue {
    pub base: Operand,
    pub initial_base: Option<u16>,
    pub limit: u16,
    pub stride: u16,
    pub scanner: u32,
    pub start: u32,
    pub advance: u32,
    pub enabled: QueueField,
    pub delay: QueueField,
    pub countdown: u32,
    pub callback_offset: u16,
    pub invocations: Vec<Invocation>,
    pub lookup: Lookup,
    pub registrations: Vec<Registration>,
}

#[derive(Debug, Serialize)]
pub struct QueueField {
    pub offset: u16,
    pub read: u32,
}

#[derive(Debug, Serialize)]
pub struct Invocation {
    pub read: u32,
    pub pc: u32,
    pub guards: Vec<Guard>,
}

#[derive(Debug, Serialize)]
pub struct Lookup {
    pub routine: u32,
    pub read: u32,
    pub write: u32,
    pub parameter: u8,
}

#[derive(Debug, Serialize)]
pub struct Registration {
    pub routine: u32,
    pub pc: u32,
    /// Inner lookup call in a scheduling wrapper.
    pub via: Option<QueueSite>,
    pub packed: Option<u16>,
    pub context: Option<usize>,
    pub writes: Vec<QueueWrite>,
}

#[derive(Debug, Serialize)]
pub struct QueueSite {
    pub routine: u32,
    pub pc: u32,
}

#[derive(Debug, Serialize)]
pub struct QueueWrite {
    pub routine: u32,
    pub pc: u32,
    pub offset: u16,
    pub value: Option<u16>,
}

fn unique<T>(mut xs: impl Iterator<Item = T>) -> Option<T> {
    let x = xs.next()?;
    xs.next().is_none().then_some(x)
}

fn at(body: &Body, pc: u32) -> Option<&Instruction> {
    body.instructions
        .binary_search_by_key(&pc, |i| i.insn.pc)
        .ok()
        .map(|i| &body.instructions[i])
}

fn definition<'a>(body: &'a Body, origins: &[Producer], op: Op) -> Option<&'a Instruction> {
    let [Producer::Result(pc)] = origins else {
        return None;
    };
    at(body, *pc).filter(|i| i.insn.op == op)
}

fn offset(i: &Instruction) -> Option<u16> {
    i.insn.operands().get(1)?.constant()?.checked_mul(2)
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Records {
    base: Operand,
    limit: u16,
    stride: u16,
}

/// A cursor merges the initial address and its own increment. The loop
/// exits at the same base plus the size of the record array.
fn records(body: &Body, read: &Instruction) -> Option<(Records, u32, u32)> {
    let cursor = &read.origins[0];
    let [a, b] = cursor[..] else { return None };
    let (start, step) = unique([(a, b), (b, a)].into_iter().filter_map(|(a, b)| {
        let step = definition(body, &[b], Op::Add)?;
        if step.origins[0] != *cursor {
            return None;
        }
        Some((definition(body, &[a], Op::Add)?, step))
    }))?;
    let stride = step.insn.operands()[1].constant().filter(|s| *s != 0)?;
    let record = unique(read.guards.iter().filter_map(|g| {
        let cmp = at(body, g.pc)?;
        if g.when || cmp.insn.op != Op::Je || cmp.origins.len() != 2 {
            return None;
        }
        let k = cmp.origins.iter().position(|v| v == cursor)?;
        let end = definition(body, &cmp.origins[1 - k], Op::Add)?;
        let [base, size] = end.insn.operands() else {
            return None;
        };
        if !matches!(base, Operand::Variable(16..) | Operand::Large(_))
            || !start.insn.operands().contains(base)
        {
            return None;
        }
        let limit = size.constant()?;
        (limit >= stride).then_some(Records {
            base: *base,
            limit,
            stride,
        })
    }))?;
    Some((record, start.insn.pc, step.insn.pc))
}

fn lookup(
    body: &Body,
    store: &Instruction,
    records_wanted: Records,
    callback: u16,
) -> Option<Lookup> {
    let parameter = parameter(&store.origins[2])? as u8;
    let create = definition(body, &store.origins[0], Op::Add)?;
    if !create.insn.operands().contains(&records_wanted.base) {
        return None;
    }
    let returns = |origins: &[Producer], guard: Option<Guard>| {
        body.instructions.iter().any(|i| {
            i.returns.is_some()
                && i.return_origins == origins
                && guard.is_none_or(|g| i.guards.contains(&g))
        })
    };
    if !returns(&store.origins[0], None) {
        return None;
    }
    let read = unique(body.instructions.iter().filter_map(|cmp| {
        if cmp.insn.op != Op::Je || cmp.origins.len() != 2 {
            return None;
        }
        let k = cmp.origins.iter().position(|o| *o == store.origins[2])?;
        let get = definition(body, &cmp.origins[1 - k], Op::Loadw)?;
        (offset(get)? == callback
            && records(body, get)?.0 == records_wanted
            && returns(
                &get.origins[0],
                Some(Guard {
                    pc: cmp.insn.pc,
                    when: true,
                }),
            ))
        .then_some(get.insn.pc)
    }))?;
    Some(Lookup {
        routine: body.id,
        read,
        write: store.insn.pc,
        parameter,
    })
}

fn guarded_field(body: &Body, guard: &Guard, cursor: &[Producer]) -> Option<QueueField> {
    let test = at(body, guard.pc)?;
    if guard.when || test.insn.op != Op::Jz {
        return None;
    }
    let load = definition(body, &test.origins[0], Op::Loadw)?;
    (load.origins[0] == cursor).then_some(QueueField {
        offset: offset(load)?,
        read: load.insn.pc,
    })
}

fn scan(builder: &Builder, index: &Index, body: &Body, call: &Instruction) -> Option<Queue> {
    let read = definition(body, &call.origins[0], Op::Loadw)?;
    let (layout, start, advance) = records(body, read)?;
    let cursor = &read.origins[0];
    let callback_offset = offset(read)?;
    let fields = || {
        call.guards
            .iter()
            .filter_map(|g| guarded_field(body, g, cursor))
    };
    let (delay, countdown) = unique(body.instructions.iter().filter_map(|store| {
        if store.insn.op != Op::Storew || store.origins[0] != *cursor {
            return None;
        }
        let sub = definition(body, &store.origins[2], Op::Sub)?;
        let field = fields().find(|f| sub.origins[0] == [Producer::Result(f.read)])?;
        let tested = call
            .guards
            .iter()
            .filter_map(|g| at(body, g.pc))
            .any(|test| {
                matches!(test.insn.op, Op::Je | Op::Jl | Op::Jg)
                    && test
                        .origins
                        .iter()
                        .any(|v| v == &sub.origins[0] || v == &store.origins[2])
            });
        (tested && offset(store)? == field.offset).then_some((field, store.insn.pc))
    }))?;
    let enabled = unique(fields().filter(|f| f.offset != delay.offset))?;
    if [enabled.offset, delay.offset, callback_offset]
        .into_iter()
        .any(|n| n.checked_add(2).is_none_or(|end| end > layout.stride))
        || [enabled.offset, delay.offset].contains(&callback_offset)
    {
        return None;
    }
    let lookup = unique(
        index
            .stores
            .get(&callback_offset)?
            .iter()
            .filter_map(|&(b, s)| lookup(b, s, layout, callback_offset)),
    )?;
    let initial_base = match layout.base {
        Operand::Variable(v) => builder
            .globals
            .iter()
            .find(|g| g.variable == v)
            .map(|g| g.initial),
        literal => literal.constant(),
    };
    Some(Queue {
        base: layout.base,
        initial_base,
        limit: layout.limit,
        stride: layout.stride,
        scanner: body.id,
        start,
        advance,
        enabled,
        delay,
        countdown,
        callback_offset,
        invocations: vec![Invocation {
            read: read.insn.pc,
            pc: call.insn.pc,
            guards: call.guards.clone(),
        }],
        lookup,
        registrations: vec![],
    })
}

type Site<'a> = (&'a Body, &'a Instruction);

#[derive(Default)]
struct Index<'a> {
    calls: BTreeMap<u32, Vec<Site<'a>>>,
    stores: BTreeMap<u16, Vec<Site<'a>>>,
    writes: BTreeMap<(u32, u32), Vec<(u16, &'a Instruction)>>,
}

impl<'a> Index<'a> {
    fn writes(
        &self,
        body: &Body,
        call: &Instruction,
    ) -> impl Iterator<Item = (u16, &'a Instruction)> {
        self.writes
            .get(&(body.id, call.insn.pc))
            .into_iter()
            .flatten()
            .copied()
    }
}

fn parameter(origins: &[Producer]) -> Option<usize> {
    match origins {
        [Producer::Variable(n @ 1..=15)] => Some(usize::from(*n)),
        _ => None,
    }
}

impl Queue {
    fn registration(&mut self, index: &Index, (body, call): Site, key: usize, via: Option<Site>) {
        let args = call.insn.operands();
        let packed = args.get(key).and_then(|v| v.constant());
        let mut changes = vec![];
        let mut collect = |b: &Body, i: &Instruction, substitute: bool| {
            for (field, store) in index.writes(b, i) {
                if field != self.enabled.offset && field != self.delay.offset {
                    continue;
                }
                let value = store.insn.operands()[2].constant().or_else(|| {
                    if !substitute {
                        return None;
                    }
                    args.get(parameter(&store.origins[2])?)?.constant()
                });
                changes.push(QueueWrite {
                    routine: b.id,
                    pc: store.insn.pc,
                    offset: field,
                    value,
                });
            }
        };
        if let Some((b, i)) = via {
            collect(b, i, true)
        }
        collect(body, call, false);
        self.registrations.push(Registration {
            routine: body.id,
            pc: call.insn.pc,
            via: via.map(|(b, i)| QueueSite {
                routine: b.id,
                pc: i.insn.pc,
            }),
            packed,
            context: None,
            writes: changes,
        });
    }

    fn callers(&mut self, index: &Index) {
        let arg = usize::from(self.lookup.parameter);
        for &(body, call) in index.calls.get(&self.lookup.routine).into_iter().flatten() {
            let wrapper = call
                .origins
                .get(arg)
                .and_then(|v| parameter(v))
                .filter(|_| {
                    index
                        .writes(body, call)
                        .any(|(field, _)| field == self.delay.offset)
                        && body
                            .instructions
                            .iter()
                            .any(|r| r.return_origins == [Producer::Result(call.insn.pc)])
                });
            if let Some(key) = wrapper
                && let Some(sites) = index.calls.get(&body.id)
            {
                for &site in sites {
                    self.registration(index, site, key, Some((body, call)));
                }
            } else {
                self.registration(index, (body, call), arg, None);
            }
        }
    }
}

pub(super) fn build(builder: &Builder) -> Vec<Queue> {
    let mut index = Index::default();
    let mut scans = vec![];
    for body in &builder.routines {
        for i in &body.instructions {
            if let Some(call) = &i.call
                && !call.callback
            {
                if let Some([target]) = call.targets.as_deref() {
                    index.calls.entry(*target).or_default().push((body, i));
                }
                if call.arguments.is_empty() && call.target.constant().is_none() {
                    scans.push((body, i));
                }
            }
            if i.insn.op == Op::Storew
                && let Some(field) = offset(i)
                && let [Producer::Result(pc)] = i.origins[0][..]
            {
                index.stores.entry(field).or_default().push((body, i));
                index
                    .writes
                    .entry((body.id, pc))
                    .or_default()
                    .push((field, i));
            }
        }
    }
    let mut queues: Vec<Queue> = vec![];
    for (body, i) in scans {
        if let Some(mut q) = scan(builder, &index, body, i) {
            if let Some(existing) = queues.iter_mut().find(|other| {
                other.scanner == q.scanner
                    && other.advance == q.advance
                    && other.lookup.routine == q.lookup.routine
                    && other.callback_offset == q.callback_offset
                    && other.countdown == q.countdown
                    && other.enabled.read == q.enabled.read
            }) {
                existing.invocations.append(&mut q.invocations);
            } else {
                queues.push(q);
            }
        }
    }
    for q in &mut queues {
        q.callers(&index);
    }
    queues
}
