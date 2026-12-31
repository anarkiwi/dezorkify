//! State dependencies over the original instruction and call graphs.
use super::{Body, Effect, Instruction, Ir, paths::index};
use crate::{Layout, Op, Operand, Target, idioms::flow::GLOBAL};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

#[derive(Debug, Default, Serialize)]
pub struct Dependencies {
    pub table_writes: super::TableWrites,
    pub regions: Vec<Location>,
    pub routines: Vec<Footprint>,
    /// Summary indices in effect_paths.contexts order.
    pub contexts: Vec<usize>,
    pub summaries: Vec<Summary>,
    pub prompts: Vec<Prompt>,
    pub referents: Vec<Referent>,
    pub bindings: BTreeMap<u8, Vec<&'static str>>,
}

#[derive(Debug, Serialize)]
pub struct Location {
    #[serde(flatten)]
    pub region: Region,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bytes: Option<std::ops::Range<u32>>,
    pub writers: Vec<WriteSite>,
    pub closed: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub overlaps: Vec<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub possible_values: Option<Vec<u16>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub absorbing: Option<u16>,
}

#[derive(Clone, Copy, Debug, Serialize)]
pub struct WriteSite {
    pub routine: u32,
    pub pc: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub literal: Option<u16>,
}

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Region {
    Global {
        variable: u8,
    },
    Attribute {
        object: Option<u16>,
        bit: Option<u16>,
    },
    Property {
        object: Option<u16>,
        property: Option<u16>,
    },
    Link {
        object: Option<u16>,
        link: Link,
    },
    Table {
        address: Option<u16>,
        width: u8,
    },
    Memory,
    Rng,
    Clock,
    External,
    Interpreter,
    Unknown,
}

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum Link {
    Parent,
    Sibling,
    Child,
}

#[derive(Debug, Serialize)]
pub struct Footprint {
    pub routine: u32,
    pub accesses: Vec<Access>,
    pub summary: usize,
    pub callees: Vec<u32>,
}

#[derive(Debug, Default, Serialize)]
pub struct Access {
    pub pc: u32,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub reads: Vec<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub object_operand: Option<Operand>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub writes: Vec<usize>,
}

#[derive(Default, Clone, Debug, Serialize, PartialEq, Eq, PartialOrd, Ord)]
pub struct Summary {
    pub may_read: Vec<usize>,
    pub may_write: Vec<usize>,
    pub read_before_write: Vec<usize>,
    pub definite_writes: Vec<usize>,
    pub overwritten_before_read: Vec<usize>,
    pub unknown: bool,
}

#[derive(Debug, Serialize)]
pub struct Prompt {
    pub routine: u32,
    pub input: u32,
    pub at_input: usize,
    pub next_inputs: Vec<u32>,
    pub escapes_frame: bool,
    pub summary: usize,
}

impl Region {
    fn bytes(self, layout: &Layout, ir: &Ir) -> Option<std::ops::Range<u32>> {
        let object = |id: u16| {
            ir.objects
                .get(usize::from(id.checked_sub(1)?))
                .filter(|e| e.object.id == id)
        };
        let (start, width) = match self {
            Self::Global { variable } => (layout.globals + 2 * u32::from(variable - GLOBAL), 2),
            Self::Table {
                address: Some(a),
                width,
            } => (u32::from(a), u32::from(width)),
            Self::Attribute {
                object: Some(o),
                bit: Some(b),
            } => (object(o)?.offset + u32::from(b / 8), 1),
            Self::Link {
                object: Some(o),
                link,
            } => {
                let (flags, width) = if layout.version == 3 { (4, 1) } else { (6, 2) };
                (object(o)?.offset + flags + width * link as u32, width)
            }
            Self::Property {
                object: Some(o),
                property: Some(p),
            } => {
                let field = object(o)?
                    .object
                    .properties
                    .iter()
                    .find(|f| u16::from(f.id) == p)?;
                (field.address, field.data.len() as u32)
            }
            _ => return None,
        };
        (start + width <= 65536).then_some(start..start + width)
    }
}

