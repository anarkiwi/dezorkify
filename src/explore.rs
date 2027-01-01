//! Reaches code that play does not, by changes of the live state.
//!
//! Players first give random lines. For a side of a branch that none took, a turn that comes to the
//! branch runs again. It is traced which cells of memory the test comes from, and one is changed just
//! before the instruction that reads it, until the branch goes the other way. Play goes on from there.
mod descent;
mod joint;
mod plan;
pub(crate) mod saturate;
pub(crate) use plan::References;

use crate::{
    Config, Fault, Input, Insn, Machine, Observer, Op, Operand, Pcs, Program, Snapshot, Stop,
    batch::each, descend::disassemble, machine::Random, program::global,
};
use serde::{Serialize, Serializer};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    ops::Range,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed},
    },
};

/// The cells that a value is traced to.
const CELLS: usize = 6;
/// The turns that are kept for each side.
const WITNESSES: usize = 3;
/// The turns that go on from a change.
const AFTER: usize = 6;
/// The words of a random line, at most.
const WORDS: u16 = 4;
/// The bytes of the header.
const HEADER: u32 = 64;

/// One way that a branch can go.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
pub struct Side {
    pub pc: u32,
    pub taken: bool,
}

/// A change of memory within a turn.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Change {
    /// The inputs that were given before.
    pub turn: usize,
    /// The instructions of the turn that ran before.
    pub step: u64,
    pub address: u32,
    pub old: Vec<u8>,
    pub new: Vec<u8>,
}

/// How to come to a state from the start of the story.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Way {
    /// The seed of random numbers.
    pub seed: u32,
    pub inputs: Vec<Input>,
    /// In order. Without any, a player can go this way. With some, the state may be one that no
    /// player can come to.
    pub changes: Vec<Change>,
}

/// A side that was taken.
#[derive(Clone, Debug, Serialize)]
pub struct Reached {
    #[serde(flatten)]
    pub side: Side,
    pub way: Way,
    /// After the turn that took it.
    #[serde(skip)]
    pub state: Snapshot,
}

/// A rule that the story broke.
#[derive(Clone, Debug, Serialize)]
pub struct Broken {
    #[serde(flatten, serialize_with = "fault")]
    pub fault: Fault,
    pub way: Way,
}

fn fault<S: Serializer>(fault: &Fault, s: S) -> Result<S::Ok, S::Error> {
    #[derive(Serialize)]
    struct Shown {
        pc: u32,
        error: String,
    }
    let (pc, error) = (fault.pc, fault.kind.to_string());
    Shown { pc, error }.serialize(s)
}

/// What an exploration found.
#[derive(Clone, Debug, Serialize)]
pub struct Explored {
    /// In order. Those that play took have a way without changes.
    pub sides: Vec<Reached>,
    /// The other sides of the branches in `sides`, which nothing took.
    pub left: Vec<Side>,
    /// The first for each instruction.
    pub faults: Vec<Broken>,
}

/// How to explore.
pub struct Exploration<'a> {
    /// The first player has its seed, and each other one the next.
    pub config: &'a Config,
    /// The most instructions of each turn.
    pub budget: u64,
    pub players: usize,
    /// The turns of each player.
    pub turns: usize,
    /// How often to look for sides that are left.
    pub rounds: usize,
    /// What each player gives first, a line or the first character for a key.
    pub inputs: &'a [String],
    /// Setting it ends the work soon.
    pub cancel: &'a AtomicBool,
}

/// What a line of inputs means at a stop, if the story waits.
pub(crate) fn answer(program: &Program, stop: Stop, line: &str) -> Option<Input> {
    match stop {
        Stop::Line { .. } => Some(Input::Line(line.into())),
        Stop::Key { .. } => Some(Input::Key(match line.chars().next() {
            Some(c) => program.zscii(c).unwrap_or(b'?'),
            None => 13,
        })),
        _ => None,
    }
}

/// Where a value was read, in the instruction after so many of the turn.
#[derive(Clone)]
struct Cell {
    turn: usize,
    parent: bool,
    step: u64,
    address: u32,
    size: u8,
    value: u16,
    /// Constants that it was compared with.
    hints: Vec<u16>,
}

type Cells = Vec<Cell>;

