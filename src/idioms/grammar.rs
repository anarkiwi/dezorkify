//! Grammar: the lines of the table that the number of a verb chooses, by what code does with the
//! bytes that it reads there.
use super::{
    exits::Extent,
    flow::{GLOBAL, Origin, Origins},
    lines::{self, Compared, Read, Seen, Test, arithmetic},
    whole::{Cells, Place, Whole},
    words::{Getter, Words},
};
use crate::{Insn, Op};
use rayon::prelude::*;
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, Serialize)]
pub struct Grammar {
    pub extent: Extent,
    /// What is missing, and why.
    pub missing: Vec<String>,
    pub choices: Vec<Choice>,
    pub tables: Vec<Table>,
    pub verbs: Vec<Verb>,
}

/// Code that takes the lines of a verb from a table by its number.
#[derive(Clone, Debug, Serialize)]
pub struct Choice {
    pub routine: u32,
    /// The `loadw`.
    pub at: u32,
    /// Nothing if the data of a word lead to the lines.
    pub table: Option<u16>,
    /// The instructions that read the number of an action in a line.
    pub actions: BTreeSet<u32>,
    /// Attribute tests whose number can come from a field of a line.
    pub attribute_tests: BTreeSet<u32>,
    /// For each place, the addresses of the words that keep the number of its preposition.
    pub kept: Vec<Vec<u32>>,
    /// Assumptions of the facts at the instructions that read the lines.
    pub assumes: BTreeSet<String>,
}

/// A table of routines, of which code calls the one with the number of an action.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct Table {
    /// The `loadw`.
    pub at: u32,
    pub address: u16,
    /// The calls.
    pub by: BTreeSet<u32>,
}

/// The number of a verb, its words, and its lines.
#[derive(Clone, Debug, Serialize)]
pub struct Verb {
    pub number: u16,
    pub words: Vec<String>,
    /// The instructions that take the number from a word.
    pub by: BTreeSet<u32>,
    pub address: u16,
    pub lines: Vec<Line>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Line {
    pub address: u32,
    /// What is compared with a count that the parser keeps or, if nothing is, the last place that
    /// it looks for an object for.
    pub objects: Option<u16>,
    pub prepositions: Vec<Preposition>,
    pub attributes: Vec<Wanted>,
    pub action: u16,
    /// Where the number of the action is.
    pub at: u32,
    /// For each of `Grammar::tables` the routine, if there is one.
    pub routines: Vec<Option<u32>>,
    /// The addresses of what is read for something else.
    pub others: Vec<u32>,
}

/// What is compared with the number of a word of the input.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct Preposition {
    /// Which of the numbers that the parser keeps, from 1 in the order of their places.
    pub place: usize,
    pub number: u16,
    pub words: Vec<String>,
    pub at: u32,
}

/// The number of an attribute that code tests objects for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct Wanted {
    /// The place of the preposition that the same call gets.
    pub place: Option<usize>,
    pub number: u16,
    pub at: u32,
}

/// An index that arithmetic makes of a value.
struct Index {
    leaf: Origins,
    /// Each operation, its constant, and whether that comes first. The last one is done first.
    steps: Vec<(Op, u16, bool)>,
}

impl Index {
    fn new(whole: &Whole, routine: usize, origins: &Origins) -> Index {
        let mut index = Index {
            leaf: origins.clone(),
            steps: Vec::new(),
        };
        while let (Some(&origin), 1) = (index.leaf.first(), index.leaf.len()) {
            let Some(insn) = whole.insn((routine, origin)) else {
                break;
            };
            let operands = whole.operands(routine, insn.pc);
            let [a, b] = &operands[..] else { break };
            let (constant, first, leaf) = match (constant(a), constant(b)) {
                (Some(n), None) => (n, true, b),
                (None, Some(n)) => (n, false, a),
                _ => break,
            };
            if arithmetic(insn.op, 1, 1).is_none() {
                break;
            }
            index.steps.push((insn.op, constant, first));
            index.leaf = leaf.clone();
        }
        index
    }

    fn of(&self, number: u16) -> Option<u16> {
        let mut steps = self.steps.iter().rev();
        steps.try_fold(number, |n, &(op, constant, first)| match first {
            true => arithmetic(op, constant, n),
            false => arithmetic(op, n, constant),
        })
    }
}

