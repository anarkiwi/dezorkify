//! Derive VM input and state probes from reaching definitions of unresolved calls.
mod solve;
use super::{Side, Targets};
use crate::{Insn, Op, Operand, Pcs, Story, idioms::flow::predicate};
use serde::Deserialize;
pub(super) use solve::Model;
use std::{
    collections::{BTreeMap, BTreeSet},
    error::Error,
    io::Read,
};

/// An outcome of a branch that every path from the entry of its routine to an instruction has.
/// `when` is of the predicate, also where the branch jumps on false.
#[derive(Clone, Copy, Deserialize)]
struct Guard {
    pc: u32,
    when: bool,
}

/// Where an operand can come from within its routine. A call or an indirect write between the two
/// can change a variable. No origins at all is unknown.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Producer {
    Constant(u16),
    Variable(u8),
    Result(u32),
    Cell(u32),
}

#[derive(Deserialize)]
struct Ir {
    story: Identity,
    routines: Vec<Routine>,
}
#[derive(Deserialize)]
struct Identity {
    sha256: String,
}
#[derive(Deserialize)]
struct Routine {
    id: u32,
    instructions: Vec<Node>,
}
#[derive(Deserialize)]
struct Node {
    pc: u32,
    #[serde(default)]
    origins: Vec<Vec<Producer>>,
    #[serde(default)]
    guards: Vec<Guard>,
    call: Option<Call>,
}
#[derive(Deserialize)]
struct Call {
    targets: StaticTargets,
}
#[derive(Deserialize)]
#[serde(untagged)]
enum StaticTargets {
    Known(Vec<u32>),
    Open(()),
}

impl Node {
    fn origin(&self, n: usize) -> Option<Producer> {
        let [origin] = self.origins.get(n)?.as_slice() else {
            return None;
        };
        Some(*origin)
    }
    fn result(&self, n: usize) -> Option<u32> {
        match self.origin(n)? {
            Producer::Result(pc) => Some(pc),
            _ => None,
        }
    }
}

pub(super) struct Probe {
    pub(super) variable: u8,
    pub(super) input_dependent: bool,
    selector: Operand,
    cases: BTreeMap<u16, BTreeSet<u16>>,
}
impl Probe {
    pub(super) fn values(&self, machine: &crate::Machine) -> Option<&BTreeSet<u16>> {
        let key = match self.selector {
            Operand::Variable(v) => machine.peek_variable(v),
            _ => self.selector.constant(),
        }?;
        self.cases.get(&key)
    }
}

#[derive(Default, serde::Serialize)]
struct PropertyScan {
    short: usize,
    null: usize,
    outside_story: usize,
    unknown_routine: usize,
    accepted: usize,
}

pub(super) struct Relation {
    pub(super) history: bool,
    pub(super) reader: Insn,
    pub(super) load: Option<Insn>,
    pub(super) fields: Vec<(u16, u8)>,
}

pub(super) struct Receiver {
    pub(super) site: u32,
    pub(super) reader: u32,
    pub(super) variable: u8,
    pub(super) parent: bool,
    pub(super) objects: BTreeSet<u16>,
}

#[derive(Default)]
pub(crate) struct References {
    pub(super) updates: BTreeMap<u32, Vec<(u16, u8)>>,
    pub(super) selectors: BTreeMap<u32, u8>,
    pub(super) records: BTreeMap<u32, Vec<(u8, u16)>>,
    pub(super) readers: BTreeMap<u32, Insn>,
    pub(super) calls: BTreeMap<u32, (u32, Vec<Side>)>,
    pub(super) callers: BTreeMap<u32, Vec<u32>>,
    pub(super) tested_calls: BTreeMap<u32, u32>,
    pub(super) returns: BTreeMap<(u32, bool), Vec<Vec<Side>>>,
    pub(super) tables: BTreeMap<u32, (Insn, BTreeSet<u32>)>,
    pub(super) models: BTreeMap<Side, solve::Model>,
    pub(super) sites: Pcs,
    pub(super) keys: BTreeMap<u32, BTreeSet<u8>>,
    pub(super) inputs: BTreeSet<String>,
    pub(super) probes: BTreeMap<u32, Probe>,
    pub(super) relations: BTreeMap<u32, Relation>,
    pub(super) routines: BTreeSet<u32>,
    pub(super) receivers: Vec<Receiver>,
    property_scans: BTreeMap<u32, PropertyScan>,
    candidates: BTreeMap<u32, BTreeSet<u32>>,
}

