//! All routines of a story, and how values go from one to another.
use super::flow::{Code, Flow, GLOBAL, Origin, Origins, State, follow};
use crate::{Disassembly, Facts, Insn, Known, Op, Story, layout::Memory, opcode::flag};
use rayon::prelude::*;
use std::collections::{BTreeMap, BTreeSet};

/// A routine that the facts say runs can come to.
pub struct Body<'a> {
    /// The header, or the first instruction if there is none.
    pub address: u32,
    pub defaults: &'a [u16],
    pub entry: u32,
    pub code: Code<'a>,
    pub flow: Flow,
}

/// An origin in a routine, which stands by its place among all.
pub type Place = (usize, Origin);

/// A call, or a change of a global.
struct Edge {
    routine: usize,
    values: Vec<Origins>,
}

/// The words of memory that values are followed through.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cells {
    None,
    /// Those that are read and written at known addresses.
    Known,
    /// Also what `push_stack` puts on a stack of the story.
    Stacks,
    /// Also each word of a table that is written with an unknown index.
    All,
}

/// A `push_stack` to tables with known addresses.
struct Push {
    routine: usize,
    values: Origins,
    at: Vec<u16>,
}

/// A `storew` to tables with known addresses.
struct Put {
    routine: usize,
    values: Origins,
    at: Vec<u16>,
    index: Option<Vec<u16>>,
    /// The `loadw` with the same index that gives the value, if it copies a table.
    copies: Option<u32>,
}

pub struct Whole<'a> {
    pub story: &'a Story,
    facts: &'a Facts,
    pub bodies: Vec<Body<'a>>,
    places: BTreeMap<u32, usize>,
    /// The routines that each call through a variable can go to.
    targets: BTreeMap<u32, &'a [u32]>,
    /// The arguments of the calls of each routine.
    callers: BTreeMap<usize, Vec<Edge>>,
    /// What is stored to each global.
    stores: BTreeMap<u8, Vec<Edge>>,
    /// The bases and the indices of each `loadw` for which they are known.
    loads: BTreeMap<u32, (Vec<u16>, Vec<u16>)>,
    puts: Vec<Put>,
    pushes: Vec<Push>,
    /// The addresses of all tables that are read or written.
    starts: BTreeSet<u16>,
    /// Whether words of the file stand by their addresses, as in `State::located`.
    located: bool,
}