fn constant(origins: &Origins) -> Option<u16> {
    match origins.first() {
        Some(&Origin::Constant(n)) if origins.len() == 1 => Some(n),
        _ => None,
    }
}

/// The words for each number that is not 0, and the instructions that take it from them.
type Numbers = BTreeMap<u16, (BTreeSet<String>, BTreeSet<u32>)>;

fn numbers(whole: &Whole, words: &Words, routine: usize, origins: &Origins) -> Numbers {
    let mut getters: BTreeMap<Getter, BTreeSet<u32>> = BTreeMap::new();
    for cells in [Cells::Known, Cells::All] {
        let ends = whole.trace(routine, origins, cells, |place| {
            words.getter(whole, place).is_some()
        });
        // A result says what is kept there, unless it was itself only read from memory.
        let is_load = |insn: &Insn| matches!(insn.op, Op::Loadw | Op::Loadb);
        let from_word = |place: Place| words.getter(whole, place).is_some();
        let known = |&place: &Place| {
            let insn = whole.insn(place);
            insn.is_some_and(|insn| from_word(place) || !is_load(insn))
        };
        let known = ends.iter().any(known);
        for place in ends {
            if let Some((getter, insn)) = words.getter(whole, place).zip(whole.insn(place)) {
                getters.entry(getter).or_default().insert(insn.pc);
            }
        }
        if known {
            break;
        }
    }
    let mut found = Numbers::new();
    for (getter, by) in getters {
        let given = words.all.iter().zip(words.apply(whole, &getter));
        for (word, number) in given {
            if let Some(number) = number.filter(|&n| n != 0) {
                let (texts, places) = found.entry(number).or_default();
                texts.insert(word.text.clone());
                places.extend(&by);
            }
        }
    }
    found
}

/// What the other side of a comparison is.
enum Other {
    /// The number of a word, by the cell or global that keeps it.
    Word(BTreeSet<Origin>, Numbers),
    /// A variable that is set to constants and counted up or down.
    Count,
    Else,
}

fn other(whole: &Whole, words: &Words, (routine, pc, operand): Compared) -> Other {
    let origins = &whole.operands(routine, pc)[operand];
    let mut given = numbers(whole, words, routine, origins);
    if let (Some(typed), true) = (words.known(), given.is_empty()) {
        let is_word =
            |(_, origin): Place| matches!(origin, Origin::Result(pc) if typed.loads.contains(&pc));
        let ends = whole.trace(routine, origins, Cells::Stacks, is_word);
        let ends = ends.into_iter().filter(|&place| is_word(place)).collect();
        let by = places_of(&ends);
        if !by.is_empty() {
            let texts = typed.words.iter();
            given = texts
                .map(|(&n, texts)| (n, (texts.clone(), by.clone())))
                .collect();
        }
    }
    if !given.is_empty() {
        let keeps = |(_, origin): Place| matches!(origin, Origin::Cell(_));
        let ends = whole.trace(routine, origins, Cells::Known, keeps);
        let kept = ends.into_iter().map(|(_, origin)| origin);
        return Other::Word(
            kept.filter(|o| !matches!(o, Origin::Constant(_))).collect(),
            given,
        );
    }
    let mut counts = false;
    let ends = whole.trace(routine, origins, Cells::Known, |_| false);
    let known = ends.into_iter().all(|place| {
        let counted = whole.insn(place).is_some_and(|insn| {
            let by_constant = || {
                let operands = whole.operands(place.0, insn.pc);
                operands.iter().any(|o| constant(o).is_some())
            };
            match insn.op {
                Op::Inc | Op::Dec | Op::IncChk | Op::DecChk => true,
                Op::Add | Op::Sub => by_constant(),
                _ => false,
            }
        });
        counts |= counted;
        counted || matches!(place.1, Origin::Constant(_))
    });
    match known && counts {
        true => Other::Count,
        false => Other::Else,
    }
}

