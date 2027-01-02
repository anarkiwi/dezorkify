//! Recursive descent from known routines, and a sweep for others.
use crate::{
    Insn, Layout, Operand, Story,
    audit::misread,
    claims::{Contest, Ground, Settled, constants, ground},
    decode::decode_with,
    layout::{Error, ErrorKind, Memory},
    map::Map,
    opcode::flag,
};
use serde::{Serialize, Serializer};
use std::collections::{BTreeMap, BTreeSet};

/// The version of the JSON reports.
pub(crate) const SCHEMA: u32 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Basis {
    /// Reached from a root.
    Decoded,
    /// Found by the sweep, or called by a routine that the sweep found.
    Candidate,
}

#[derive(Debug, Serialize)]
pub struct Disassembly {
    schema: u32,
    pub version: u8,
    pub sha256: String,
    pub initial_pc: u32,
    /// In order of address.
    pub routines: Vec<Routine>,
    pub unresolved: Vec<Unresolved>,
    pub errors: Vec<Failure>,
    pub xrefs: Xrefs,
    #[serde(skip)]
    pub(crate) contests: Vec<Contest>,
    /// Where the bytes start that can hold routines.
    #[serde(skip)]
    pub(crate) start: u32,
}

#[derive(Clone, Debug, Serialize)]
pub struct Routine {
    /// The header. The code at the initial PC needs none (S 5.5), and has one if it is called or named.
    pub address: Option<u32>,
    pub entry: u32,
    pub locals: Vec<u16>,
    pub basis: Basis,
    /// In order of address.
    pub code: Vec<Line>,
    #[serde(skip)]
    pub(crate) ground: Ground,
}

/// An instruction and what it refers to.
#[derive(Clone, Debug, Serialize)]
pub struct Line {
    #[serde(flatten)]
    pub insn: Insn,
    pub text: Option<String>,
    /// The words of the text as the file has them, whether or not they can be read as text.
    pub words: Option<Vec<u16>>,
    pub call: Option<u32>,
    pub successors: Vec<u32>,
}

/// A call or jump through a variable.
#[derive(Debug, Serialize)]
pub struct Unresolved {
    pub pc: u32,
    pub op: &'static str,
}

#[derive(Debug, Serialize)]
pub struct Failure {
    pub pc: u32,
    #[serde(serialize_with = "message")]
    pub error: Error,
}

pub(crate) fn message<S: Serializer>(error: &Error, s: S) -> Result<S::Ok, S::Error> {
    s.collect_str(error)
}

/// The instructions that refer to each address or global variable.
#[derive(Debug, Default, Serialize)]
pub struct Xrefs {
    pub routines: BTreeMap<u32, Vec<u32>>,
    pub strings: BTreeMap<u32, Vec<u32>>,
    pub globals: BTreeMap<u16, Uses>,
}

#[derive(Debug, Default, Serialize)]
pub struct Uses {
    pub read: Vec<u32>,
    pub write: Vec<u32>,
}

/// Disassemble from the initial PC and the routines at the addresses, then sweep the rest.
pub fn disassemble(story: &Story, routines: &[u32], sweep: bool) -> Disassembly {
    disassemble_with(story, routines, sweep, |_, _| ())
}

/// Disassemble, and report the bytes that the sweep has passed and their total.
pub fn disassemble_with(
    story: &Story,
    routines: &[u32],
    sweep: bool,
    progress: impl FnMut(u32, u32),
) -> Disassembly {
    let decoder = Decoder::new(story);
    let map = Map::new(story);
    find(story, &decoder, &map, routines, sweep, progress)
}

pub(crate) fn find(
    story: &Story,
    decoder: &Decoder,
    map: &Map,
    routines: &[u32],
    sweep: bool,
    mut progress: impl FnMut(u32, u32),
) -> Disassembly {
    let layout = story.layout();
    let mut errors = BTreeMap::new();
    let mut decoded = decoder.descend(routines, &mut errors);
    let start = decoded.start(layout);
    let data = map.words(story.memory(), start);
    decoded.head(decoder, &data);
    let mut groups = decoded.groups(Ground::Reached);
    let reached = groups.len();
    ground(&mut groups, &data, layout);
    let mut settled = Settled::default();
    let region = sweep.then(|| Sweep::new(decoder, start, &decoded));
    loop {
        while let Some(region) = &region {
            let found = region.clone().run(&settled, &mut progress);
            groups.truncate(reached);
            groups.extend(found.groups(Ground::Stranded));
            ground(&mut groups, &data, layout);
            if !settled.settle(&groups, story, &decoder.ends) {
                break;
            }
        }
        let mut report = Disassembly {
            schema: SCHEMA,
            version: layout.version,
            sha256: story.sha256(),
            initial_pc: layout.initial_pc,
            routines: Vec::new(),
            unresolved: Vec::new(),
            errors: Vec::new(),
            xrefs: Xrefs::default(),
            contests: settled.contests.clone(),
            start,
        };
        let list = |g: &Group| Routine::new(story, g, &mut errors);
        report.routines = groups.iter().map(list).collect();
        report.routines.sort_by_key(Routine::start);
        report.refer(layout);
        let texts = region
            .as_ref()
            .map(|_| misread(story, &decoder.ends, &report, map.clone()))
            .unwrap_or_default();
        let known = settled.texts.len();
        settled.texts.extend(texts);
        if settled.texts.len() > known {
            continue;
        }
        let failure = |(pc, error)| Failure { pc, error };
        report.errors = errors.into_iter().map(failure).collect();
        return report;
    }
}