fn join(into: &mut Cells, more: &[Cell]) {
    for cell in more {
        let same = |c: &Cell| (c.step, c.address) == (cell.step, cell.address);
        if into.len() < CELLS && !into.iter().any(same) {
            into.push(cell.clone());
        }
    }
}

impl Cell {
    /// The values to try, the likeliest first.
    fn candidates(&self) -> Vec<Vec<u8>> {
        let near = |n: u16| [n, n.wrapping_add(1), n.wrapping_sub(1)];
        let mut values: Vec<u16> = self.hints.iter().copied().flat_map(near).collect();
        values.extend([0, 1, 0xffff]);
        values.extend(&near(self.value)[1..]);
        if self.size == 1 {
            values.extend((0..8).map(|bit| self.value ^ 1 << bit));
        }
        let mut kept = Vec::new();
        for value in values {
            let bytes = self.bytes(value);
            if bytes != self.bytes(self.value) && !kept.contains(&bytes) {
                kept.push(bytes);
            }
        }
        kept
    }

    fn bytes(&self, value: u16) -> Vec<u8> {
        value.to_be_bytes()[2 - usize::from(self.size)..].to_vec()
    }
}

/// Where the values of a routine come from.
#[derive(Default)]
struct Shadow {
    locals: Vec<Cells>,
    stack: Vec<Cells>,
    store: Option<u8>,
    /// What the last test came from. It decided what a constant that follows says.
    test: Cells,
}

/// Follow values to a branch condition or a table index.
struct Trace<'a> {
    program: &'a Program,
    goal: u32,
    exact: bool,
    turn: usize,
    words: BTreeMap<u32, Cell>,
    count: u64,
    frames: Vec<Shadow>,
    now: Option<Insn>,
    given: Vec<Cells>,
    read: Option<Cell>,
    found: Cells,
}

/// Whether the first operand names a variable that the instruction reads or writes.
fn names(op: Op) -> bool {
    use Op::*;
    matches!(op, Store | Load | Inc | Dec | IncChk | DecChk | Pull)
}

impl Trace<'_> {
    fn top(&mut self) -> &mut Shadow {
        if self.frames.is_empty() {
            self.frames.push(Shadow::default());
        }
        self.frames.last_mut().expect("a routine runs")
    }

    fn get(&mut self, machine: &Machine, variable: u8, keep: bool) -> Cells {
        let top = self.top();
        match variable {
            0 if keep => top.stack.last().cloned().unwrap_or_default(),
            0 => top.stack.pop().unwrap_or_default(),
            1..16 => {
                let local = top.locals.get(usize::from(variable) - 1);
                local.cloned().unwrap_or_default()
            }
            _ => vec![Cell {
                turn: self.turn,
                parent: false,
                step: self.count,
                address: global(self.program.story().layout(), variable).into(),
                size: 2,
                value: machine.global(variable),
                hints: Vec::new(),
            }],
        }
    }

    fn set(&mut self, variable: u8, cells: Cells) {
        let top = self.top();
        match variable {
            0 => top.stack.push(cells),
            1..16 => {
                let at = usize::from(variable) - 1;
                if top.locals.len() <= at {
                    top.locals.resize(at + 1, Vec::new());
                }
                top.locals[at] = cells;
            }
            _ => {}
        }
    }

    /// What the value of the instruction that just ran comes from.
    fn result(&mut self, op: Op) -> Cells {
        if self.exact {
            return match op {
                Op::Store | Op::Load | Op::Push | Op::Ret => {
                    self.given.last().cloned().unwrap_or_default()
                }
                Op::Loadw | Op::GetProp => self
                    .read
                    .as_ref()
                    .filter(|read| read.size == 2)
                    .and_then(|read| {
                        self.words
                            .get(&read.address)
                            .filter(|cell| cell.value == read.value)
                    })
                    .cloned()
                    .into_iter()
                    .collect(),
                Op::GetParent => self.given[0]
                    .iter()
                    .filter(|cell| !cell.parent)
                    .cloned()
                    .map(|mut cell| {
                        cell.parent = true;
                        cell
                    })
                    .collect(),
                _ => Vec::new(),
            };
        }
        let mut all = Vec::new();
        if matches!(op, Op::Loadb | Op::Loadw | Op::GetProp) {
            join(&mut all, self.read.as_slice());
        }
        self.given.iter().for_each(|cells| join(&mut all, cells));
        match all.is_empty() {
            true => self.top().test.clone(),
            false => all,
        }
    }

    /// Note what the instruction that just ran has stored.
    fn finish(&mut self) {
        let Some(insn) = self.now.take() else { return };
        match (insn.op, insn.operands().first()) {
            (Op::Store, Some(&Operand::Small(name))) => {
                if name == 0 {
                    self.top().stack.pop();
                }
                let cells = self.result(insn.op);
                self.set(name, cells);
            }
            (Op::Pull, Some(&Operand::Small(name))) => {
                let cells = self.top().stack.pop().unwrap_or_default();
                self.set(name, cells);
            }
            (Op::Push, _) => {
                let cells = self.result(insn.op);
                self.set(0, cells);
            }
            _ => {}
        }
        if let Some(store) = insn.store {
            let cells = self.result(insn.op);
            self.set(store, cells);
        }
    }
}