/// The tables whose words code calls, and what each index is.
fn dispatches(whole: &Whole) -> Vec<(Table, usize, Origins)> {
    let mut found = BTreeMap::new();
    for (routine, body) in whole.bodies.iter().enumerate() {
        for &by in body.flow.before.keys() {
            let insn = body.code[&by];
            if insn.routine().is_none_or(|o| o.constant().is_some()) {
                continue;
            }
            let called = &whole.operands(routine, by)[0];
            for place in whole.sources(routine, called, |_| false) {
                let Some(load) = whole.insn(place).filter(|insn| insn.op == Op::Loadw) else {
                    continue;
                };
                let Some(address) = table(whole, place.0, load.pc) else {
                    continue;
                };
                let at = load.pc;
                let new = || {
                    let by = BTreeSet::new();
                    let index = whole.operands(place.0, at).swap_remove(1);
                    (Table { at, address, by }, place.0, index)
                };
                let (table, ..) = found.entry(at).or_insert_with(new);
                table.by.insert(by);
            }
        }
    }
    found.into_values().collect()
}

/// A place where the number of a verb can choose an entry of a table.
struct Site {
    routine: usize,
    at: u32,
    table: Option<u16>,
    /// The address that it gets for the number of each verb.
    entries: Vec<(u16, u16)>,
    /// Other places that take an address from the same data.
    next: BTreeSet<u32>,
    verbs: Numbers,
}

fn sites(whole: &Whole, words: &Words) -> Vec<Site> {
    let site = |(routine, body): (usize, &super::whole::Body)| {
        let mut found = Vec::new();
        for &at in body.flow.before.keys() {
            if body.code[&at].op != Op::Loadw {
                continue;
            }
            let Some(table) = table(whole, routine, at) else {
                continue;
            };
            let index = Index::new(whole, routine, &whole.operands(routine, at)[1]);
            let verbs = numbers(whole, words, routine, &index.leaf);
            if !verbs.is_empty() {
                let entry = |&number: &u16| {
                    let index = index.of(number)?.wrapping_mul(2);
                    let entry = whole.memory().word(table.wrapping_add(index).into());
                    Some((number, entry.ok()?))
                };
                found.push(Site {
                    routine,
                    at,
                    table: Some(table),
                    entries: verbs.keys().filter_map(entry).collect(),
                    next: BTreeSet::new(),
                    verbs,
                });
            }
        }
        found
    };
    whole
        .bodies
        .par_iter()
        .enumerate()
        .flat_map_iter(site)
        .collect()
}

/// The loads that addresses come from which lead to the numbers of actions.
fn leading(whole: &Whole, dispatches: &[(Table, usize, Origins)]) -> BTreeSet<u32> {
    let mut found = BTreeSet::new();
    let index = |(_, routine, index): &(Table, usize, Origins)| (*routine, index.clone());
    let mut work: Vec<(usize, Origins)> = dispatches.iter().map(index).collect();
    while let Some((routine, origins)) = work.pop() {
        for place in whole.trace(routine, &origins, Cells::Known, |_| false) {
            let Some(insn) = whole.insn(place).filter(|insn| found.insert(insn.pc)) else {
                continue;
            };
            let mut operands = whole.operands(place.0, insn.pc);
            match insn.op {
                Op::Loadw | Op::Loadb => operands.truncate(1),
                op if arithmetic(op, 1, 1).is_some() => {}
                _ => continue,
            }
            work.extend(operands.into_iter().map(|of| (place.0, of)));
        }
    }
    found
}

/// The places where the data of a word are an address, and where code takes another one from there,
/// if that leads to the number of an action. The words are those with which a run comes there.
fn typed(whole: &Whole, words: &Words, dispatches: &[(Table, usize, Origins)]) -> Vec<Site> {
    let mut found = Vec::new();
    let leading = leading(whole, dispatches);
    let data = words.typed(whole).map(|typed| &typed.data);
    for (&(from, size, _), texts) in data.into_iter().flatten() {
        let mut loads = whole.each(Op::Loadw);
        let Some((routine, _)) =
            loads.find(|&(_, pc)| pc == from && size == 2 && leading.contains(&pc))
        else {
            continue;
        };
        let by = BTreeSet::from([from]);
        let verbs = texts.iter().filter(|&(&number, _)| number != 0);
        let verbs: Numbers = verbs
            .map(|(&n, texts)| (n, (texts.clone(), by.clone())))
            .collect();
        let next = whole.each(Op::Loadw).filter_map(|(of, pc)| {
            let operands = whole.operands(of, pc);
            let offset = constant(&operands[1])?.wrapping_mul(2);
            let same = of == routine
                && leading.contains(&pc)
                && operands[0].contains(&Origin::Result(from));
            same.then_some((pc, offset))
        });
        let next: BTreeMap<u32, u16> = next.collect();
        let all = next.iter().map(|(&pc, &n)| (pc, Some(n)));
        for (at, offset) in all.chain([(from, None)]) {
            let entry = |&number: &u16| match offset {
                None => Some((number, number)),
                Some(offset) => {
                    let entry = whole.memory().word(number.wrapping_add(offset).into());
                    entry.ok().filter(|&n| n != 0).map(|entry| (number, entry))
                }
            };
            found.push(Site {
                routine,
                at,
                table: None,
                entries: verbs.keys().filter_map(entry).collect(),
                next: next.keys().copied().collect(),
                verbs: verbs.clone(),
            });
        }
    }
    found
}

