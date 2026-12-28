//! Which words the facts show to be used as packed addresses.
use super::{Aim, Open};
use crate::{
    Disassembly, Facts, Known, Object, Op, Operand, Operation, Story,
    idioms::{
        Act, Datum,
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

#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct Field {
    start: u32,
    index: i32,
}

impl Search<'_> {
    fn field(&self, routine: usize, op: Operation, base: usize) -> Option<Field> {
        let args = op.operands();
        let Known::Numbers(numbers) = &args.get(base + 1)?.known else {
            return None;
        };
        let &[index] = numbers.as_slice() else {
            return None;
        };
        if op.ends().is_empty() || index < 0 || args[base].known != Known::Any {
            return None;
        }
        let mut anchors = BTreeSet::new();
        for &origin in &self.whole.operands(routine, op.pc)[0] {
            let sum = self
                .whole
                .insn((routine, origin))
                .filter(|i| i.op == Op::Add)?;
            for add in self.operations(sum.pc, "arith.addi") {
                if let Known::Numbers(starts) = &add.operands().first()?.known {
                    for &n in starts {
                        let at = u32::from(n as u16);
                        if op.ends().iter().any(|t| t.start == at) {
                            anchors.insert(at);
                        }
                    }
                }
            }
        }
        let &start = anchors.first().filter(|_| anchors.len() == 1)?;
        Some(Field { start, index })
    }
}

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
    records: BTreeMap<Field, Vec<Value>>,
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
        records: BTreeMap::new(),
        bytes: BTreeSet::new(),
        words: BTreeSet::new(),
    };
    search.accesses();
    let mut shown = Shown::default();
    let sinks = indirect(found);
    for (routine, body) in search.whole.bodies.iter().enumerate() {
        for &pc in body.flow.before.keys() {
            if let Some(&op) = sinks.get(&pc) {
                let reasons = search.follow(routine, pc, &aim, &mut shown.sites);
                if !reasons.is_empty() {
                    let from = reasons.keys().copied().collect();
                    shown.open.push(Open {
                        pc,
                        op,
                        from,
                        reasons,
                    });
                }
            }
        }
    }
    if !shown.open.is_empty()
        && let Ok(idioms) = crate::interpret(story, facts)
    {
        let mut fields = BTreeMap::<u32, BTreeSet<u32>>::new();
        for table in &idioms.grammar.tables {
            for &pc in &table.by {
                let cells = fields.entry(pc).or_default();
                for line in idioms.grammar.verbs.iter().flat_map(|v| &v.lines) {
                    cells.insert(u32::from(
                        table.address.wrapping_add(line.action.wrapping_mul(2)),
                    ));
                }
            }
        }
        for exit in &idioms.exits.exits {
            let Some(reader) = idioms.exits.readers.iter().find(|r| r.at == exit.reader) else {
                continue;
            };
            let Some(rule) = reader.rules.iter().find(|r| r.size == exit.size) else {
                continue;
            };
            for deed in &rule.deeds {
                let (pc, offset) = match deed.datum {
                    Datum::Word(at) if deed.act == Act::Print => (deed.by, at),
                    Datum::Returned { at, by } => (by, at),
                    _ => continue,
                };
                if offset.checked_add(2).is_some_and(|end| end <= exit.size) {
                    fields
                        .entry(pc)
                        .or_default()
                        .insert(exit.address + u32::from(offset));
                }
            }
        }
        for open in &shown.open {
            let Some(cells) = fields.get(&open.pc) else {
                continue;
            };
            let kind = if open.op == "print_paddr" {
                Aim::Text
            } else {
                Aim::Routine
            };
            for &at in cells {
                if at >= HEADER
                    && at + 1 < first
                    && let Ok(word) = search.whole.memory().word(at)
                    && word != 0
                    && let Some(to) = aim(kind, word)
                {
                    shown.sites.insert(at, to);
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
            for op in self.operations(pc, "z.storew").collect::<Vec<_>>() {
                if let Some(field) = self.field(routine, op, 1) {
                    self.records
                        .entry(field)
                        .or_default()
                        .push((routine, value.clone()));
                }
            }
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

    /// An induction variable that advances by a fixed stride to base + length.
    fn records(&self, routine: usize, pc: u32) -> Option<BTreeSet<u32>> {
        let op = self.operations(pc, "z.loadw").next()?;
        let field = self.field(routine, op, 0)?;
        let body = &self.whole.bodies[routine];
        let [pointer @ Operand::Variable(1..), index] = *body.code[&pc].operands() else {
            return None;
        };
        let offset = index.constant()?.checked_mul(2)?;
        let loop_steps: BTreeSet<_> = body
            .code
            .values()
            .filter_map(|ins| {
                let [v, step] = *ins.operands() else {
                    return None;
                };
                (ins.op == Op::Add
                    && v == pointer
                    && ins.store.map(Operand::Variable) == Some(pointer))
                .then(|| step.constant())
                .flatten()
            })
            .collect();
        let &stride = loop_steps.first().filter(|_| loop_steps.len() == 1)?;
        if offset.checked_add(2)? > stride {
            return None;
        }
        let mut tables = BTreeSet::new();
        for (&test, ins) in &body.code {
            if ins.op != Op::Je || !body.flow.before.contains_key(&test) {
                continue;
            }
            let [a, b] = *ins.operands() else { continue };
            let end = if a == pointer {
                1
            } else if b == pointer {
                0
            } else {
                continue;
            };
            for origin in &self.whole.operands(routine, test)[end] {
                let Some(sum) = self
                    .whole
                    .insn((routine, *origin))
                    .filter(|i| i.op == Op::Add)
                else {
                    continue;
                };
                let Some(length) = sum.operands()[1].constant() else {
                    continue;
                };
                if length == 0 || !length.is_multiple_of(stride) {
                    continue;
                }
                for op in self.operations(sum.pc, "arith.addi") {
                    let Some(base) = op.operands().first().copied() else {
                        continue;
                    };
                    let Known::Numbers(starts) = &base.known else {
                        continue;
                    };
                    for &n in starts {
                        let start = u32::from(n as u16);
                        if start != field.start {
                            continue;
                        }
                        let limit = start + u32::from(length);
                        if self
                            .operations(pc, "z.loadw")
                            .any(|o| o.ends().iter().any(|t| t.start == start && limit <= t.end))
                        {
                            tables.insert((start, limit));
                        }
                    }
                }
            }
        }
        let &(start, end) = tables.first().filter(|_| tables.len() == 1)?;
        Some(
            (start + u32::from(offset)..end)
                .step_by(usize::from(stride))
                .collect(),
        )
    }

    /// A shuffle draws word RANDOM(count - 1 - cursor) relative to
    /// table + 2 + 2 * cursor. Only words 2 through count hold entries.
    fn shuffle(&self, routine: usize, pc: u32, caller: usize, sink: u32) -> Option<BTreeSet<u32>> {
        let single = |origins: &Origins| origins.first().copied().filter(|_| origins.len() == 1);
        let input = |at, i: usize| single(self.whole.operands(routine, at).get(i)?);
        let result = |origin, op| {
            self.whole
                .insn((routine, origin))
                .filter(|ins| ins.op == op)
                .map(|ins| ins.pc)
        };
        let address = result(input(pc, 0)?, Op::Add)?;
        let offset = result(input(address, 0)?, Op::Add)?;
        let stride = result(input(address, 1)?, Op::Mul)?;
        let cursor = result(input(stride, 0)?, Op::Loadw)?;
        let table = input(offset, 0)?;
        let draw = result(input(pc, 1)?, Op::Random)?;
        let remaining = result(input(draw, 0)?, Op::Sub)?;
        if input(offset, 1)? != Origin::Constant(2)
            || input(stride, 1)? != Origin::Constant(2)
            || input(cursor, 0)? != table
            || input(cursor, 1)? != Origin::Constant(1)
            || input(remaining, 1)? != Origin::Result(cursor)
        {
            return None;
        }
        let dec = self.whole.insn((routine, input(remaining, 0)?))?;
        let length = match dec.op {
            Op::Dec => {
                let variable = u8::try_from(dec.operands().first()?.constant()?).ok()?;
                single(
                    &self.whole.bodies[routine]
                        .flow
                        .before
                        .get(&dec.pc)?
                        .get(variable),
                )?
            }
            Op::Sub if input(dec.pc, 1)? == Origin::Constant(1) => input(dec.pc, 0)?,
            _ => return None,
        };
        let count = result(length, Op::Loadw)?;
        if input(count, 0)? != table || input(count, 1)? != Origin::Constant(0) {
            return None;
        }
        let mut bases = self.whole.numbers(routine, count, 0)?;
        if self.whole.numbers(routine, cursor, 0)? != bases {
            return None;
        }
        // Keep only the tables of the calls whose result reaches this sink.
        if let Origin::Variable(arg @ 1..GLOBAL) = table {
            let calls = |place| {
                self.whole.insn(place).is_some_and(|i| {
                    i.routine().is_some() && self.whole.callees(i).contains(&routine)
                })
            };
            let inputs = self.whole.operands(caller, sink);
            let from = self.whole.sources(caller, inputs.first()?, calls);
            let mut actual = BTreeSet::new();
            for call in from.into_iter().filter(|&p| calls(p)) {
                let pc = self.whole.insn(call)?.pc;
                let op = self.operations(pc, "func.call").next()?;
                let Known::Numbers(args) = &op.operands().get(usize::from(arg) - 1)?.known else {
                    return None;
                };
                actual.extend(args.iter().map(|&n| n as u16));
            }
            if !actual.is_empty() {
                if !actual.iter().all(|n| bases.contains(n)) {
                    return None;
                }
                bases = actual.into_iter().collect();
            }
        }
        let mut words = BTreeSet::new();
        for base in bases {
            let base = u32::from(base);
            let count = u32::from(self.whole.memory().word(base).ok()?);
            let cursor = u32::from(self.whole.memory().word(base + 2).ok()?);
            let end = base + 2 + 2 * count;
            if base < HEADER
                || cursor + 1 >= count
                || end > self.first
                || !self
                    .operations(pc, "z.loadw")
                    .any(|op| op.ends().iter().any(|t| t.start == base && end <= t.end))
            {
                return None;
            }
            words.extend((base + 4..end).step_by(2));
        }
        (!words.is_empty()).then_some(words)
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
    ) -> BTreeMap<u32, String> {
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
                let word = self
                    .whole
                    .memory()
                    .word(at)
                    .map_err(|_| format!("unreadable word at {at:05x}"))?;
                let is_low = self.story.layout().routine(word) < self.first;
                if is_low || !known.iter().all(|known| known.has(word)) {
                    continue;
                }
                let shared = [at, at + 1].iter().any(|at| self.bytes.contains(at));
                if shared || self.words.contains(&(at + 1)) || self.words.contains(&(at - 1)) {
                    return Err(format!("overlapping reads at {at:05x}"));
                }
                found.push((
                    at,
                    aim(kind, word)
                        .ok_or_else(|| format!("word at {at:05x} has no {kind:?} target"))?,
                ));
            }
            Ok(found)
        };
        let operand = self.whole.operands(routine, pc).swap_remove(0);
        let mut work = vec![(routine, operand)];
        let mut seen: BTreeSet<Place> = BTreeSet::new();
        let mut open = BTreeMap::new();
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
                            Some(Op::Loadw) => {
                                for field in self
                                    .operations(from, "z.loadw")
                                    .filter_map(|op| self.field(place.0, op, 0))
                                {
                                    if let Some(writes) = self.records.get(&field) {
                                        work.extend(writes.iter().cloned());
                                    }
                                }
                                self.cells(from, "z.loadw", 0, 2)
                                    .or_else(|| self.records(place.0, from))
                                    .or_else(|| self.shuffle(place.0, from, routine, pc))
                            }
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
                let result = cells
                    .as_ref()
                    .ok_or_else(|| match self.whole.insn(place).map(|i| i.op) {
                        Some(Op::Loadw) => "unresolved table base or index".into(),
                        Some(Op::GetProp) => "unknown property number".into(),
                        Some(op) => format!("computed by {}", op.name()),
                        None => "unresolved incoming argument".into(),
                    })
                    .and_then(moves);
                match result {
                    Ok(found) => sites.extend(found),
                    Err(why) => {
                        open.insert(of, why);
                    }
                }
            }
        }
        open
    }
}