impl<'a> Whole<'a> {
    pub fn new(story: &'a Story, found: &'a Disassembly, facts: &'a Facts) -> Whole<'a> {
        let mut whole = Whole::connected(story, found, facts, false);
        whole.tables();
        whole
    }

    /// All routines without words of memory. If they are located, each word of the file that a value
    /// comes from is an `Origin::Cell`.
    pub fn connected(
        story: &'a Story,
        found: &'a Disassembly,
        facts: &'a Facts,
        located: bool,
    ) -> Whole<'a> {
        // Not every instruction has an operation of its own.
        let (mut reached, mut never) = (BTreeSet::new(), BTreeSet::new());
        let mut targets = BTreeMap::new();
        for operation in facts.operations() {
            let of = if operation.never() {
                &mut never
            } else {
                &mut reached
            };
            of.insert(operation.pc);
            if let Some(known) = operation.targets() {
                targets.insert(operation.pc, known);
            }
        }
        let state = if located {
            State::located
        } else {
            State::default
        };
        let body = |routine: &'a crate::Routine| {
            if !facts.routines.contains_key(&routine.address) {
                return None;
            }
            let code: Code = routine
                .code
                .iter()
                .map(|line| (line.insn.pc, &line.insn))
                .collect();
            let runs = |pc: &u32| reached.contains(pc) || !never.contains(pc);
            let code: Code = code.into_iter().filter(|(pc, _)| runs(pc)).collect();
            code.contains_key(&routine.entry).then(|| Body {
                address: routine.address.unwrap_or(routine.entry),
                defaults: &routine.locals,
                entry: routine.entry,
                flow: follow(&code, routine.entry, state(), None),
                code,
            })
        };
        let bodies: Vec<Body> = found.routines.par_iter().filter_map(body).collect();
        let places = bodies
            .iter()
            .enumerate()
            .map(|(n, body)| (body.address, n))
            .collect();
        let mut whole = Whole {
            story,
            facts,
            bodies,
            places,
            targets,
            callers: BTreeMap::new(),
            stores: BTreeMap::new(),
            loads: BTreeMap::new(),
            puts: Vec::new(),
            pushes: Vec::new(),
            starts: BTreeSet::new(),
            located,
        };
        whole.connect();
        whole
    }

    fn connect(&mut self) {
        let (mut callers, mut stores) = (BTreeMap::new(), BTreeMap::new());
        for (routine, body) in self.bodies.iter().enumerate() {
            for (&pc, before) in &body.flow.before {
                let insn = body.code[&pc];
                let (values, after) = before.clone().through(insn);
                for callee in self.callees(insn) {
                    let values = values.clone();
                    let calls: &mut Vec<_> = callers.entry(callee).or_default();
                    calls.push(Edge { routine, values });
                }
                if let Some(global) = written(insn).filter(|&v| v >= GLOBAL) {
                    let values = vec![after.get(global)];
                    let all: &mut Vec<_> = stores.entry(global).or_default();
                    all.push(Edge { routine, values });
                }
            }
        }
        (self.callers, self.stores) = (callers, stores);
    }

    /// Find the words of memory that code reads and writes at known addresses.
    fn tables(&mut self) {
        let (mut loads, mut puts, mut starts) = (BTreeMap::new(), Vec::new(), BTreeSet::new());
        for (routine, body) in self.bodies.iter().enumerate() {
            for &pc in body.flow.before.keys() {
                let op = body.code[&pc].op;
                if !matches!(op, Op::Loadw | Op::Storew) {
                    continue;
                }
                let known = |n: usize| self.numbers(routine, pc, n);
                let Some(at) = known(0) else { continue };
                starts.extend(&at);
                let index = known(1);
                if op == Op::Loadw {
                    loads.extend(index.map(|index| (pc, (at, index))));
                    continue;
                }
                let operands = self.operands(routine, pc);
                let copies = |&origin: &Origin| match origin {
                    Origin::Result(from) if body.code.get(&from)?.op == Op::Loadw => {
                        let same = self.operands(routine, from)[1] == operands[1];
                        same.then_some(from)
                    }
                    _ => None,
                };
                puts.push(Put {
                    copies: operands[2].iter().find_map(copies),
                    values: operands.into_iter().nth(2).unwrap_or_default(),
                    routine,
                    at,
                    index,
                });
            }
        }
        (self.loads, self.puts, self.starts) = (loads, puts, starts);
        self.pushes = self
            .each(Op::PushStack)
            .filter_map(|(routine, pc)| {
                let at = self.numbers(routine, pc, 1)?;
                let values = self.operands(routine, pc).swap_remove(0);
                Some(Push {
                    routine,
                    values,
                    at,
                })
            })
            .collect();
    }

    /// The instructions of a kind that runs come to, with their routines.
    pub fn each(&self, op: Op) -> impl Iterator<Item = (usize, u32)> {
        let all = self.bodies.iter().enumerate();
        all.flat_map(move |(routine, body)| {
            let reached = body.flow.before.keys();
            let of = reached.filter(move |pc| body.code[pc].op == op);
            of.map(move |&pc| (routine, pc))
        })
    }

    /// All that an operand can be, if the facts know it or if it comes from nothing but constants.
    pub fn numbers(&self, routine: usize, pc: u32, operand: usize) -> Option<Vec<u16>> {
        let op = self.bodies[routine].code[&pc].op;
        // The operation of a `storew` starts with the value.
        let place = operand + usize::from(op == Op::Storew);
        let mut facts = self.facts.at(pc);
        let fact = facts.find(|o| o.name().strip_prefix("z.") == Some(op.name()));
        // Resolve guarded indices from their sources. The table can
        // admit more fields than the instruction selects.
        let known = fact
            .filter(|fact| {
                operand != 1 || !matches!(op, Op::Loadw | Op::Storew) || fact.ends().is_empty()
            })
            .and_then(|fact| fact.operands().get(place).copied());
        if let Some(known @ Known::Numbers(_)) = known.map(|value| &value.known) {
            return Some(known.values());
        }
        let ends = self.sources(routine, &self.operands(routine, pc)[operand], |_| false);
        let number = |(_, origin): Place| match origin {
            Origin::Constant(n) => Some(n),
            _ => None,
        };
        ends.into_iter().map(number).collect()
    }

    pub fn memory(&self) -> Memory<'a> {
        self.story.memory()
    }

    /// The routines that a call can go to, as far as they are known.
    pub fn callees(&self, insn: &Insn) -> Vec<usize> {
        let known = match insn.routine_address(self.story.layout()) {
            Some(address) => vec![address],
            None => self
                .targets
                .get(&insn.pc)
                .map_or(Vec::new(), |t| t.to_vec()),
        };
        known
            .iter()
            .filter_map(|a| self.places.get(a).copied())
            .collect()
    }

    /// Whether the facts allow that a `test_attr` gets the number of an attribute.
    pub fn can_test(&self, pc: u32, attribute: u16) -> bool {
        let mut tests = self.facts.at(pc).filter(|o| o.name() == "z.attr");
        tests.all(|test| {
            let number = test.operands().get(1).copied();
            number.is_none_or(|value| value.known.has(attribute))
        })
    }

    pub fn is_routine(&self, address: u32) -> bool {
        self.places.contains_key(&address)
    }

    pub fn operands(&self, routine: usize, pc: u32) -> Vec<Origins> {
        let body = &self.bodies[routine];
        let before = body.flow.before.get(&pc).cloned();
        before.unwrap_or_default().operands(body.code[&pc])
    }

    /// What the facts at instructions assume.
    pub fn assumptions(&self, places: impl IntoIterator<Item = u32>) -> BTreeSet<String> {
        let mut found = BTreeSet::new();
        for operation in places.into_iter().flat_map(|pc| self.facts.at(pc)) {
            found.extend(operation.assumes().iter().cloned());
            let values = operation.operands().into_iter().chain(operation.results());
            let needs = values.filter_map(|value| value.needs.as_deref());
            let needs = needs.chain(operation.needs());
            found.extend(needs.flat_map(|needs| needs.assumptions.iter().cloned()));
        }
        found
    }

    /// The numbers but 0 that a routine can return to a call, if they are all constants. The facts
    /// need not know that this call goes there.
    pub fn constants(&self, address: u32, (caller, pc): (usize, u32)) -> Option<Vec<u16>> {
        let &callee = self.places.get(&address)?;
        let body = &self.bodies[callee];
        let is_local = |place| matches!(place, (n, Origin::Variable(1..GLOBAL)) if n == callee);
        let returns: Origins = body.flow.returns.values().flatten().copied().collect();
        let mut ends = self.sources(callee, &returns, is_local);
        let arguments = self.operands(caller, pc);
        for place in ends
            .extract_if(.., |&place| is_local(place))
            .collect::<Vec<_>>()
        {
            let (_, Origin::Variable(local)) = place else {
                continue;
            };
            match arguments.get(usize::from(local)) {
                Some(given) => ends.extend(self.sources(caller, given, |_| false)),
                None => {
                    let default = body.defaults.get(usize::from(local) - 1)?;
                    ends.insert((callee, Origin::Constant(*default)));
                }
            }
        }
        let number = |(_, origin): Place| match origin {
            Origin::Constant(n) => Some(n),
            _ => None,
        };
        let all: Option<BTreeSet<u16>> = ends.into_iter().map(number).collect();
        Some(all?.into_iter().filter(|&n| n != 0).collect())
    }

    /// The instruction that has a result.
    pub fn insn(&self, (routine, origin): Place) -> Option<&'a Insn> {
        match origin {
            Origin::Result(pc) => self.bodies[routine].code.get(&pc).copied(),
            _ => None,
        }
    }

    /// Follow values back through copies, arguments, results of calls and globals, without regard
    /// to the order of the instructions. Ends at values that `stop` holds for or that come from no
    /// others.
    pub fn sources(
        &self,
        routine: usize,
        origins: &Origins,
        stop: impl FnMut(Place) -> bool,
    ) -> BTreeSet<Place> {
        self.trace(routine, origins, Cells::None, stop)
    }

    /// The same, and also through words of memory.
    pub fn trace(
        &self,
        routine: usize,
        origins: &Origins,
        cells: Cells,
        mut stop: impl FnMut(Place) -> bool,
    ) -> BTreeSet<Place> {
        let mut seen: BTreeSet<Place> = origins.iter().map(|&o| (routine, o)).collect();
        let mut work: Vec<Place> = seen.iter().copied().collect();
        let mut ends = BTreeSet::new();
        while let Some(place) = work.pop() {
            let from = match stop(place) {
                true => Vec::new(),
                false => match self.through(place, cells) {
                    Some(from) => from,
                    None => self.behind(place),
                },
            };
            if from.is_empty() {
                ends.insert(place);
            }
            work.extend(from.into_iter().filter(|&p| seen.insert(p)));
        }
        ends
    }

    /// What a value from memory comes from: the words that a `loadw` reads, or what is put there.
    fn through(&self, (routine, origin): Place, follow: Cells) -> Option<Vec<Place>> {
        if follow == Cells::None {
            return None;
        }
        let cells = |routine: usize, bases: &[u16], index: &[u16]| {
            let cell = |&at: &u16| {
                let words = index
                    .iter()
                    .map(move |&n| at.wrapping_add(n.wrapping_mul(2)));
                words.map(move |at| (routine, Origin::Cell(at.into())))
            };
            bases.iter().flat_map(cell).collect::<Vec<_>>()
        };
        match origin {
            Origin::Result(pc) if follow == Cells::Stacks && self.is(routine, pc, Op::Pull) => {
                let from = self.numbers(routine, pc, 0)?;
                let same = |push: &&Push| push.at.iter().any(|at| from.contains(at));
                let pushes = self.pushes.iter().filter(same);
                let values = |push: &Push| {
                    let routine = push.routine;
                    let values = push.values.iter().map(move |&o| (routine, o));
                    values.collect::<Vec<_>>()
                };
                Some(pushes.flat_map(values).collect())
            }
            Origin::Result(pc) => {
                let (bases, index) = self.loads.get(&pc)?;
                Some(cells(routine, bases, index))
            }
            Origin::Cell(at) => {
                let mut from = Vec::new();
                let word = u16::try_from(at).ok()?;
                let table = self.starts.range(..=word).next_back();
                for put in &self.puts {
                    let index = put.at.iter().find_map(|base| {
                        let index = word.checked_sub(*base).filter(|n| n % 2 == 0)? / 2;
                        let hits = match &put.index {
                            Some(known) => known.contains(&index),
                            None => follow == Cells::All && Some(base) == table,
                        };
                        hits.then_some(index)
                    });
                    let Some(index) = index else { continue };
                    match put.copies.and_then(|pc| self.loads.get(&pc)) {
                        Some((bases, _)) => from.extend(cells(put.routine, bases, &[index])),
                        None => from.extend(put.values.iter().map(|&o| (put.routine, o))),
                    }
                }
                let first = self.memory().word(at).ok();
                from.extend(first.map(|n| (routine, Origin::Constant(n))));
                Some(from)
            }
            _ => None,
        }
    }

    fn is(&self, routine: usize, pc: u32, op: Op) -> bool {
        let insn = self.bodies[routine].code.get(&pc);
        insn.is_some_and(|insn| insn.op == op)
    }

    /// The word that the file has at an address.
    fn word(&self, at: u32, value: u16) -> Origin {
        match self.located {
            true => Origin::Cell(at),
            false => Origin::Constant(value),
        }
    }

    fn behind(&self, place: Place) -> Vec<Place> {
        let (routine, origin) = place;
        let of = |edge: &Edge, n: usize| {
            let values = edge.values.get(n).cloned().unwrap_or_default();
            values
                .into_iter()
                .map(|o| (edge.routine, o))
                .collect::<Vec<_>>()
        };
        match origin {
            Origin::Constant(_) | Origin::Cell(_) => Vec::new(),
            Origin::Variable(global @ GLOBAL..) => {
                let stores = self.stores.get(&global).into_iter().flatten();
                let at = self.story.layout().globals + 2 * u32::from(global - GLOBAL);
                let first = self.memory().word(at).ok();
                let first = first.map(|n| (routine, self.word(at, n)));
                stores.flat_map(|edge| of(edge, 0)).chain(first).collect()
            }
            Origin::Variable(local) => {
                let body = &self.bodies[routine];
                let default = body.defaults.get(usize::from(local) - 1);
                let at = body.address + 2 * u32::from(local) - 1;
                let default = default.map(|&n| (routine, self.word(at, n)));
                let calls = self.callers.get(&routine).into_iter().flatten();
                let given = calls.flat_map(|edge| match of(edge, local.into()) {
                    values if values.is_empty() => Vec::from_iter(default),
                    values => values,
                });
                given.collect()
            }
            Origin::Result(pc) => {
                let Some(insn) = self.bodies[routine].code.get(&pc) else {
                    return Vec::new();
                };
                let returned = |callee: usize| {
                    let returns = self.bodies[callee].flow.returns.values().flatten();
                    returns.map(move |&o| (callee, o))
                };
                self.callees(insn).into_iter().flat_map(returned).collect()
            }
        }
    }
}

/// The variable that an instruction changes, unless another variable has its number.
pub(crate) fn written(insn: &Insn) -> Option<u8> {
    let named = insn.operands().first().filter(|_| insn.has(flag::P));
    let named = named
        .and_then(|o| o.constant())
        .and_then(|n| u8::try_from(n).ok());
    insn.store.or(named)
}

/// Whether an instruction reads a line and splits it into words, and the operand with the table of
/// words.
pub fn parses(insn: &Insn) -> Option<usize> {
    let has = matches!(insn.op, Op::Sread | Op::Aread | Op::Tokenise);
    (has && insn.operands().len() > 1).then_some(1)
}