impl Observer for Trace<'_> {
    const STEPS: bool = true;
    const MEMORY: bool = true;
    const FLOW: bool = true;

    fn step(&mut self, machine: &Machine, pc: u32) -> bool {
        self.finish();
        let Some(insn) = self.program.story().decode(pc).ok() else {
            return false;
        };
        if !self.found.is_empty() {
            return false;
        }
        (self.read, self.now) = (None, Some(insn));
        self.given.clear();
        for (place, operand) in insn.operands().iter().enumerate() {
            let cells = match *operand {
                Operand::Variable(name) => self.get(machine, name, false),
                Operand::Small(name)
                    if place == 0 && names(insn.op) && !matches!(insn.op, Op::Store | Op::Pull) =>
                {
                    self.get(machine, name, true)
                }
                _ => Vec::new(),
            };
            self.given.push(cells);
        }
        if self.exact {
            self.count += 1;
            return pc != self.goal;
        }
        if pc == self.goal && insn.op == Op::Loadw {
            self.found = self.given[1].clone();
            return false;
        }
        self.count += 1;
        true
    }

    fn read(&mut self, _: u32, address: u32, size: u8, value: u16) {
        self.read = Some(Cell {
            turn: self.turn,
            parent: false,
            step: self.count.saturating_sub(1),
            address,
            size,
            value,
            hints: Vec::new(),
        });
    }

    fn write(&mut self, _: u32, address: u32, size: u8, _: u16, new: u16) {
        if !self.exact {
            return;
        }
        for at in address.saturating_sub(1)..address + u32::from(size) {
            self.words.remove(&at);
        }
        if size == 2
            && matches!(self.now.map(|i| i.op), Some(Op::Storew | Op::PutProp))
            && let Some([cell]) = self.given.get(2).map(Vec::as_slice)
            && !cell.parent
            && cell.value == new
        {
            self.words.insert(address, cell.clone());
        }
    }

    fn reset(&mut self, _: u32) {
        self.words.clear();
        self.frames.clear();
        self.now = None;
    }

    fn call(&mut self, _: u32, _: u32, arguments: &[u16]) {
        let store = self.now.take().and_then(|insn| insn.store);
        let given = self.given.iter().skip(1).take(arguments.len());
        self.frames.push(Shadow {
            locals: given.cloned().collect(),
            store,
            ..Shadow::default()
        });
    }

    fn leave(&mut self, _: u32, _: u32, _: Option<u16>) {
        let cells = match self.now.take().map(|insn| insn.op) {
            Some(Op::RetPopped) => self.top().stack.pop().unwrap_or_default(),
            Some(op) => self.result(op),
            None => Vec::new(),
        };
        if let Some(store) = self.frames.pop().and_then(|frame| frame.store) {
            self.set(store, cells);
        }
    }

    fn branch(&mut self, pc: u32, _: bool) {
        if self.exact {
            return;
        }
        let Some(insn) = self.now else { return };
        let mut test = Vec::new();
        if insn.op == Op::TestAttr {
            join(&mut test, self.read.as_slice());
        }
        self.given.iter().for_each(|cells| join(&mut test, cells));
        for cell in &mut test {
            let constants = insn.operands().iter().filter_map(|o| o.constant());
            cell.hints.extend(constants);
        }
        if pc == self.goal {
            self.found.clone_from(&test);
        }
        self.top().test = test;
    }
}