/// The one base of a `loadw`, if it is known.
fn table(whole: &Whole, routine: usize, pc: u32) -> Option<u16> {
    let known = whole.numbers(routine, pc, 0)?;
    <[u16; 1]>::try_from(known).ok().map(|[at]| at)
}

pub fn find(whole: &Whole, words: &Words) -> Grammar {
    let mut found = Grammar {
        extent: Extent::Nothing,
        missing: Vec::new(),
        choices: Vec::new(),
        tables: Vec::new(),
        verbs: Vec::new(),
    };
    let all = dispatches(whole);
    let (mut open, mut unclear) = (0, 0);
    let mut unread = BTreeSet::new();
    let mut chosen = false;
    let more = std::iter::once_with(|| typed(whole, words, &all)).flatten();
    for site in sites(whole, words).into_iter().chain(more) {
        if site.table.is_none() && found.choices.iter().any(|choice| choice.table.is_some()) {
            break;
        }
        chosen = true;
        let mut runs = site.runs(whole);
        if site.table.is_none() {
            records(whole, &mut runs);
        }
        let roles = Roles::new(whole, words, &all, &runs);
        if roles.actions.is_empty() {
            continue;
        }
        let known = found
            .tables
            .iter()
            .map(|table| table.at)
            .collect::<Vec<_>>();
        let new = roles
            .tables
            .iter()
            .filter(|table| !known.contains(&table.at));
        found.tables.extend(new.cloned());
        let others = roles.others.values();
        unclear += others.filter(|other| matches!(other, Other::Else)).count();
        let reads = runs.iter().flat_map(|run| &run.seen.reads);
        let places: BTreeSet<u32> = reads.map(|read| read.pc).chain([site.at]).collect();
        found.choices.push(Choice {
            routine: whole.bodies[site.routine].address,
            at: site.at,
            table: site.table,
            actions: places_of(&roles.actions),
            attribute_tests: roles.attributes.values().flatten().copied().collect(),
            kept: roles
                .kept
                .iter()
                .map(|kept| words_of(whole, kept))
                .collect(),
            assumes: whole.assumptions(places),
        });
        for run in &runs {
            open += usize::from(!run.seen.whole);
            let mut lines = roles.lines(whole, &run.seen);
            if site.table.is_none() {
                let loads = run
                    .seen
                    .reads
                    .iter()
                    .filter(|read| site.next.contains(&read.pc));
                let loads: BTreeSet<u32> = loads.map(|read| read.at).collect();
                for line in &mut lines {
                    line.others.retain(|at| !loads.contains(at));
                }
                words.rests.get_or_init(|| ());
                roles.count(&run.seen, &mut lines);
                unread.extend(rest(whole, &run.seen, &lines));
            }
            let (words, by) = &site.verbs[&run.number];
            let mut verbs = found.verbs.iter_mut();
            match verbs.find(|verb| verb.number == run.number) {
                _ if lines.is_empty() => {}
                Some(verb) if site.table.is_none() => {
                    let known = |line: &Line| verb.lines.iter().any(|l| l.address == line.address);
                    lines.retain(|line| !known(line));
                    verb.lines.extend(lines);
                }
                Some(_) => {}
                None => found.verbs.push(Verb {
                    number: run.number,
                    words: words.iter().cloned().collect(),
                    by: by.clone(),
                    address: site.table.map_or(run.number, |_| run.address),
                    lines,
                }),
            }
        }
    }
    let mut wrong = BTreeSet::new();
    for line in found.verbs.iter_mut().flat_map(|verb| &mut verb.lines) {
        for table in &found.tables {
            let routine = routine(whole, table, line.action);
            if routine.is_none() {
                wrong.insert(line.action);
            }
            line.routines.push(routine.flatten());
        }
    }
    found.verbs.sort_by_key(|verb| verb.number);
    if open > 0 {
        let why = format!("the code for {open} verbs has more ways than were followed");
        found.missing.push(why);
    }
    if unclear > 0 {
        let why = format!("{unclear} comparisons of what is in a line are unclear");
        found.missing.push(why);
    }
    if !unread.is_empty() {
        let why = format!(
            "{} bytes of lines are read by no code that was followed",
            unread.len()
        );
        found.missing.push(why);
    }
    if !wrong.is_empty() {
        let why = format!("{} actions have no routine in a table", wrong.len());
        found.missing.push(why);
    }
    if found.verbs.is_empty() {
        let why = match chosen {
            false => "no word was found that gives the index of an entry in a table",
            true => "no byte that an entry leads to is the index of a routine that is called",
        };
        found.missing.push(why.into());
    }
    found.extent = match (found.verbs.is_empty(), found.missing.is_empty()) {
        (true, _) => Extent::Nothing,
        (_, true) => Extent::Whole,
        _ => Extent::Partial,
    };
    found
}

