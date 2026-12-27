//! All routines of a story, and how values go from one to another.
use super::flow::{Code, Flow, GLOBAL, Origin, Origins, State, follow};
use crate::{Disassembly, Facts, Insn, Op, Story, layout::Memory, opcode::flag};
use rayon::prelude::*;
use std::collections::{BTreeMap, BTreeSet};

/// A routine that the facts say runs can come to.
pub struct Body<'a> {
    /// The header, or the first instruction if there is none.
    pub address: u32,
    defaults: &'a [u16],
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
}

impl<'a> Whole<'a> {
    pub fn new(story: &'a Story, found: &'a Disassembly, facts: &'a Facts) -> Whole<'a> {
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
        let known: BTreeSet<Option<u32>> = facts.operations().map(|o| o.routine).collect();
        let body = |routine: &'a crate::Routine| {
            let code: Code = routine
                .code
                .iter()
                .map(|line| (line.insn.pc, &line.insn))
                .collect();
            let runs = |pc: &u32| reached.contains(pc) || !never.contains(pc);
            let code: Code = code.into_iter().filter(|(pc, _)| runs(pc)).collect();
            (known.contains(&routine.address) && code.contains_key(&routine.entry)).then(|| Body {
                address: routine.address.unwrap_or(routine.entry),
                defaults: &routine.locals,
                flow: follow(&code, routine.entry, State::default(), None),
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
        mut stop: impl FnMut(Place) -> bool,
    ) -> BTreeSet<Place> {
        let mut seen: BTreeSet<Place> = origins.iter().map(|&o| (routine, o)).collect();
        let mut work: Vec<Place> = seen.iter().copied().collect();
        let mut ends = BTreeSet::new();
        while let Some(place) = work.pop() {
            let from = match stop(place) {
                true => Vec::new(),
                false => self.behind(place),
            };
            if from.is_empty() {
                ends.insert(place);
            }
            work.extend(from.into_iter().filter(|&p| seen.insert(p)));
        }
        ends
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
            Origin::Constant(_) => Vec::new(),
            Origin::Variable(global @ GLOBAL..) => {
                let stores = self.stores.get(&global).into_iter().flatten();
                let at = self.story.layout().globals + 2 * u32::from(global - GLOBAL);
                let first = self.memory().word(at).ok();
                let first = first.map(|n| (routine, Origin::Constant(n)));
                stores.flat_map(|edge| of(edge, 0)).chain(first).collect()
            }
            Origin::Variable(local) => {
                let default = self.bodies[routine].defaults.get(usize::from(local) - 1);
                let default = default.map(|&n| (routine, Origin::Constant(n)));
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
fn written(insn: &Insn) -> Option<u8> {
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