/// The branches that were not taken and those that were.
#[derive(Default)]
struct Sides([Pcs; 2]);

struct Calls<'a> {
    sites: Option<&'a Pcs>,
    edges: BTreeSet<(u32, u32)>,
}

impl Observer for Calls<'_> {
    const FLOW: bool = true;

    fn call(&mut self, pc: u32, routine: u32, _: &[u16]) {
        if self.sites.is_some_and(|sites| sites.contains(pc)) {
            self.edges.insert((pc, routine));
        }
    }
}

impl Observer for Sides {
    const FLOW: bool = true;

    fn branch(&mut self, pc: u32, taken: bool) {
        self.0[usize::from(taken)].insert(pc);
    }
}

impl Sides {
    fn iter(&self) -> impl Iterator<Item = Side> {
        let of = |taken| {
            let pcs = self.0[usize::from(taken)].iter();
            pcs.map(move |pc| Side { pc, taken })
        };
        of(false).chain(of(true))
    }
}

/// A turn that can run again: the state before the last input of the way, or the start.
#[derive(Clone)]
struct Turn {
    from: Snapshot,
    way: Way,
}

/// What came of a turn.
struct Done {
    stop: Stop,
    sides: Sides,
    edges: BTreeSet<(u32, u32)>,
    state: Snapshot,
}

/// What a worker found.
#[derive(Default)]
struct Found {
    calls: BTreeMap<(u32, u32), Way>,
    sides: Vec<(Turn, Reached)>,
    fault: Option<Broken>,
}

impl Found {
    fn observe(&mut self, turn: &Turn, done: &Done) {
        for &edge in &done.edges {
            self.calls.entry(edge).or_insert_with(|| turn.way.clone());
        }
    }

    fn add(&mut self, turn: &Turn, done: &Done, new: &mut dyn FnMut(Side) -> bool) {
        self.observe(turn, done);
        for side in done.sides.iter().filter(|&side| new(side)) {
            let (way, state) = (turn.way.clone(), done.state.clone());
            self.sides
                .push((turn.clone(), Reached { side, way, state }));
        }
        if let (Stop::Fault(fault), None) = (done.stop, &self.fault) {
            let way = turn.way.clone();
            self.fault = Some(Broken { fault, way });
        }
    }
}

struct At {
    reader: u32,
    step: u64,
}

impl Observer for At {
    const STEPS: bool = true;

    fn step(&mut self, _: &Machine, pc: u32) -> bool {
        if pc == self.reader {
            return false;
        }
        self.step += 1;
        true
    }
}

struct Explorer<'a> {
    references: Option<&'a References>,
    program: &'a Arc<Program>,
    plan: &'a Exploration<'a>,
    config: Config,
    words: Vec<String>,
    /// Globals that no instruction names as its result.
    fixed: Vec<Range<u32>>,
}