#[derive(Default)]
struct Regions {
    ids: BTreeMap<Region, usize>,
    keys: Vec<Region>,
}

impl Regions {
    fn id(&mut self, r: Region) -> usize {
        *self.ids.entry(r).or_insert_with(|| {
            self.keys.push(r);
            self.keys.len() - 1
        })
    }

    fn access(&mut self, line: &Instruction, redirects: bool) -> Access {
        use self::Link::*;
        use Op::*;
        use Region::*;
        let ins = &line.insn;
        let args = ins.operands();
        let arg = |n: usize| args.get(n).and_then(|v| v.constant());
        let object = arg(0);
        let mut a = Access {
            pc: ins.pc,
            object_operand: match ins.op {
                GetChild | GetSibling | GetParent | Jin | TestAttr | SetAttr | ClearAttr
                | InsertObj | RemoveObj | GetProp | GetPropAddr | GetNextProp | PutProp
                | PrintObj => args.first().copied(),
                _ => None,
            },
            ..Access::default()
        };

        let both = |a: &mut Access, id| {
            a.reads.push(id);
            a.writes.push(id)
        };
        for &operand in args {
            if let Operand::Variable(variable @ GLOBAL..) = operand {
                a.reads.push(self.id(Global { variable }));
            }
        }
        let variable = |n: Option<u16>| match n {
            Some(0..=15) => None,
            Some(n @ 16..=255) => Some(Global { variable: n as u8 }),
            _ => Some(Memory),
        };
        match ins.op {
            Load | Inc | Dec | IncChk | DecChk => {
                if let Some(r) = variable(object) {
                    a.reads.push(self.id(r))
                }
            }
            GetChild | GetSibling | GetParent | Jin => {
                let link = match ins.op {
                    GetChild => Child,
                    GetSibling => Sibling,
                    _ => Parent,
                };
                a.reads.push(self.id(Link { object, link }));
            }
            TestAttr => a.reads.push(self.id(Attribute {
                object,
                bit: arg(1),
            })),
            GetPropAddr | GetNextProp | GetPropLen | ScanTable | PrintAddr | PrintPaddr
            | PrintObj | PrintTable | PrintForm | ShowStatus => a.reads.push(self.id(Memory)),
            Random => both(&mut a, self.id(Rng)),
            Sread | Aread | ReadChar => {
                both(&mut a, self.id(External));
                both(&mut a, self.id(Clock));
            }
            Save | Restore | SaveUndo | RestoreUndo | Restart | Throw => {
                both(&mut a, self.id(Unknown))
            }
            OutputStream if super::code::interpreter_stream(ins) => {
                both(&mut a, self.id(Interpreter))
            }
            Print | PrintRet | PrintChar | PrintNum | PrintUnicode | NewLine | SetTextStyle
            | SetColour | SetTrueColour | BufferMode | SetCursor | EraseLine | EraseWindow
            | SetWindow | SplitWindow | SetFont | BufferScreen => {
                both(&mut a, self.id(Interpreter))
            }
            Je | Jl | Jg | Jz | Test | And | Or | Not | Store | InsertObj | RemoveObj | SetAttr
            | ClearAttr | Loadb | Loadw | Storeb | Storew | GetProp | PutProp | Add | Sub | Mul
            | Div | Mod | LogShift | ArtShift | Call | CallVs | CallVs2 | CallVn | CallVn2
            | Call1s | Call2s | Call1n | Call2n | Rtrue | Rfalse | Ret | RetPopped | Nop | Pop
            | Push | Pull | CheckArgCount | Quit => {}
            Jump if object.is_some() => {}
            _ => both(&mut a, self.id(Unknown)),
        }
        if redirects
            && matches!(
                ins.op,
                Print
                    | PrintRet
                    | PrintChar
                    | PrintNum
                    | PrintUnicode
                    | NewLine
                    | PrintAddr
                    | PrintPaddr
                    | PrintObj
                    | PrintTable
                    | PrintForm
            )
        {
            both(&mut a, self.id(Memory));
        }
        for effect in &line.effects {
            match effect {
                Effect::Result { variable } if *variable >= GLOBAL => {
                    a.writes.push(self.id(Global {
                        variable: *variable,
                    }))
                }
                Effect::Variable { variable: v, .. } | Effect::Adjust { variable: v, .. } => {
                    if let Some(r) = variable(v.constant()) {
                        a.writes.push(self.id(r))
                    }
                }
                Effect::Attribute { .. } => a.writes.push(self.id(Attribute {
                    object,
                    bit: arg(1),
                })),
                Effect::Property { value, .. } => {
                    let id = self.id(Property {
                        object,
                        property: arg(1),
                    });
                    if value.is_some() {
                        a.writes.push(id)
                    } else {
                        a.reads.push(id)
                    }
                }
                Effect::Move { .. } => {
                    for link in [Parent, Child, Sibling] {
                        both(
                            &mut a,
                            self.id(Link {
                                object: if link == Parent { object } else { None },
                                link,
                            }),
                        );
                    }
                }
                Effect::Table { width, value, .. } => {
                    let address = object.zip(arg(1)).map(|(base, index)| {
                        base.wrapping_add(index.wrapping_mul((*width).into()))
                    });
                    let id = self.id(Table {
                        address,
                        width: *width,
                    });
                    if value.is_some() {
                        a.writes.push(id)
                    } else {
                        a.reads.push(id)
                    }
                }
                Effect::MayClobber if line.call.as_ref().is_none_or(|c| c.callback) => {
                    both(&mut a, self.id(Memory))
                }
                _ => {}
            }
        }
        if line
            .call
            .as_ref()
            .is_some_and(|c| c.target.constant().is_none())
        {
            both(&mut a, self.id(Unknown));
        }
        a
    }
}