/// The bytes from the first line to the last that no run has read.
fn rest(whole: &Whole, seen: &Seen, lines: &[Line]) -> BTreeSet<u32> {
    let (Some(first), Some(last)) = (lines.first(), lines.last()) else {
        return BTreeSet::new();
    };
    let mut bytes: BTreeSet<u32> = (first.address..last.address).collect();
    for read in &seen.reads {
        let word = whole.bodies[read.routine].code[&read.pc].op == Op::Loadw;
        bytes.remove(&read.at);
        bytes.remove(&(read.at + u32::from(word)));
    }
    bytes
}

fn places_of(results: &BTreeSet<Place>) -> BTreeSet<u32> {
    let pc = |&(_, origin): &Place| match origin {
        Origin::Result(pc) => Some(pc),
        _ => None,
    };
    results.iter().filter_map(pc).collect()
}

/// The addresses of words of memory and globals.
fn words_of(whole: &Whole, kept: &BTreeSet<Origin>) -> Vec<u32> {
    let globals = whole.story.layout().globals;
    let address = |origin: &Origin| match *origin {
        Origin::Cell(at) => Some(at),
        Origin::Variable(n @ GLOBAL..) => Some(globals + 2 * u32::from(n - GLOBAL)),
        _ => None,
    };
    kept.iter().filter_map(address).collect()
}

/// The routine for an action, or none for 0, if the table has one of them.
fn routine(whole: &Whole, table: &Table, action: u16) -> Option<Option<u32>> {
    let at = table.address.wrapping_add(action.wrapping_mul(2));
    let packed = whole.memory().word(at.into()).ok()?;
    if packed == 0 {
        return Some(None);
    }
    let address = whole.story.layout().routine(packed);
    whole.is_routine(address).then_some(Some(address))
}

/// A verb and what the runs for its entry did.
struct Run {
    number: u16,
    address: u16,
    seen: Seen,
}

impl Site {
    fn runs(&self, whole: &Whole) -> Vec<Run> {
        let insn = whole.bodies[self.routine].code[&self.at];
        let run = |&(number, address): &(u16, u16)| Run {
            number,
            address,
            seen: lines::run(whole, self.routine, insn, address),
        };
        self.entries.par_iter().map(run).collect()
    }
}