struct Slice<'a> {
    code: BTreeMap<u32, (&'a Node, Insn)>,
    routines: BTreeSet<u32>,
}

impl Slice<'_> {
    fn guard(&self, g: Guard, reader: u32, size: u16) -> Option<bool> {
        let (node, insn) = self.code.get(&g.pc)?;
        let values: Vec<_> = node
            .origins
            .iter()
            .enumerate()
            .map(|(n, _)| match node.origin(n)? {
                Producer::Constant(c) => Some(c),
                Producer::Result(pc) => {
                    let (len, op) = self.code.get(&pc)?;
                    (op.op == Op::GetPropLen && len.result(0) == Some(reader)).then_some(size)
                }
                _ => None,
            })
            .collect();
        predicate(insn.op, &values).map(|p| p == g.when)
    }

    /// Global reads supplying the receiver, before a local copy or a parent lookup.
    fn sources(&self, read: Insn, owner: u32) -> Vec<(u32, u8, bool)> {
        let Operand::Variable(v) = read.operands()[0] else {
            return vec![];
        };
        if v >= 16 {
            return vec![(read.pc, v, false)];
        }
        let mut sources = Vec::new();
        for origin in self.code[&read.pc].0.origins.first().into_iter().flatten() {
            match *origin {
                Producer::Result(pc) => {
                    if let Some((_, i)) = self.code.get(&pc)
                        && i.op == Op::GetParent
                        && let [Operand::Variable(g @ 16..)] = i.operands()
                    {
                        sources.push((pc, *g, true));
                    }
                }
                Producer::Variable(g @ 16..) if owner < read.pc => {
                    for (&pc, (_, i)) in self.code.range(owner..read.pc) {
                        if (i.op == Op::Store
                            && i.operands() == [Operand::Small(v), Operand::Variable(g)])
                            || (v == 0
                                && i.op == Op::Push
                                && i.operands() == [Operand::Variable(g)])
                        {
                            sources.push((pc, g, false));
                        }
                    }
                }
                _ => {}
            }
        }
        sources
    }

    fn property(&self, pc: u32) -> Option<(Insn, Option<Insn>)> {
        let (site, call) = self.code.get(&pc)?;
        let source = site.result(call.routine_place()?)?;
        let (load, insn) = self.code.get(&source)?;
        match insn.op {
            Op::GetProp => Some((*insn, None)),
            Op::Loadw => {
                let (_, address) = self.code.get(&load.result(0)?)?;
                (address.op == Op::GetPropAddr).then_some((*address, Some(*insn)))
            }
            _ => None,
        }
    }
}

impl References {
    /// Reach the guards of the outstanding calls through their possible callers.
    pub(super) fn dependencies(&self, observed: &Targets, all: bool) -> BTreeSet<Side> {
        let mut new = BTreeMap::<u32, Vec<u32>>::new();
        for (&pc, edges) in observed {
            for &target in edges.keys() {
                new.entry(target).or_default().push(pc);
            }
        }
        let mut pending: Vec<_> = self
            .sites
            .iter()
            .filter(|pc| all || observed.get(pc).is_none_or(BTreeMap::is_empty))
            .collect();
        let mut visited = BTreeSet::new();
        let mut result = BTreeSet::new();
        while let Some(pc) = pending.pop() {
            if !visited.insert(pc) {
                continue;
            }
            let (owner, guards) = &self.calls[&pc];
            result.extend(guards);
            for map in [&self.callers, &new] {
                pending.extend(map.get(owner).into_iter().flatten());
            }
        }
        result
    }