// Only exact global destinations participate in overwrite proofs.
#[derive(Default, Clone, PartialEq, Eq)]
struct Proof {
    written: BTreeSet<usize>,
    killed: BTreeSet<usize>,
}

fn input(line: &Instruction) -> bool {
    matches!(line.insn.op, Op::Aread | Op::Sread | Op::ReadChar)
}

fn leaves(line: &Instruction) -> bool {
    line.successors.is_empty()
        || line
            .insn
            .branch
            .is_some_and(|b| matches!(b.to, Target::Return(_)))
}

fn proofs(
    body: &Body,
    access: &[Access],
    regions: &Regions,
    layout: &Layout,
    known: &BTreeMap<u32, Proof>,
) -> Vec<Proof> {
    let mut incoming = vec![vec![]; access.len()];
    for (i, line) in body.instructions.iter().enumerate() {
        for &pc in &line.successors {
            if let Some(next) = index(body, pc) {
                incoming[next].push(i);
            }
        }
    }
    // Least fixed point: a cycle without a store cannot establish a must fact.
    let mut facts = vec![Proof::default(); access.len()];
    let mut work: BTreeSet<_> = (0..access.len()).collect();
    while let Some(i) = work.pop_last() {
        let line = &body.instructions[i];
        let a = &access[i];
        let mut fact = Proof::default();
        let call = line
            .call
            .as_ref()
            .filter(|c| c.target.constant() != Some(0));
        if let Some(c) = call {
            if !c.callback
                && c.target.constant().is_some()
                && let Some([target]) = c.targets.as_deref()
                && let Some(proof) = known.get(target)
            {
                fact = proof.clone();
            }
        } else if !input(line)
            && !a
                .writes
                .iter()
                .any(|&id| regions.keys[id] == Region::Unknown)
        {
            if !leaves(line) {
                for (n, &pc) in line.successors.iter().enumerate() {
                    let Some(j) = index(body, pc) else {
                        fact = Proof::default();
                        break;
                    };
                    if n == 0 {
                        fact = facts[j].clone()
                    } else {
                        fact.written.retain(|id| facts[j].written.contains(id));
                        fact.killed.retain(|id| facts[j].killed.contains(id));
                    }
                }
            }
            for &id in &a.writes {
                if matches!(regions.keys[id], Region::Global { .. }) {
                    fact.written.insert(id);
                    fact.killed.insert(id);
                }
            }
        }
        for &r in &a.reads {
            match regions.keys[r] {
                Region::Global { .. } => {
                    fact.killed.remove(&r);
                }
                Region::Memory | Region::Unknown | Region::Table { address: None, .. } => {
                    fact.killed.clear()
                }
                Region::Table {
                    address: Some(base),
                    width,
                } => {
                    fact.killed.retain(|&id| {
                        let Region::Global { variable } = regions.keys[id] else {
                            return false;
                        };
                        let start = layout.globals + 2 * u32::from(variable - GLOBAL);
                        !(0..width).any(|i| {
                            (start..start + 2).contains(&u32::from(base.wrapping_add(i.into())))
                        })
                    });
                }
                _ => {}
            }
        }
        if fact != facts[i] {
            facts[i] = fact;
            work.extend(&incoming[i]);
        }
    }
    facts
}

