//! Which words the facts show to be used as packed addresses.
use super::{Aim, Open};
use crate::{
    Disassembly, Facts, Known, Object, Op, Operand, Operation, Story,
    idioms::{
        flow::{GLOBAL, Origin, Origins},
        whole::{Place, Whole},
    },
    layout::HEADER,
    opcode::flag,
};
use std::collections::{BTreeMap, BTreeSet};

/// The words that become labels with the addresses that they stand for, and the instructions of
/// which it is not known where all of their addresses come from.
#[derive(Default)]
pub struct Shown {
    pub sites: BTreeMap<u32, u32>,
    pub open: Vec<Open>,
}

/// The calls and prints of a packed address in a variable, by the addresses of the instructions.
pub fn indirect(found: &Disassembly) -> BTreeMap<u32, &'static str> {
    let code = found.routines.iter().flat_map(|r| &r.code);
    let open = code.filter(|line| {
        let first = line.insn.operands().first();
        line.insn.has(flag::R0 | flag::Z) && matches!(first, Some(Operand::Variable(_)))
    });
    open.map(|line| (line.insn.pc, line.insn.op.name()))
        .collect()
}

/// Where a value comes from, in a routine.
type Value = (usize, Origins);

struct Search<'a> {
    whole: Whole<'a>,
    facts: &'a Facts,
    story: &'a Story,
    objects: Vec<Object>,
    /// The end of what does not move.
    first: u32,
    /// What is stored to each word below that at known addresses.
    stores: BTreeMap<u32, Vec<Value>>,
    /// The same for each number of a property.
    puts: BTreeMap<u16, Vec<Value>>,
    /// The bytes that something reads by themselves, and the words that something reads.
    bytes: BTreeSet<u32>,
    words: BTreeSet<u32>,
}

/// Find the words whose values go to calls and prints of packed addresses. `aim` gives the address
/// that a packed one stands for, if a routine or a text starts there.
pub fn find(
    story: &Story,
    found: &Disassembly,
    facts: &Facts,
    first: u32,
    aim: impl Fn(Aim, u16) -> Option<u32>,
) -> Shown {
    let mut search = Search {
        whole: Whole::connected(story, found, facts, true),
        facts,
        story,
        objects: story.objects().unwrap_or_default(),
        first,
        stores: BTreeMap::new(),
        puts: BTreeMap::new(),
        bytes: BTreeSet::new(),
        words: BTreeSet::new(),
    };
    search.accesses();
    let mut shown = Shown::default();
    let sinks = indirect(found);
    for (routine, body) in search.whole.bodies.iter().enumerate() {
        for &pc in body.flow.before.keys() {
            if let Some(&op) = sinks.get(&pc) {
                let from = search.follow(routine, pc, &aim, &mut shown.sites);
                if !from.is_empty() {
                    let from = from.into_iter().collect();
                    shown.open.push(Open { pc, op, from });
                }
            }
        }
    }
    shown.open.sort_by_key(|open| open.pc);
    shown
}