impl Routine {
    fn new(story: &Story, group: &Group, errors: &mut BTreeMap<u32, Error>) -> Routine {
        let layout = story.layout();
        let locals = |a| layout.locals(story.memory(), a).ok();
        let reached = group.ground == Ground::Reached;
        let line = |insn: Insn| {
            let at = insn.text.or(insn.string_address(layout));
            let words = at.and_then(|at| story.words(at).ok());
            let text = at.and_then(|at| match story.text(at) {
                Ok((text, _)) => Some(text),
                Err(error) => {
                    if reached {
                        errors.insert(insn.pc, error);
                    }
                    None
                }
            });
            let call = insn.routine_address(layout);
            Line {
                text,
                words,
                call: call.filter(|_| insn.has(flag::R0)),
                successors: insn.successors().collect(),
                insn,
            }
        };
        Routine {
            address: group.address,
            entry: group.entry,
            locals: group.address.and_then(locals).unwrap_or_default(),
            basis: if reached {
                Basis::Decoded
            } else {
                Basis::Candidate
            },
            ground: group.ground,
            code: group.code.iter().copied().map(line).collect(),
        }
    }

    /// The header, or the first instruction when there is none.
    pub(crate) fn start(&self) -> u32 {
        self.address.unwrap_or(self.entry)
    }

    /// The number of bytes of its header and its instructions.
    pub(crate) fn size(&self) -> u32 {
        size(self.address, self.entry, self.code.iter().map(|l| &l.insn))
    }
}

impl Disassembly {
    /// Collect the references of all instructions in order of address.
    fn refer(&mut self, layout: &Layout) {
        let code = self.routines.iter().flat_map(|r| &r.code);
        let mut insns: Vec<Insn> = code.map(|line| line.insn).collect();
        insns.sort_by_key(|i| i.pc);
        let xrefs = &mut self.xrefs;
        for i in insns {
            let first = i.operands().first();
            if i.has(flag::R0 | flag::J) && first.is_some_and(|o| o.constant().is_none()) {
                let (pc, op) = (i.pc, i.op.name());
                self.unresolved.push(Unresolved { pc, op });
            }
            if let Some(to) = i.routine_address(layout) {
                xrefs.routines.entry(to).or_default().push(i.pc);
            }
            if let Some(to) = i.string_address(layout) {
                xrefs.strings.entry(to).or_default().push(i.pc);
            }
            let named = first.and_then(|o| o.constant());
            let values = i.operands().iter().filter_map(|o| match o {
                Operand::Variable(v) => Some(u16::from(*v)),
                _ => None,
            });
            let mut refer = |variable, uses: fn(&mut Uses) -> &mut Vec<u32>| {
                if (16..=255).contains(&variable) {
                    let list = uses(xrefs.globals.entry(variable).or_default());
                    if list.last() != Some(&i.pc) {
                        list.push(i.pc);
                    }
                }
            };
            for variable in values.chain(named.filter(|_| i.has(flag::G))) {
                refer(variable, |uses| &mut uses.read);
            }
            let stored = i.store.map(u16::from);
            for variable in stored.into_iter().chain(named.filter(|_| i.has(flag::P))) {
                refer(variable, |uses| &mut uses.write);
            }
        }
    }
}

/// Decodes at many addresses without reading a text twice.
pub(crate) struct Decoder<'a> {
    memory: Memory<'a>,
    layout: &'a Layout,
    /// The address after a text that starts at each address, or 0 when it does not end.
    pub ends: Vec<u32>,
}