#[derive(Default, Clone)]
struct May {
    reads: BTreeSet<usize>,
    writes: BTreeSet<usize>,
}

impl May {
    fn add(&mut self, a: &Access) {
        self.reads.extend(&a.reads);
        self.writes.extend(&a.writes);
    }
    fn include(&mut self, other: &Self) {
        self.reads.extend(&other.reads);
        self.writes.extend(&other.writes);
    }
    fn summary(&self, proof: &Proof, unknown: usize) -> Summary {
        Summary {
            may_read: self.reads.iter().copied().collect(),
            may_write: self.writes.iter().copied().collect(),
            read_before_write: self.reads.difference(&proof.killed).copied().collect(),
            definite_writes: proof.written.iter().copied().collect(),
            overwritten_before_read: proof.killed.iter().copied().collect(),
            unknown: self.reads.contains(&unknown) || self.writes.contains(&unknown),
        }
    }
}

fn reach(ir: &Ir) -> BTreeMap<(u32, u32), BTreeSet<u32>> {
    let paths = &ir.effect_paths;
    let mut edges = BTreeMap::<_, BTreeSet<u32>>::new();
    for ctx in &paths.contexts {
        for s in &ctx.sites {
            let targets = edges.entry((ctx.routine, s.pc)).or_default();
            for &id in &s.callees {
                targets.insert(paths.contexts[id].routine);
            }
            for c in s.property_call.iter().flat_map(|p| &p.candidates) {
                targets.insert(paths.contexts[c.context].routine);
            }
            if s.redispatch {
                targets.extend(ir.dispatch.perform);
            }
        }
    }
    if let Some(id) = ir.dispatch.perform {
        for r in &paths.roots {
            edges
                .entry((id, r.stage))
                .or_default()
                .insert(paths.contexts[r.context].routine);
        }
    }
    for q in &paths.queues {
        for call in &q.invocations {
            for ctx in q.registrations.iter().filter_map(|r| r.context) {
                edges
                    .entry((q.scanner, call.pc))
                    .or_default()
                    .insert(paths.contexts[ctx].routine);
            }
        }
    }
    edges
}

struct Graph<'a> {
    ir: &'a Ir,
    layout: &'a Layout,
    ids: BTreeMap<u32, usize>,
    regions: Regions,
    unknown: usize,
    frames: Vec<Footprint>,
    may: Vec<May>,
    proven: BTreeMap<u32, Proof>,
    edges: BTreeMap<(u32, u32), BTreeSet<u32>>,
}