/// Follow a saved line pointer through the parser record to later field loads.
/// The reader's increment bounds a row, including the last row of each verb.
fn records(whole: &Whole, runs: &mut [Run]) {
    let mut widths = BTreeMap::<u32, BTreeSet<u16>>::new();
    for run in &*runs {
        for (&cell, lines) in &run.seen.saved {
            for at in lines {
                if let Some(steps) = run.seen.strides.get(at) {
                    widths.entry(cell).or_default().extend(steps);
                }
            }
        }
    }
    if widths.is_empty() {
        return;
    }
    let mut readers = BTreeMap::<u32, Vec<_>>::new();
    for (op, size) in [(Op::Loadb, 1u16), (Op::Loadw, 2)] {
        for (routine, pc) in whole.each(op) {
            let args = whole.operands(routine, pc);
            let Some(offset) = constant(&args[1]).and_then(|n| n.checked_mul(size)) else {
                continue;
            };
            let bases = whole.trace(routine, &args[0], Cells::Known, |(_, o)| {
                matches!(o, Origin::Cell(_))
            });
            for (_, base) in bases {
                if let Origin::Cell(cell) = base
                    && widths.contains_key(&cell)
                {
                    readers
                        .entry(cell)
                        .or_default()
                        .push((routine, pc, offset, size));
                }
            }
        }
    }
    for run in runs {
        let seen = &mut run.seen;
        for (cell, lines) in &seen.saved {
            let Some(fields) = readers.get(cell) else {
                continue;
            };
            for &base in lines {
                let strides = seen.strides.get(&base).unwrap_or(&widths[cell]);
                let Some(&width) = strides.first().filter(|_| strides.len() == 1) else {
                    continue;
                };
                for &(routine, pc, offset, size) in fields {
                    if offset.checked_add(size).is_none_or(|end| end > width) {
                        continue;
                    }
                    let at = u32::from(base) + u32::from(offset);
                    let value = if size == 1 {
                        whole.memory().byte(at).map(u16::from)
                    } else {
                        whole.memory().word(at)
                    };
                    if let Ok(value) = value {
                        seen.reads.insert(Read {
                            routine,
                            pc,
                            base,
                            at,
                            value,
                        });
                    }
                }
            }
        }
    }
}

/// What code does with what it reads in the lines.
#[derive(Default)]
struct Roles {
    /// The tables that the numbers of actions are indices of.
    tables: Vec<Table>,
    actions: BTreeSet<Place>,
    /// The `test_attr` that each can come to.
    attributes: BTreeMap<Place, Vec<u32>>,
    others: BTreeMap<Compared, Other>,
    /// Where the parser keeps the numbers of words, for each place in a line.
    kept: BTreeSet<BTreeSet<Origin>>,
    /// The place of the preposition that each call gets which also gets an attribute.
    looks: BTreeMap<(usize, u32), usize>,
}

impl Roles {
    fn new(
        whole: &Whole,
        words: &Words,
        dispatches: &[(Table, usize, Origins)],
        runs: &[Run],
    ) -> Roles {
        let seen = || runs.iter().map(|run| &run.seen);
        let reads: BTreeSet<Place> = seen()
            .flat_map(|seen| &seen.reads)
            .map(Read::place)
            .collect();
        let given = |(routine, value): (usize, &Origins)| {
            let ends = whole.trace(routine, value, Cells::Known, |place| reads.contains(&place));
            ends.intersection(&reads).copied().collect::<Vec<_>>()
        };
        let mut roles = Roles::default();
        for (table, routine, index) in dispatches {
            let from = given((*routine, index));
            if !from.is_empty() {
                roles.tables.push(table.clone());
            }
            roles.actions.extend(from);
        }
        for (routine, body) in whole.bodies.iter().enumerate() {
            let tests = body.flow.before.keys();
            for &pc in tests.filter(|pc| body.code[pc].op == Op::TestAttr) {
                for place in given((routine, &whole.operands(routine, pc)[1])) {
                    roles.attributes.entry(place).or_default().push(pc);
                }
            }
        }
        let tests: BTreeSet<Compared> = seen()
            .flat_map(|seen| &seen.tests)
            .map(Test::compared)
            .collect();
        let tests: Vec<_> = tests.into_iter().collect();
        let others = tests
            .par_iter()
            .map(|&test| (test, other(whole, words, test)));
        roles.others = others.collect();
        for other in roles.others.values() {
            if let Other::Word(kept, _) = other {
                roles.kept.insert(kept.clone());
            }
        }
        for seen in seen() {
            for (call, given) in &seen.calls {
                let is_attribute = |read: &Read| {
                    given.contains(&read.at) && roles.attributes.contains_key(&read.place())
                };
                let place = given.iter().find_map(|&at| roles.place(seen, at));
                if let Some(place) = place.filter(|_| seen.reads.iter().any(is_attribute)) {
                    roles.looks.insert(*call, place);
                }
            }
        }
        roles
    }