impl<'a> Search<'a> {
    /// The operations of a kind of an instruction that runs come to.
    fn operations(&self, pc: u32, name: &'static str) -> impl Iterator<Item = Operation<'a>> {
        let all = self.facts.at(pc);
        all.filter(move |o| o.name() == name && !o.never())
    }

    /// Collect what is read and written at known addresses.
    fn accesses(&mut self) {
        for (op, name, size) in [(Op::Loadb, "z.loadb", 1), (Op::Loadw, "z.loadw", 2)] {
            for (_, pc) in self.whole.each(op) {
                let read = self.cells(pc, name, 0, size).unwrap_or_default();
                match size {
                    1 => self.bytes.extend(read),
                    _ => self.words.extend(read),
                }
            }
        }
        let (mut stores, mut puts) = (BTreeMap::new(), BTreeMap::new());
        for (routine, pc) in self.whole.each(Op::Storew) {
            let value = self.whole.operands(routine, pc).swap_remove(2);
            for at in self.cells(pc, "z.storew", 1, 2).unwrap_or_default() {
                let all: &mut Vec<_> = stores.entry(at).or_default();
                all.push((routine, value.clone()));
            }
        }
        for (routine, pc) in self.whole.each(Op::PutProp) {
            let value = self.whole.operands(routine, pc).swap_remove(2);
            for number in self.properties(pc, "z.setprop").unwrap_or_default() {
                let all: &mut Vec<_> = puts.entry(number).or_default();
                all.push((routine, value.clone()));
            }
        }
        (self.stores, self.puts) = (stores, puts);
    }

    /// The addresses that an access through a base and the index after it can have, if the facts
    /// know them and all are in what does not move.
    fn cells(&self, pc: u32, name: &'static str, base: usize, size: u16) -> Option<BTreeSet<u32>> {
        let mut found = BTreeSet::new();
        for operation in self.operations(pc, name) {
            let operands = operation.operands();
            let Known::Numbers(_) = operands.get(base)?.known else {
                return None;
            };
            let index = &operands[base + 1].known;
            let tables = operation.ends();
            if *index == Known::Any && tables.is_empty() {
                return None;
            }
            let index = index.values();
            for base in operands[base].known.values() {
                let at = index.iter();
                let at = at.map(|&n| u32::from(base.wrapping_add(n.wrapping_mul(size))));
                found.extend(at.filter(|at| {
                    let mut tables = tables.iter();
                    tables.len() == 0 || tables.any(|t| (t.start..t.end).contains(at))
                }));
            }
        }
        // No table is in the header, where a null leads.
        let found = found.split_off(&HEADER);
        found.iter().all(|&at| at < self.first).then_some(found)
    }

    /// The numbers of the properties that an instruction is about.
    fn properties(&self, pc: u32, name: &'static str) -> Option<BTreeSet<u16>> {
        let mut found = BTreeSet::new();
        for operation in self.operations(pc, name) {
            match operation.operands().get(1)?.known {
                Known::Numbers(_) => found.extend(operation.operands()[1].known.values()),
                _ => return None,
            }
        }
        Some(found)
    }

    /// The words that a `get_prop` can read, and all that is put there.
    fn property(&self, pc: u32) -> Option<(BTreeSet<u32>, Vec<Value>)> {
        let (mut cells, mut puts) = (BTreeSet::new(), Vec::new());
        for number in self.properties(pc, "z.prop")? {
            puts.extend(self.puts.get(&number).into_iter().flatten().cloned());
            for object in &self.objects {
                let mut objects = self.operations(pc, "z.prop");
                if !objects.any(|o| o.operands()[0].known.has(object.id)) {
                    continue;
                }
                let mut own = object.properties.iter();
                match own.find(|p| u16::from(p.id) == number) {
                    Some(property) if property.data.len() == 2 => cells.insert(property.address),
                    Some(_) => false,
                    None => {
                        let default = 2 * u32::from(number).checked_sub(1)?;
                        cells.insert(self.story.layout().objects + default)
                    }
                };
            }
        }
        Some((cells, puts))
    }

    /// Follow the packed address that an instruction gets back to words of the file. Returns the
    /// instructions behind which nothing is known, or that also give what is no such address.
    fn follow(
        &self,
        routine: usize,
        pc: u32,
        aim: &impl Fn(Aim, u16) -> Option<u32>,
        sites: &mut BTreeMap<u32, u32>,
    ) -> BTreeSet<u32> {
        let (kind, name) = match self.whole.bodies[routine].code[&pc].op {
            Op::PrintPaddr => (Aim::Text, "z.print"),
            _ => (Aim::Routine, "z.dispatch"),
        };
        let known: Vec<&Known> = self
            .operations(pc, name)
            .filter_map(|o| o.operands().first().map(|value| &value.known))
            .collect();
        // What the words at some addresses stand for, unless one is a number that is no address.
        let moves = |cells: &BTreeSet<u32>| {
            let mut found = Vec::new();
            for &at in cells {
                let word = self.whole.memory().word(at).ok()?;
                let is_low = self.story.layout().routine(word) < self.first;
                if is_low || !known.iter().all(|known| known.has(word)) {
                    continue;
                }
                let shared = [at, at + 1].iter().any(|at| self.bytes.contains(at));
                if shared || self.words.contains(&(at + 1)) || self.words.contains(&(at - 1)) {
                    return None;
                }
                found.push((at, aim(kind, word)?));
            }
            Some(found)
        };
        let operand = self.whole.operands(routine, pc).swap_remove(0);
        let mut work = vec![(routine, operand)];
        let mut seen: BTreeSet<Place> = BTreeSet::new();
        let mut open = BTreeSet::new();
        while let Some((routine, origins)) = work.pop() {
            for place in self.whole.sources(routine, &origins, |_| false) {
                if !seen.insert(place) {
                    continue;
                }
                let (of, cells) = match place.1 {
                    Origin::Constant(_) => continue,
                    Origin::Cell(at) => (pc, Some(BTreeSet::from([at]))),
                    Origin::Variable(GLOBAL..) => continue,
                    Origin::Variable(_) => (pc, None),
                    Origin::Result(from) => {
                        let op = self.whole.insn(place).map(|insn| insn.op);
                        let cells = match op {
                            Some(Op::Loadw) => self.cells(from, "z.loadw", 0, 2),
                            Some(Op::GetProp) => self.property(from).map(|(cells, puts)| {
                                work.extend(puts);
                                cells
                            }),
                            _ => None,
                        };
                        (from, cells)
                    }
                };
                let stores = cells.iter().flatten().filter_map(|at| self.stores.get(at));
                work.extend(stores.flatten().cloned());
                match cells.as_ref().and_then(moves) {
                    Some(found) => sites.extend(found),
                    None => drop(open.insert(of)),
                }
            }
        }
        open
    }
}