impl Graph<'_> {
    fn collect(&mut self) {
        let mut clock = BTreeSet::new();
        for q in &self.ir.effect_paths.queues {
            clock.insert((q.scanner, q.countdown));
            clock.insert((q.lookup.routine, q.lookup.write));
            for w in q.registrations.iter().flat_map(|r| &r.writes) {
                clock.insert((w.routine, w.pc));
            }
        }
        let redirects = self
            .ir
            .routines
            .iter()
            .flat_map(|b| &b.instructions)
            .any(|l| {
                l.insn.op == Op::OutputStream
                    && matches!(
                        l.insn.operands().first().and_then(|v| v.constant()),
                        None | Some(3)
                    )
            });
        for body in &self.ir.routines {
            let mut accesses = vec![];
            let mut callees = BTreeSet::new();
            let mut local = May::default();
            for line in &body.instructions {
                let mut a = self.regions.access(line, redirects);
                let key = (body.id, a.pc);
                if clock.contains(&key) {
                    let id = self.regions.id(Region::Clock);
                    a.reads.push(id);
                    a.writes.push(id);
                }
                let missing = line.insn.successors().any(|pc| index(body, pc).is_none());
                if let Some(call) = &line.call {
                    let targets = self.edges.entry(key).or_default();
                    targets.extend(call.targets.iter().flatten());
                    callees.extend(targets.iter().copied());
                    if targets.iter().any(|t| !self.ids.contains_key(t))
                        || (targets.is_empty() && call.target.constant() != Some(0))
                    {
                        a.reads.push(self.unknown);
                        a.writes.push(self.unknown);
                    }
                }
                if missing {
                    a.reads.push(self.unknown);
                    a.writes.push(self.unknown);
                }
                a.reads.sort_unstable();
                a.reads.dedup();
                a.writes.sort_unstable();
                a.writes.dedup();
                local.add(&a);
                accesses.push(a);
            }
            self.may.push(local);
            self.frames.push(Footprint {
                routine: body.id,
                accesses,
                summary: 0,
                callees: callees.into_iter().collect(),
            });
        }
    }

    fn solve(&mut self) {
        let mut callers = vec![vec![]; self.frames.len()];
        for (i, f) in self.frames.iter().enumerate() {
            for c in &f.callees {
                if let Some(&j) = self.ids.get(c) {
                    callers[j].push(i);
                }
            }
        }
        let mut work: VecDeque<_> = (0..callers.len()).collect();
        let mut queued = vec![true; callers.len()];
        while let Some(i) = work.pop_front() {
            queued[i] = false;
            let body = &self.ir.routines[i];
            let entry = index(body, body.entry);
            let facts = proofs(
                body,
                &self.frames[i].accesses,
                &self.regions,
                self.layout,
                &self.proven,
            );
            let proof = entry.map(|e| facts[e].clone()).unwrap_or_default();
            let changed = self.proven.get(&body.id) != Some(&proof);
            self.proven.insert(body.id, proof);
            for &j in &callers[i] {
                let Ok([callee, caller]) = self.may.get_disjoint_mut([i, j]) else {
                    continue;
                };
                let before = caller.reads.len() + caller.writes.len();
                caller.include(callee);
                if !queued[j] && (changed || before != caller.reads.len() + caller.writes.len()) {
                    queued[j] = true;
                    work.push_back(j);
                }
            }
        }
    }

    fn include_site(&self, may: &mut May, frame: usize, at: usize) {
        let f = &self.frames[frame];
        let access = &f.accesses[at];
        may.add(access);
        if let Some(callees) = self.edges.get(&(f.routine, access.pc)) {
            for callee in callees {
                if let Some(&k) = self.ids.get(callee) {
                    may.include(&self.may[k]);
                }
            }
        }
    }

    fn prompt(&self, i: usize, at: usize, summaries: &mut BTreeMap<Summary, usize>) -> Prompt {
        let body = &self.ir.routines[i];
        let line = &body.instructions[at];
        let mut work = line.successors.clone();
        let mut seen = BTreeSet::new();
        let mut next_inputs = vec![];
        let mut escapes_frame = false;
        let mut may = May::default();
        while let Some(pc) = work.pop() {
            if !seen.insert(pc) {
                continue;
            }
            let Some(j) = index(body, pc) else {
                escapes_frame = true;
                continue;
            };
            let l = &body.instructions[j];
            if input(l) {
                next_inputs.push(pc);
                continue;
            }
            self.include_site(&mut may, i, j);
            if leaves(l) && l.insn.op != Op::Quit {
                escapes_frame = true;
            }
            work.extend(&l.successors);
        }
        if escapes_frame {
            may.reads.insert(self.unknown);
            may.writes.insert(self.unknown);
        }
        let facts = proofs(
            body,
            &self.frames[i].accesses,
            &self.regions,
            self.layout,
            &self.proven,
        );
        let proof = index(body, line.insn.next)
            .map(|k| facts[k].clone())
            .unwrap_or_default();
        let n = summaries.len();
        let summary = *summaries
            .entry(may.summary(&proof, self.unknown))
            .or_insert(n);
        // A suspended input also observes the buffers, any timeout callback
        // and the arguments of the next input request.
        self.include_site(&mut may, i, at);
        for &pc in &next_inputs {
            self.include_site(&mut may, i, index(body, pc).unwrap());
        }
        let n = summaries.len();
        let at_input = *summaries
            .entry(may.summary(&Proof::default(), self.unknown))
            .or_insert(n);
        Prompt {
            at_input,
            routine: body.id,
            input: line.insn.pc,
            next_inputs,
            escapes_frame,
            summary,
        }
    }
}