impl<'a> Decoder<'a> {
    pub fn new(story: &'a Story) -> Self {
        let (memory, layout) = (story.memory(), story.layout());
        let mut ends = vec![0; layout.length as usize + 2];
        for at in (0..layout.length).rev() {
            ends[at as usize] = match memory.word(at) {
                Ok(word) if word & retrochipmap::zmachine::TEXT_END != 0 => at + 2,
                _ => ends[at as usize + 2],
            };
        }
        Decoder {
            memory,
            layout,
            ends,
        }
    }

    fn decode(&self, pc: u32) -> Result<Insn, Error> {
        decode_with(self.memory, self.layout, pc, true, |at| {
            let end = self.ends.get(at as usize).copied().unwrap_or(0);
            let missing = ErrorKind::End.at(self.layout.length);
            (end != 0).then_some(end).ok_or(missing)
        })
    }

    /// Follow all paths from the initial PC and the routines at the addresses.
    fn descend(&self, roots: &[u32], errors: &mut BTreeMap<u32, Error>) -> Code {
        let mut code = Code::default();
        let mut routines = roots.to_vec();
        let initial = self.layout.initial_pc;
        let mut paths = Vec::new();
        if self.layout.version == 6 {
            routines.push(initial - 1);
        } else {
            paths.push(initial);
        }
        loop {
            while let Some(pc) = paths.pop() {
                if code.insns.contains_key(&pc) {
                    continue;
                }
                match self.decode(pc) {
                    Ok(insn) => {
                        paths.extend(insn.successors());
                        routines.extend(insn.routine_address(self.layout));
                        code.insns.insert(pc, insn);
                    }
                    Err(error) => {
                        errors.insert(pc, error);
                    }
                }
            }
            let Some(address) = routines.pop() else { break };
            if code.routines.contains_key(&address) {
                continue;
            }
            match self.layout.header(self.memory, address) {
                Ok((entry, _)) => {
                    code.routines.insert(address, entry);
                    paths.push(entry);
                }
                Err(error) => {
                    errors.insert(address, error);
                }
            }
        }
        if !code.routines.values().any(|&entry| entry == initial) {
            code.start = Some(initial);
        }
        code
    }
}

/// Instructions, and the routines that they belong to.
#[derive(Clone, Default)]
struct Code {
    insns: BTreeMap<u32, Insn>,
    /// The entry of each routine by the address of its header.
    routines: BTreeMap<u32, u32>,
    /// An entry without a header.
    start: Option<u32>,
}

fn size<'a>(address: Option<u32>, entry: u32, code: impl Iterator<Item = &'a Insn>) -> u32 {
    let header = address.map_or(0, |address| entry - address);
    header + code.map(|insn| insn.next - insn.pc).sum::<u32>()
}

/// The instructions of a routine.
pub(crate) struct Group {
    pub address: Option<u32>,
    pub entry: u32,
    pub ground: Ground,
    pub code: Vec<Insn>,
}

impl Group {
    /// The number of bytes of its header and its instructions.
    pub fn size(&self) -> u32 {
        size(self.address, self.entry, self.code.iter())
    }
}

impl Code {
    /// Where the bytes start that can hold routines.
    fn start(&self, layout: &Layout) -> u32 {
        let first = self.routines.keys().next().copied();
        first.unwrap_or(u32::MAX).min(layout.high)
    }

    /// The byte before the initial PC is the header of a routine without locals if something names it
    /// as one. `data` has the number of words of data with each value.
    fn head(&mut self, decoder: &Decoder, data: &[u32]) {
        let layout = decoder.layout;
        let Some((pc, address)) = self.start.and_then(|pc| Some((pc, pc.checked_sub(1)?))) else {
            return;
        };
        let header = layout.header(decoder.memory, address);
        let packed = layout.packed_routine(address).filter(|&n| n != 0);
        let named = |n| {
            data[usize::from(n)] != 0 || self.insns.values().flat_map(constants).any(|c| c == n)
        };
        if header == Ok((pc, 0)) && packed.is_some_and(named) {
            self.routines.insert(address, pc);
            self.start = None;
        }
    }

    /// A direct call from a later candidate can name a header hidden in
    /// another candidate's initial locals. Keep the existing body if the
    /// called entry falls through to it without crossing an instruction.
    fn direct_headers(&mut self, decoder: &Decoder) {
        if decoder.layout.version >= 5 {
            return;
        }
        let calls: BTreeSet<_> = self
            .insns
            .values()
            .filter_map(|i| i.routine_address(decoder.layout))
            .collect();
        for &target in &calls {
            let Some((&header, &entry)) = self.routines.range(..=target).next_back() else {
                continue;
            };
            if target >= entry || calls.contains(&header) {
                continue;
            }
            let Ok((start, _)) = decoder.layout.header(decoder.memory, target) else {
                continue;
            };
            let mut pc = start;
            let mut prefix = Vec::new();
            while pc < entry {
                let Ok(insn) = decoder.decode(pc) else { break };
                if !insn.successors().eq([insn.next]) {
                    break;
                }
                prefix.push((pc, insn));
                pc = insn.next;
            }
            if pc == entry {
                self.routines.remove(&header);
                self.routines.insert(target, start);
                self.insns.extend(prefix);
            }
        }
    }