impl Explorer<'_> {
    fn machine(&self) -> Machine {
        Machine::new(self.program.clone(), self.config.clone())
    }

    /// Bring a machine to a turn and through its changes. False if it stops before the last one.
    fn enter<O: Observer>(&self, machine: &mut Machine, turn: &Turn, observer: &mut O) -> bool {
        let mut given = machine.restore(&turn.from);
        if let (Ok(()), Some(input)) = (given, turn.way.inputs.last()) {
            given = machine.give(input);
        }
        if given.is_err() {
            return false;
        }
        Self::apply(machine, observer, &turn.way, turn.way.inputs.len())
    }

    fn apply<O: Observer>(machine: &mut Machine, observer: &mut O, way: &Way, now: usize) -> bool {
        let mut step = 0;
        for change in way.changes.iter().filter(|c| c.turn == now) {
            if machine.run(observer, change.step - step) != Stop::Budget
                || machine.poke(change.address, &change.new).is_err()
            {
                return false;
            }
            step = change.step;
        }
        true
    }

    fn turn(&self, machine: &mut Machine, turn: &Turn) -> Option<Done> {
        let mut sides = (
            Sides::default(),
            Calls {
                sites: self.references.map(|r| &r.sites),
                edges: BTreeSet::new(),
            },
        );
        let ready = self.enter(machine, turn, &mut sides);
        ready.then(|| Done {
            stop: machine.run(&mut sides, self.plan.budget),
            state: machine.snapshot(),
            sides: sides.0,
            edges: sides.1.edges,
        })
    }

    fn trace(&self, machine: &Machine, goal: u32) -> Trace<'_> {
        let shadow = |frame: crate::Frame| Shadow {
            locals: vec![Vec::new(); frame.locals.len()],
            stack: vec![Vec::new(); frame.stack.len()],
            store: frame.store,
            test: Vec::new(),
        };
        Trace {
            exact: false,
            turn: 0,
            words: BTreeMap::new(),
            program: self.program,
            goal,
            count: 0,
            frames: machine.frames().into_iter().map(shadow).collect(),
            now: None,
            given: Vec::new(),
            read: None,
            found: Vec::new(),
        }
    }

    /// Memory sources of the requested operand after the last change in the turn.
    fn cells(&self, machine: &mut Machine, turn: &Turn, goal: u32, directed: bool) -> Cells {
        if machine.restore(&turn.from).is_err() {
            return Vec::new();
        }
        let mut trace = self.trace(machine, goal);
        if self.enter(machine, turn, &mut trace) {
            machine.run(&mut trace, self.plan.budget);
        }
        let now = turn.way.inputs.len();
        let last = turn.way.changes.last().filter(|c| c.turn == now);
        let dynamic = HEADER..self.program.story().layout().static_base;
        trace.found.retain(|cell| {
            last.is_none_or(|last| last.step < cell.step)
                && dynamic.contains(&cell.address)
                && (directed || !self.fixed.iter().any(|f| f.contains(&cell.address)))
        });
        trace.found
    }

    /// The input of a player at a stop, if the story waits: one of the plan, then random ones.
    fn input(&self, stop: Stop, place: usize, random: &mut Random) -> Option<Input> {
        let count = random.draw(WORDS);
        let mut word = || match u16::try_from(self.words.len()) {
            Ok(0) => "",
            count => &self.words[usize::from(random.draw(count.unwrap_or(u16::MAX))) - 1],
        };
        let line = match (self.plan.inputs.get(place), stop) {
            (Some(line), _) => line.clone(),
            (None, Stop::Line { .. }) => (0..count).map(|_| word()).collect::<Vec<_>>().join(" "),
            _ => String::new(),
        };
        match (answer(self.program, stop, &line)?, stop) {
            (Input::Line(line), Stop::Line { room, .. }) => {
                Some(Input::Line(line.chars().take(room.into()).collect()))
            }
            (input, _) => Some(input),
        }
    }

    /// Go on from a state with random lines.
    fn play(
        &self,
        machine: &mut Machine,
        (mut stop, mut from, mut way): (Stop, Snapshot, Way),
        turns: usize,
        found: &mut Found,
        new: &mut dyn FnMut(Side) -> bool,
    ) {
        let mut random = Random::new(way.seed.wrapping_add(from.hash() as u32));
        for _ in 0..turns {
            let Some(input) = self.input(stop, way.inputs.len(), &mut random) else {
                break;
            };
            way.inputs.push(input);
            let turn = Turn { from, way };
            let Some(done) = self.turn(machine, &turn) else {
                break;
            };
            found.add(&turn, &done, new);
            (stop, from, way) = (done.stop, done.state, turn.way);
        }
    }

    /// Play from the start with a seed.
    fn begin(&self, machine: &mut Machine, seed: u32) -> Found {
        let config = Config {
            seed,
            ..self.config.clone()
        };
        let from = Machine::new(self.program.clone(), config).snapshot();
        let way = Way {
            seed,
            ..Way::default()
        };
        let (turn, mut found, mut seen) = (Turn { from, way }, Found::default(), BTreeSet::new());
        let mut new = |side| seen.insert(side);
        if let Some(done) = self.turn(machine, &turn) {
            found.add(&turn, &done, &mut new);
            let state = (done.stop, done.state, turn.way);
            self.play(machine, state, self.plan.turns, &mut found, &mut new);
        }
        found
    }

    fn with_global(&self, turn: &Turn, step: u64, variable: u8, old: u16, value: u16) -> Turn {
        let mut changed = turn.clone();
        changed.way.changes.push(Change {
            turn: turn.way.inputs.len(),
            step,
            address: global(self.program.story().layout(), variable).into(),
            old: old.to_be_bytes().to_vec(),
            new: value.to_be_bytes().to_vec(),
        });
        changed
    }

    fn probe(
        &self,
        machine: &mut Machine,
        turn: &Turn,
        found: &mut Found,
        new: &mut dyn FnMut(Side) -> bool,
    ) {
        let Some(Input::Line(word)) = turn.way.inputs.last() else {
            return;
        };
        let Some(refs) = self.references.filter(|r| r.inputs.contains(word)) else {
            return;
        };
        for (&reader, probe) in &refs.probes {
            let mut at = At { reader, step: 0 };
            if !self.enter(machine, turn, &mut at)
                || machine.run(&mut at, self.plan.budget) != Stop::Observer
            {
                continue;
            }
            let Some(values) = probe.values(machine) else {
                continue;
            };
            let variable = probe.variable;
            let step = at.step;
            let old = machine.global(variable);
            for &value in values.iter().filter(|&&value| value != old) {
                let changed = self.with_global(turn, step, variable, old, value);
                if let Some(done) = self.turn(machine, &changed) {
                    if probe.input_dependent {
                        found.add(&changed, &done, new);
                    } else {
                        found.observe(&changed, &done);
                    }
                }
            }
        }
    }

    /// Search the live inverse image of a property receiver. Only VM calls count.
    fn receiver(&self, machine: &mut Machine, turns: &[Turn], probe: &plan::Receiver) -> Found {
        let mut found = Found::default();
        for turn in turns {
            if self.plan.cancel.load(Relaxed) {
                break;
            }
            let now = turn.way.inputs.len();
            let step = turn
                .way
                .changes
                .last()
                .filter(|c| c.turn == now)
                .map_or(0, |c| c.step);
            let mut at = At {
                reader: probe.reader,
                step,
            };
            if !self.enter(machine, turn, &mut ())
                || machine.run(&mut at, self.plan.budget) != Stop::Observer
            {
                continue;
            }
            let old = machine.global(probe.variable);
            let values: Vec<_> = if probe.parent {
                let table = machine.objects();
                (1..=table.count())
                    .filter(|&child| probe.objects.contains(&table.parent(child)))
                    .collect()
            } else {
                probe.objects.iter().copied().collect()
            };
            let from = machine.snapshot();
            let address = global(self.program.story().layout(), probe.variable).into();
            for value in values {
                if self.plan.cancel.load(Relaxed) {
                    return found;
                }
                if value == old {
                    continue;
                }
                if machine.restore(&from).is_err()
                    || machine.poke(address, &value.to_be_bytes()).is_err()
                {
                    continue;
                }
                let mut calls = Calls {
                    sites: self.references.map(|r| &r.sites),
                    edges: BTreeSet::new(),
                };
                machine.run(&mut calls, self.plan.budget);
                let mut hit = false;
                for edge in calls.edges {
                    hit |= edge.0 == probe.site;
                    found.calls.entry(edge).or_insert_with(|| {
                        self.with_global(turn, at.step, probe.variable, old, value)
                            .way
                    });
                }
                if hit {
                    return found;
                }
            }
        }
        found
    }

    fn redirect(
        &self,
        machine: &mut Machine,
        turn: &Turn,
        side: Side,
        model: Option<&plan::Model>,
    ) -> Option<(Turn, Done)> {
        let cells = self.cells(machine, turn, side.pc, model.is_some());
        let change = |cell: &Cell, new| Change {
            turn: turn.way.inputs.len(),
            step: cell.step,
            address: cell.address,
            old: cell.bytes(cell.value),
            new,
        };
        let mut attempt = |edits: &[Change]| {
            let mut candidate = turn.clone();
            candidate.way.changes.extend_from_slice(edits);
            let done = self.turn(machine, &candidate)?;
            done.sides.0[usize::from(side.taken)]
                .contains(side.pc)
                .then_some((candidate, done))
        };
        if let Some(model) = model {
            let mut changes = Vec::new();
            for (&v, &value) in model {
                let address = u32::from(global(self.program.story().layout(), v));
                let cell = cells.iter().find(|c| c.address == address && c.size == 2)?;
                if cell.value != value {
                    changes.push(change(cell, cell.bytes(value)));
                }
            }
            changes.sort_by_key(|c| c.step);
            if changes.is_empty() {
                return None;
            }
            attempt(&changes)
        } else {
            cells.iter().find_map(|cell| {
                cell.candidates()
                    .into_iter()
                    .find_map(|new| attempt(&[change(cell, new)]))
            })
        }
    }

    /// Change a turn so that it takes a side, and go on from there.
    fn force(
        &self,
        machine: &mut Machine,
        turn: &Turn,
        side: Side,
        known: &BTreeMap<Side, Reached>,
        model: Option<&plan::Model>,
    ) -> Found {
        let mut found = Found::default();
        let reached = self.redirect(machine, turn, side, model);
        if let Some((turn, done)) = reached {
            let mut seen = BTreeSet::new();
            let mut new = |side| !known.contains_key(&side) && seen.insert(side);
            found.add(&turn, &done, &mut new);
            self.probe(machine, &turn, &mut found, &mut new);
            let state = (done.stop, done.state, turn.way);
            self.play(machine, state, AFTER, &mut found, &mut new);
        }
        found
    }
}