// Enumerate overlaps of known half-open byte intervals. Dynamic operands
// and unbounded memory references remain wildcard regions.
fn writers(ir: &Ir, locations: &mut [Location]) {
    let mut ordered: Vec<_> = locations
        .iter()
        .enumerate()
        .filter_map(|(i, l)| l.bytes.clone().map(|r| (r.start, r.end, i)))
        .collect();
    ordered.sort_unstable();
    for (n, &(_, end, i)) in ordered.iter().enumerate() {
        for &(start, _, j) in &ordered[n + 1..] {
            if start >= end {
                break;
            }
            locations[i].overlaps.push(j);
            locations[j].overlaps.push(i);
        }
    }
    let open = locations.iter().any(|l| {
        !l.writers.is_empty()
            && (matches!(l.region, Region::Unknown | Region::Memory)
                || (matches!(l.region, Region::Table { .. }) && l.bytes.is_none()))
    });
    if open {
        return;
    }
    for i in 0..locations.len() {
        let Region::Global { variable } = locations[i].region else {
            continue;
        };
        if locations[i]
            .overlaps
            .iter()
            .any(|&j| !locations[j].writers.is_empty())
        {
            continue;
        }
        let l = &mut locations[i];
        l.closed = true;
        let Some(g) = ir.globals.get(usize::from(variable - GLOBAL)) else {
            continue;
        };
        let Some(mut values) = l
            .writers
            .iter()
            .map(|s| s.literal)
            .collect::<Option<BTreeSet<_>>>()
        else {
            continue;
        };
        if values.len() == 1 {
            l.absorbing = values.first().copied();
        }
        values.insert(g.initial);
        l.possible_values = Some(values.into_iter().collect());
    }
}

#[derive(Debug, Serialize)]
pub struct Referent {
    pub routine: u32,
    pub object: u16,
    pub variable: u8,
    pub direct: Vec<u32>,
    pub indirect: Vec<u32>,
}

/// Correlate guarded replacements of the two formals that feed verified slots.
fn referents(ir: &Ir) -> Vec<Referent> {
    let Some(d) = ir
        .dispatch
        .candidates
        .iter()
        .find(|d| Some(d.routine) == ir.dispatch.perform)
    else {
        return vec![];
    };
    let Some(body) = ir.routines.iter().find(|b| b.id == d.routine) else {
        return vec![];
    };
    let mut pairs = BTreeMap::<(u16, u8), [Vec<u32>; 2]>::new();
    for (side, slots) in [&d.direct, &d.indirect].into_iter().enumerate() {
        let local = side as u8 + 2;
        let binds = |line: &Instruction| {
            let [dst, Operand::Variable(v)] = line.insn.operands() else {
                return false;
            };
            line.insn.op == Op::Store
                && *v == local
                && slots.iter().any(|&s| dst.constant() == Some(s.into()))
        };
        if !body.instructions.iter().any(binds) {
            continue;
        }
        for line in &body.instructions {
            let [dst, Operand::Variable(variable @ GLOBAL..)] = line.insn.operands() else {
                continue;
            };
            if line.insn.op != Op::Store || dst.constant() != Some(local.into()) {
                continue;
            }
            for guard in line.guards.iter().filter(|g| g.when) {
                let test = &body.instructions[index(body, guard.pc).unwrap()].insn;
                if test.op == Op::Je
                    && test.operands().len() == 2
                    && test.operands().contains(&Operand::Variable(local))
                    && let Some(object) = test.operands().iter().find_map(|o| o.constant())
                {
                    pairs.entry((object, *variable)).or_default()[side].push(line.insn.pc);
                }
            }
        }
    }
    pairs
        .into_iter()
        .filter_map(|((object, variable), [direct, indirect])| {
            (!direct.is_empty() && !indirect.is_empty()).then_some(Referent {
                routine: body.id,
                object,
                variable,
                direct,
                indirect,
            })
        })
        .collect()
}