    /// Give each instruction to the routine with the nearest entry before it.
    fn groups(&self, ground: Ground) -> Vec<Group> {
        let headers = self.routines.iter().map(|(&a, &entry)| (entry, Some(a)));
        let mut entries: Vec<_> = headers.chain(self.start.map(|pc| (pc, None))).collect();
        entries.sort_unstable();
        let group = |(entry, address)| Group {
            address,
            entry,
            ground,
            code: Vec::new(),
        };
        let mut groups: Vec<Group> = entries.into_iter().map(group).collect();
        let mut place = 0;
        for (&pc, &insn) in &self.insns {
            while groups.get(place + 1).is_some_and(|g| g.entry <= pc) {
                place += 1;
            }
            groups[place].code.push(insn);
        }
        groups
    }
}

/// No node.
const NONE: u32 = u32::MAX;

/// The instructions at every address of a region, as a graph.
///
/// Nodes are offsets from `base`. A node is dead when a path from it cannot be part of a
/// candidate, and all its predecessors are dead then. Code is only ever added and candidates are
/// tried in order of address, so a dead node stays dead.
#[derive(Clone)]
struct Sweep<'a> {
    decoder: &'a Decoder<'a>,
    base: u32,
    /// The node after each instruction, or 0 when it is dead.
    next: Vec<u32>,
    successors: Vec<[u32; 2]>,
    /// The last edge to each node, and the edge to the same node before each. The edges of node
    /// `n` are `2 * n` and `2 * n + 1`.
    last_edge: Vec<u32>,
    edges: Vec<u32>,
    /// The last walk that came to each node, and the node that it came from.
    walked: Vec<u32>,
    parent: Vec<u32>,
    walk: u32,
    /// The nodes in known routines, and where instructions and headers start.
    covered: Vec<bool>,
    starts: BTreeSet<u32>,
    found: Code,
}

impl<'a> Sweep<'a> {
    fn new(decoder: &'a Decoder<'a>, start: u32, known: &Code) -> Self {
        let base = start.min(decoder.layout.length);
        let size = (decoder.layout.length - base) as usize;
        let mut sweep = Sweep {
            decoder,
            base,
            next: vec![0; size],
            successors: vec![[NONE; 2]; size],
            last_edge: vec![NONE; size],
            edges: vec![NONE; 2 * size],
            walked: vec![0; size],
            parent: vec![0; size],
            walk: 0,
            covered: vec![false; size],
            starts: BTreeSet::new(),
            found: Code::default(),
        };
        for insn in known.insns.values() {
            sweep.cover(insn.pc, insn.next);
        }
        for (&address, &entry) in &known.routines {
            sweep.cover(address, entry);
        }
        for node in 0..size {
            sweep.link(node);
        }
        for node in 0..size {
            if sweep.next[node] == 0 {
                sweep.kill(node as u32);
            }
        }
        sweep
    }

    /// Decode a node, and connect it when its successors are in the region.
    fn link(&mut self, node: usize) {
        let Ok(insn) = self.decoder.decode(self.base + node as u32) else {
            return;
        };
        let size = self.next.len() as u32;
        let mut successors = [NONE; 2];
        for (place, to) in successors.iter_mut().zip(insn.successors()) {
            *place = to.wrapping_sub(self.base);
            if *place >= size {
                return;
            }
        }
        for (edge, to) in (2 * node..).zip(successors) {
            if to != NONE {
                self.edges[edge] = std::mem::replace(&mut self.last_edge[to as usize], edge as u32);
            }
        }
        self.successors[node] = successors;
        self.next[node] = insn.next - self.base;
    }

    /// Mark a node and all from which a path leads to it.
    fn kill(&mut self, node: u32) {
        let mut stack = vec![node];
        while let Some(node) = stack.pop() {
            self.next[node as usize] = 0;
            let mut edge = std::mem::replace(&mut self.last_edge[node as usize], NONE);
            while edge != NONE {
                stack.push(edge / 2);
                edge = self.edges[edge as usize];
            }
        }
    }