/// Look for the sides of branches that a story can take. The result is the same for each number of
/// threads. `step` gets the number of the round, the jobs of it that are done and all of them. None
/// if it was cancelled.
pub fn explore(
    program: &Arc<Program>,
    plan: &Exploration,
    step: impl Fn(usize, usize, usize) + Sync,
) -> Option<Explored> {
    search(program, plan, step, None).map(|(found, _)| found)
}

pub(crate) type Targets = BTreeMap<u32, BTreeMap<u32, Way>>;

pub(crate) fn search(
    program: &Arc<Program>,
    plan: &Exploration,
    step: impl Fn(usize, usize, usize) + Sync,
    references: Option<&References>,
) -> Option<(Explored, Targets)> {
    let sites = references.map(|r| &r.sites);
    let mut targets = Targets::new();
    if let Some(sites) = sites {
        for pc in sites.iter() {
            targets.entry(pc).or_default();
        }
    }
    let story = program.story();
    let written = disassemble(story, &[], true).xrefs.globals;
    let fixed =
        (16..=u8::MAX).filter(|&g| written.get(&g.into()).is_none_or(|u| u.write.is_empty()));
    let words = story.dictionary().unwrap_or_default().into_iter();
    let explorer = Explorer {
        references,
        program,
        plan,
        config: Config {
            text: false,
            ..plan.config.clone()
        },
        words: words.map(|word| word.text).collect(),
        fixed: fixed
            .map(|g| global(story.layout(), g).into())
            .map(|at: u32| at..at + 2)
            .collect(),
    };
    let run = |round, count, job: &(dyn Fn(&mut Machine, usize) -> Found + Sync)| {
        let done = AtomicUsize::new(0);
        let machine = || explorer.machine();
        let found: Vec<Found> = each(count, machine, |machine: &mut Machine, place| {
            let found = match plan.cancel.load(Relaxed) {
                true => Found::default(),
                false => job(machine, place),
            };
            step(round, done.fetch_add(1, Relaxed) + 1, count);
            found
        });
        (!plan.cancel.load(Relaxed)).then_some(found)
    };
    let mut sides = BTreeMap::new();
    let mut turns = HashMap::<Side, Vec<Turn>>::new();
    let mut faults = BTreeMap::new();
    let mut keep = |all: Vec<Found>, targets: &mut Targets, sides: &mut BTreeMap<Side, Reached>| {
        let mut other = Vec::new();
        for found in all {
            for ((pc, target), way) in found.calls {
                let edges = targets.get_mut(&pc).unwrap();
                if edges
                    .get(&target)
                    .is_none_or(|known| known.changes.len() > way.changes.len())
                {
                    edges.insert(target, way);
                }
            }
            for (turn, reached) in found.sides {
                let side = reached.side;
                sides.entry(side).or_insert(reached);
                other.push((side, turn));
            }
            if let Some(broken) = found.fault {
                faults.entry(broken.fault.pc).or_insert(broken);
            }
        }
        other
    };
    let mut retained = Vec::<Turn>::new();
    let search = plan.rounds > 0 && references.is_some_and(|r| !r.sites.is_empty());
    if search {
        retained.push(Turn {
            from: explorer.machine().snapshot(),
            way: Way {
                seed: plan.config.seed.max(1),
                ..Way::default()
            },
        });
    }
    let mut add = |turns: &mut HashMap<Side, Vec<Turn>>, more: Vec<(Side, Turn)>| {
        for (side, turn) in more {
            let turns = turns.entry(side).or_default();
            if turns.len() < WITNESSES {
                if search && retained.last().is_none_or(|last| last.way != turn.way) {
                    retained.push(turn.clone());
                }
                turns.push(turn);
            }
        }
    };
    let seed = |n: usize| plan.config.seed.max(1).wrapping_add(n as u32);
    let found = run(0, plan.players, &|machine, n| {
        explorer.begin(machine, seed(n))
    })?;
    add(&mut turns, keep(found, &mut targets, &mut sides));
    let other = |side: &Side| Side {
        taken: !side.taken,
        ..*side
    };
    let mut tried = HashMap::<Side, usize>::new();
    for round in 1..=plan.rounds {
        if sites.is_some() && targets.values().all(|edges| !edges.is_empty()) {
            break;
        }
        if round == 1
            && let Some(r) = references
            && (!r.inputs.is_empty() || !r.keys.is_empty())
        {
            let mut fresh = Machine::new(
                program.clone(),
                Config {
                    seed: seed(0),
                    ..explorer.config.clone()
                },
            );
            let prompt = fresh.run(&mut (), plan.budget);
            let from = fresh.snapshot();
            let inputs: Vec<_> = match prompt {
                Stop::Line { .. } => r.inputs.iter().cloned().map(Input::Line).collect(),
                Stop::Key { .. } => r
                    .keys
                    .get(&fresh.pc())
                    .into_iter()
                    .flatten()
                    .copied()
                    .map(Input::Key)
                    .collect(),
                _ => Vec::new(),
            };
            let found = run(round, inputs.len(), &|machine, n| {
                let mut found = Found::default();
                let turn = Turn {
                    from: from.clone(),
                    way: Way {
                        seed: seed(0),
                        inputs: vec![inputs[n].clone()],
                        changes: vec![],
                    },
                };
                if let Some(done) = explorer.turn(machine, &turn) {
                    let mut seen = BTreeSet::new();
                    let mut new = |side| seen.insert(side);
                    found.add(&turn, &done, &mut new);
                    explorer.probe(machine, &turn, &mut found, &mut new);
                }
                found
            })?;
            add(&mut turns, keep(found, &mut targets, &mut sides));
            if targets.values().all(|edges| !edges.is_empty()) {
                break;
            }
        }
        let mut work = Vec::new();
        let mut solve = Vec::new();
        let needed = references.map(|r| r.dependencies(&targets, false));
        for side in sides.keys().map(other).filter(|s| !sides.contains_key(s)) {
            let next = tried.entry(side).or_default();
            if let Some(turn) = turns[&other(&side)].get(*next) {
                *next += 1;
                work.push((side, turn, None));
                if let Some(refs) = references
                    && needed.as_ref().is_some_and(|s| s.contains(&side))
                    && let Some(model) = refs.models.get(&side)
                {
                    solve.push((side, turn, Some(model)));
                }
            }
        }
        if work.is_empty() {
            break;
        }
        work.extend(solve);
        let found = run(round, work.len(), &|machine, n| {
            let (side, turn, model) = work[n];
            explorer.force(machine, turn, side, &sides, model)
        })?;
        let more = keep(found, &mut targets, &mut sides);
        add(&mut turns, more);
    }
    if search && let Some(refs) = references {
        let pending: Vec<_> = refs
            .receivers
            .iter()
            .filter(|r| targets[&r.site].is_empty())
            .collect();
        if !pending.is_empty() {
            retained.sort_by_key(|t| (t.way.changes.len(), t.way.inputs.len()));
            let found = run(plan.rounds, pending.len(), &|machine, n| {
                explorer.receiver(machine, &retained, pending[n])
            })?;
            keep(found, &mut targets, &mut sides);
        }
    }
    if search
        && let Some(refs) = references
        && targets.values().any(BTreeMap::is_empty)
    {
        let found = explorer.descend(refs, &mut retained, &targets, &step)?;
        keep(vec![found], &mut targets, &mut sides);
    }
    let left = sides.keys().map(other).filter(|s| !sides.contains_key(s));
    Some((
        Explored {
            left: left.collect(),
            faults: faults.into_values().collect(),
            sides: sides.into_values().collect(),
        },
        targets,
    ))
}