    pub(crate) fn report(&self, found: &super::Explored, targets: &Targets) -> serde_json::Value {
        let paths = self.dependencies(targets, true);
        let reached = found
            .sides
            .iter()
            .filter(|s| paths.contains(&s.side))
            .count();
        let total = self.candidates.values().map(BTreeSet::len).sum::<usize>();
        let hits = self
            .candidates
            .iter()
            .map(|(p, cs)| cs.iter().filter(|t| targets[p].contains_key(t)).count())
            .sum::<usize>();
        serde_json::json!({
            "total":targets.len(),"covered":targets.values().filter(|v|!v.is_empty()).count(),
            "sites":targets,"candidates":self.candidates,"property_scans":self.property_scans,
            "candidate_edges":{"total":total,"covered":hits},
            "guard_sides":{"total":paths.len(),"covered":reached},
            "resolution":"open"
        })
    }

    pub(crate) fn read(
        story: &Story,
        source: impl Read,
        solve: bool,
    ) -> Result<Self, Box<dyn Error>> {
        let ir: Ir = serde_json::from_reader(source)?;
        if ir.story.sha256 != story.sha256() {
            return Err("IR belongs to a different story".into());
        }
        let mut refs = Self::default();
        let mut slice = Slice {
            code: BTreeMap::new(),
            routines: BTreeSet::new(),
        };
        for routine in &ir.routines {
            slice.routines.insert(routine.id);
            for node in &routine.instructions {
                let insn = story.decode(node.pc)?;
                if let Some(call) = &node.call {
                    if insn.routine_place().is_none() {
                        return Err(format!("invalid call PC {}", node.pc).into());
                    }
                    match &call.targets {
                        StaticTargets::Open(_) => refs.sites.insert(node.pc),
                        StaticTargets::Known(targets) => {
                            for &target in targets {
                                refs.callers.entry(target).or_default().push(node.pc);
                            }
                        }
                    }
                }
                slice.code.insert(node.pc, (node, insn));
            }
        }
        for (node, insn) in slice.code.values() {
            if node.call.is_some()
                && let Some(reader) = insn.routine_place().and_then(|n| node.result(n))
                && let Some((_, load)) = slice.code.get(&reader)
            {
                refs.readers.insert(reader, *load);
            }
            if insn.op != Op::Je {
                continue;
            }
            for n in 0..insn.operands().len() {
                if let Some(reader) = node.result(n)
                    && slice
                        .code
                        .get(&reader)
                        .is_some_and(|(_, i)| i.op == Op::ReadChar)
                {
                    let operands = insn.operands();
                    let compared = if n == 0 {
                        &operands[1..]
                    } else {
                        &operands[..1]
                    };
                    let keys = compared
                        .iter()
                        .filter_map(|op| u8::try_from(op.constant()?).ok())
                        .filter(|&k| k != 0);
                    refs.keys.entry(reader).or_default().extend(keys);
                }
            }
        }
        for routine in &ir.routines {
            for node in &routine.instructions {
                let op = slice.code[&node.pc].1;
                if op.op == Op::Jz
                    && let Some(call) = node.result(0)
                    && slice.code.get(&call).is_some_and(|(n, _)| n.call.is_some())
                {
                    refs.tested_calls.insert(node.pc, call);
                }
                let result = match op.op {
                    Op::Rfalse => Some(false),
                    Op::Rtrue | Op::PrintRet => Some(true),
                    Op::Ret => op.operands()[0].constant().map(|x| x != 0),
                    _ => op.branch.and_then(|b| match b.to {
                        crate::Target::Return(v) => Some(v),
                        _ => None,
                    }),
                };
                if node.call.is_none() && result.is_none() {
                    continue;
                }
                let mut guards = Vec::new();
                for g in &node.guards {
                    let b = slice
                        .code
                        .get(&g.pc)
                        .and_then(|(_, i)| i.branch)
                        .ok_or("invalid guard PC")?;
                    guards.push(Side {
                        pc: g.pc,
                        taken: b.when == g.when,
                    });
                }
                if let Some(value) = result {
                    if op.branch.is_some() {
                        guards.push(Side {
                            pc: node.pc,
                            taken: true,
                        });
                    }
                    if !guards.is_empty() {
                        refs.returns
                            .entry((routine.id, value))
                            .or_default()
                            .push(guards);
                    }
                    continue;
                }
                refs.calls.insert(node.pc, (routine.id, guards));
                if let Some(Call {
                    targets: StaticTargets::Known(targets),
                }) = &node.call
                    && let Some(source) = slice.code[&node.pc]
                        .1
                        .routine_place()
                        .and_then(|n| node.result(n))
                    && let Some((_, load)) = slice.code.get(&source)
                    && load.op == Op::Loadw
                    && load.operands()[1].constant().is_none()
                {
                    refs.tables
                        .insert(node.pc, (*load, targets.iter().copied().collect()));
                }
            }
        }
        for routine in &ir.routines {
            for node in &routine.instructions {
                if let Some(load) = refs.readers.get(&node.pc)
                    && load.op == Op::Loadw
                    && let [Operand::Variable(v), offset] = load.operands()
                    && *v != 0
                    && let Some(index) = offset.constant()
                {
                    for b in &routine.instructions {
                        if slice.code[&b.pc].1.branch.is_some() {
                            refs.records.entry(b.pc).or_default().push((*v, index));
                        }
                    }
                }
            }
        }
        for (node, insn) in slice.code.values() {
            if insn.op != Op::PutProp {
                continue;
            }
            if let (Some(id), Some(key)) =
                (insn.operands()[0].constant(), insn.operands()[1].constant())
            {
                for (&pc, (_, guards)) in &refs.calls {
                    if let Some(reader) = slice.code[&pc]
                        .0
                        .result(0)
                        .and_then(|p| refs.readers.get(&p))
                        && reader.op == Op::GetProp
                        && reader.operands()[1].constant() == Some(key)
                    {
                        for p in guards.iter().map(|g| g.pc).chain([reader.pc]) {
                            refs.updates.entry(p).or_default().push((id, key as u8));
                        }
                    }
                }
            }
            for guard in &node.guards {
                if let Some((test, i)) = slice.code.get(&guard.pc)
                    && i.op == Op::Je
                {
                    for (n, o) in i.operands().iter().enumerate() {
                        if let Operand::Variable(v) = o
                            && test.result(n).is_some_and(|p| {
                                slice.code.get(&p).is_some_and(|(_, i)| i.op == Op::Loadw)
                            })
                        {
                            refs.selectors.insert(i.pc, *v);
                        }
                    }
                }
            }
        }
        if solve {
            refs.models = solve::models(&slice, &refs.dependencies(&Targets::new(), true))?;
        }
        refs.probes(story, &slice)?;
        refs.routines = slice.routines;
        Ok(refs)
    }