    /// Note that the bytes from one address to another are in a known routine.
    fn cover(&mut self, from: u32, to: u32) {
        let node = |a: u32| a.saturating_sub(self.base);
        let (from, to) = (node(from), node(to));
        if from < to {
            self.starts.insert(from);
            self.covered[from as usize..to as usize].fill(true);
        }
    }

    /// Find the candidates outside of the settled texts.
    fn run(mut self, settled: &Settled, mut progress: impl FnMut(u32, u32)) -> Code {
        for (&from, &to) in &settled.texts {
            self.cover(from, to);
        }
        let size = self.next.len() as u32;
        let mut resume = 0;
        let mut calls = Vec::new();
        for address in self.decoder.layout.routines_from(self.base) {
            let node = address - self.base;
            if node >= size {
                break;
            }
            if node < resume {
                continue;
            }
            progress(node, size);
            if let Some(end) = self.accept(node, true, settled, &mut calls) {
                resume = end;
            }
            while let Some(to) = calls.pop() {
                let node = u32::wrapping_sub(to, self.base);
                if node < size {
                    self.accept(node, false, settled, &mut calls);
                }
            }
        }
        progress(size, size);
        self.found.direct_headers(self.decoder);
        self.found
    }

    /// Add the routine with its header at a node when it is a candidate. Return the node after
    /// its last instruction, and add the routines that it calls to `calls`.
    fn accept(
        &mut self,
        header: u32,
        in_order: bool,
        settled: &Settled,
        calls: &mut Vec<u32>,
    ) -> Option<u32> {
        let (decoder, address) = (self.decoder, self.base + header);
        if self.covered[header as usize] || settled.refuted.contains(&address) {
            return None;
        }
        let (entry, locals) = decoder.layout.header(decoder.memory, address).ok()?;
        let nodes = self.reach(header, entry - self.base, in_order)?;
        if in_order {
            let first = decoder.decode(entry).ok()?;
            let undeclared = |v: u8| v < 16 && u32::from(v) > locals;
            if first.store.is_some_and(undeclared)
                || first
                    .operands()
                    .iter()
                    .any(|op| matches!(op,Operand::Variable(v) if undeclared(*v)))
            {
                return None;
            }
        }
        self.found.routines.insert(address, entry);
        let mut end = 0;
        for node in nodes {
            let insn = decoder.decode(self.base + node).ok()?;
            calls.extend(insn.routine_address(decoder.layout));
            end = insn.next - self.base;
            self.found.insns.insert(insn.pc, insn);
        }
        // A branch can skip dead bytes. A header there would split this routine.
        self.cover(address, self.base + end);
        Some(end)
    }

    /// The nodes on all paths from an entry, in order, when they make a routine: they are
    /// between the entry and the next known code, and none overlaps another.
    fn reach(&mut self, header: u32, entry: u32, in_order: bool) -> Option<Vec<u32>> {
        let size = self.next.len() as u32;
        let limit = self.starts.range(header..).next().map_or(size, |&n| n);
        if entry >= limit || self.next[entry as usize] == 0 {
            return None;
        }
        self.walk += 2;
        let mut nodes = vec![entry];
        self.walked[entry as usize] = self.walk;
        let mut done = 0;
        while let Some(&node) = nodes.get(done) {
            done += 1;
            let beyond = |&to: &u32| to != NONE && to >= limit;
            let successors = self.successors[node as usize];
            if self.next[node as usize] > limit || successors.iter().any(beyond) {
                self.kill(node);
                return None;
            }
            for to in successors.into_iter().filter(|&to| to != NONE) {
                if to < entry {
                    // A later header can still have a routine here unless all headers before this
                    // one have been tried.
                    if in_order {
                        self.kill(node);
                    }
                    return None;
                }
                if self.walked[to as usize] != self.walk {
                    self.walked[to as usize] = self.walk;
                    self.parent[to as usize] = node;
                    nodes.push(to);
                }
            }
        }
        nodes.sort_unstable();
        let overlap = |pair: &&[u32]| self.next[pair[0] as usize] > pair[1];
        if let Some(pair) = nodes.windows(2).find(overlap) {
            let fork = self.fork(entry, pair[0], pair[1]);
            self.kill(fork);
            return None;
        }
        Some(nodes)
    }

    /// The last node of the walk from an entry that is on its paths to both nodes.
    fn fork(&mut self, entry: u32, mut a: u32, mut b: u32) -> u32 {
        let mark = self.walk + 1;
        self.walked[a as usize] = mark;
        while a != entry {
            a = self.parent[a as usize];
            self.walked[a as usize] = mark;
        }
        while self.walked[b as usize] != mark {
            b = self.parent[b as usize];
        }
        b
    }
}