    /// The lines of a verb. Each starts where the code adds offsets to for the action, and ends
    /// where the next one starts.
    fn lines(&self, whole: &Whole, seen: &Seen) -> Vec<Line> {
        let mut lines: BTreeMap<u32, Line> = BTreeMap::new();
        for read in seen
            .reads
            .iter()
            .filter(|read| self.actions.contains(&read.place()))
        {
            let line = Line {
                address: read.base.into(),
                objects: None,
                prepositions: Vec::new(),
                attributes: Vec::new(),
                action: read.value,
                at: read.at,
                routines: Vec::new(),
                others: Vec::new(),
            };
            lines.insert(line.address, line);
        }
        let mut used: BTreeSet<u32> = lines.values().map(|line| line.at).collect();
        for test in &seen.tests {
            let Some((_, line)) = lines.range_mut(..=test.at).next_back() else {
                continue;
            };
            match &self.others[&test.compared()] {
                Other::Count => line.objects = Some(test.value),
                Other::Word(kept, words) => {
                    let place = self.kept.iter().position(|one| one == kept);
                    let words = words.get(&test.value).map(|(words, _)| words);
                    let preposition = Preposition {
                        place: place.map_or(0, |n| n + 1),
                        number: test.value,
                        words: words.into_iter().flatten().cloned().collect(),
                        at: test.at,
                    };
                    if test.value != 0 && !line.prepositions.contains(&preposition) {
                        line.prepositions.push(preposition);
                    }
                }
                Other::Else => continue,
            }
            used.insert(test.at);
        }
        let mut looks: BTreeMap<u32, Option<usize>> = BTreeMap::new();
        for read in &seen.reads {
            let Some((_, line)) = lines.range_mut(..=read.at).next_back() else {
                continue;
            };
            if let Some(tests) = self.attributes.get(&read.place()) {
                let mut calls = seen
                    .calls
                    .iter()
                    .filter(|(_, given)| given.contains(&read.at));
                let mut place = calls.find_map(|(call, _)| self.looks.get(call).copied());
                if place.is_none() && seen.saved.values().any(|bases| bases.contains(&read.base)) {
                    place = seen
                        .tests
                        .iter()
                        .rev()
                        .filter(|t| t.at >= line.address && t.at < read.at)
                        .find_map(|t| self.place(seen, t.at));
                }
                let last = looks.entry(line.address).or_default();
                *last = place.max(*last);
                // A number that comes to no test means that no attribute is wanted.
                if !tests.iter().any(|&pc| whole.can_test(pc, read.value)) {
                    continue;
                }
                let wanted = Wanted {
                    place,
                    number: read.value,
                    at: read.at,
                };
                if !line.attributes.contains(&wanted) {
                    line.attributes.push(wanted);
                }
            } else if !used.contains(&read.at) && !line.others.contains(&read.at) {
                line.others.push(read.at);
            }
        }
        for line in lines.values_mut() {
            line.prepositions.sort();
            line.attributes.sort();
            line.others.sort_unstable();
            if !self.looks.is_empty() {
                let last = looks.get(&line.address).copied().flatten();
                line.objects = line.objects.or(Some(last.unwrap_or(0) as u16));
            }
        }
        lines.into_values().collect()
    }

    /// Without a count, a line has as many objects as prepositions, of which one can be nothing.
    fn count(&self, seen: &Seen, lines: &mut [Line]) {
        let mut next = None;
        for line in lines.iter_mut().rev() {
            let here =
                |test: &&Test| test.at >= line.address && next.is_none_or(|next| test.at < next);
            let places = seen.tests.iter().filter(here);
            let last = places.filter_map(|test| self.place(seen, test.at)).max();
            line.objects = line.objects.or(Some(last.map_or(0, |n| n as u16)));
            next = Some(line.address);
        }
    }

    /// The place of the preposition at an address.
    fn place(&self, seen: &Seen, at: u32) -> Option<usize> {
        let mut tests = seen.tests.iter().filter(|test| test.at == at);
        tests.find_map(|test| match &self.others[&test.compared()] {
            Other::Word(kept, _) => Some(self.kept.iter().position(|one| one == kept)? + 1),
            _ => None,
        })
    }
}