    fn probes(&mut self, story: &Story, slice: &Slice) -> Result<(), crate::Error> {
        let objects = story.objects()?;
        let words = story.dictionary()?;
        let mut keys = BTreeMap::<u8, BTreeSet<&str>>::new();
        let mut literals = BTreeMap::new();
        for w in &words {
            literals.insert(w.address, w.text.as_str());
            for &byte in &w.data {
                keys.entry(byte).or_default().insert(w.text.as_str());
            }
        }
        for pc in self.sites.iter() {
            let (site, call) = slice.code[&pc];
            if let Some((_, load)) = call
                .routine_place()
                .and_then(|n| site.result(n))
                .and_then(|p| slice.code.get(&p))
                && load.op == Op::Loadw
                && let [Some(base), Some(index)] = [0, 1].map(|i| load.operands()[i].constant())
                && let Ok(packed) = story
                    .memory()
                    .word(u32::from(base.wrapping_add(index.wrapping_mul(2))))
                && packed != 0
            {
                let addr = story.layout().routine(packed);
                if slice.routines.contains(&addr) {
                    self.candidates.entry(pc).or_default().insert(addr);
                }
            }
            let Some((read, load)) = slice.property(pc) else {
                continue;
            };
            let [receiver, key] = read.operands() else {
                continue;
            };
            let guards = &slice.code[&pc].0.guards;
            let required: BTreeSet<_> = guards
                .iter()
                .filter(|g| g.when)
                .filter_map(|g| slice.code.get(&g.pc))
                .filter(|(_, i)| i.op == Op::Je)
                .flat_map(|(_, i)| i.operands())
                .filter_map(|op| op.constant())
                .filter_map(|k| literals.get(&u32::from(k)).copied())
                .collect();
            let mut fields = Vec::new();
            let index = load.map_or(Some(0), |i| i.operands()[1].constant());
            let scan = self.property_scans.entry(pc).or_default();
            let mut receivers = BTreeSet::new();
            for object in &objects {
                for field in &object.properties {
                    if key.constant().is_some_and(|id| id != u16::from(field.id))
                        || guards.iter().any(|g| {
                            slice.guard(*g, read.pc, field.data.len() as u16) == Some(false)
                        })
                    {
                        continue;
                    }
                    if field.data.len() / 2 <= usize::from(index.unwrap_or(0)) {
                        scan.short += 1;
                        continue;
                    }
                    fields.push((object.id, field.id));
                    let mut valid = false;
                    for (n, &word) in field.data.as_chunks::<2>().0.iter().enumerate() {
                        if index.is_some_and(|k| usize::from(k) != n) {
                            continue;
                        }
                        let packed = u16::from_be_bytes(word);
                        let target = story.layout().routine(packed);
                        if packed == 0 {
                            scan.null += 1;
                        } else if target >= story.layout().length {
                            scan.outside_story += 1;
                        } else if !slice.routines.contains(&target) {
                            scan.unknown_routine += 1;
                        } else {
                            scan.accepted += 1;
                            self.candidates.entry(pc).or_default().insert(target);
                            valid = true;
                        }
                    }
                    if !valid || index.is_none() {
                        continue;
                    }
                    if key.constant().is_some() {
                        receivers.insert(object.id);
                    }
                    let Operand::Variable(variable @ 16..) = receiver else {
                        continue;
                    };
                    let options = if key.constant().is_some() {
                        Some(&required)
                    } else {
                        keys.get(&field.id)
                    };
                    if let Some(words) = options {
                        self.inputs.extend(words.iter().map(|s| s.to_string()));
                    }
                    self.probes
                        .entry(read.pc)
                        .or_insert_with(|| Probe {
                            variable: *variable,
                            input_dependent: key.constant().is_none() || !required.is_empty(),
                            selector: *key,
                            cases: BTreeMap::new(),
                        })
                        .cases
                        .entry(u16::from(field.id))
                        .or_default()
                        .insert(object.id);
                }
            }
            if !fields.is_empty() {
                self.relations.insert(
                    pc,
                    Relation {
                        history: slice.code[&read.pc]
                            .0
                            .origins
                            .iter()
                            .flatten()
                            .any(|origin| {
                                let Producer::Result(pc) = origin else {
                                    return false;
                                };
                                slice
                                    .code
                                    .get(pc)
                                    .is_some_and(|(_, i)| matches!(i.op, Op::Loadw | Op::GetProp))
                            }),
                        reader: read,
                        load,
                        fields,
                    },
                );
            }
            if !receivers.is_empty() {
                for (reader, variable, parent) in slice.sources(read, self.calls[&pc].0) {
                    self.receivers.push(Receiver {
                        site: pc,
                        reader,
                        variable,
                        parent,
                        objects: receivers.clone(),
                    });
                }
            }
        }
        Ok(())
    }
}