pub(super) fn build(ir: &Ir, layout: &Layout, facts: &crate::Facts) -> Dependencies {
    let mut regions = Regions::default();
    let unknown = regions.id(Region::Unknown);
    let mut graph = Graph {
        ir,
        layout,
        regions,
        unknown,
        edges: reach(ir),
        frames: vec![],
        may: vec![],
        proven: BTreeMap::new(),
        ids: ir
            .routines
            .iter()
            .enumerate()
            .map(|(i, b)| (b.id, i))
            .collect(),
    };
    graph.collect();
    graph.solve();
    let mut pool = BTreeMap::new();
    let mut prompts = vec![];
    let mut locations: Vec<_> = graph
        .regions
        .keys
        .iter()
        .map(|&region| Location {
            region,
            bytes: region.bytes(layout, ir),
            writers: vec![],
            closed: false,
            overlaps: vec![],
            possible_values: None,
            absorbing: None,
        })
        .collect();
    for (i, body) in ir.routines.iter().enumerate() {
        let n = pool.len();
        graph.frames[i].summary = *pool
            .entry(graph.may[i].summary(&graph.proven[&body.id], unknown))
            .or_insert(n);
        for (at, line) in body.instructions.iter().enumerate() {
            if input(line) {
                prompts.push(graph.prompt(i, at, &mut pool));
            }
            for &id in &graph.frames[i].accesses[at].writes {
                locations[id].writers.push(WriteSite {
                    routine: body.id,
                    pc: line.insn.pc,
                    literal: match line.insn.op {
                        Op::Store => line.insn.operands()[1].constant(),
                        Op::SetAttr => Some(1),
                        Op::ClearAttr => Some(0),
                        Op::Storeb | Op::Storew | Op::PutProp => {
                            line.insn.operands().get(2).and_then(|a| a.constant())
                        }
                        _ => None,
                    },
                });
            }
        }
    }
    let mut summaries = vec![Summary::default(); pool.len()];
    for (s, id) in pool {
        summaries[id] = s;
    }
    let contexts = ir
        .effect_paths
        .contexts
        .iter()
        .map(|c| graph.frames[graph.ids[&c.routine]].summary)
        .collect();
    let mut bindings = BTreeMap::<_, Vec<_>>::new();
    if let Some(d) = ir
        .dispatch
        .candidates
        .iter()
        .find(|d| Some(d.routine) == ir.dispatch.perform)
    {
        for (name, vars) in [
            ("actor", &d.actor),
            ("direct", &d.direct),
            ("indirect", &d.indirect),
            ("action", &d.action),
            ("room", &d.room),
        ] {
            for &v in vars {
                bindings.entry(v).or_default().push(name);
            }
        }
    }
    writers(ir, &mut locations);
    for frame in &mut graph.frames {
        frame
            .accesses
            .retain(|a| !a.reads.is_empty() || !a.writes.is_empty());
    }
    Dependencies {
        table_writes: super::writes::build(ir, layout, facts),
        regions: locations,
        routines: graph.frames,
        contexts,
        summaries,
        prompts,
        bindings,
        referents: referents(ir),
    }
}
