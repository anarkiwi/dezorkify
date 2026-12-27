//! Exits: properties whose number a direction word gives and whose size says what is in them.
use super::{
    flow::{Data, Flow, Origin, Origins, State, follow},
    whole::Whole,
    words::{Getter, Words},
};
use crate::{Error, Insn, Object, Op, Property};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

/// How much of an idiom was found.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Extent {
    Whole,
    Partial,
    Nothing,
}

impl std::fmt::Display for Extent {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        self.serialize(f)
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct Exits {
    pub extent: Extent,
    /// What is missing, and why.
    pub missing: Vec<String>,
    pub readers: Vec<Reader>,
    pub directions: Vec<Direction>,
    pub exits: Vec<Exit>,
}

/// Code that takes the property of a direction and does what its size says.
#[derive(Clone, Debug, Serialize)]
pub struct Reader {
    pub routine: u32,
    /// The `get_prop_addr`.
    pub at: u32,
    pub rules: Vec<Rule>,
}

/// What a reader does with data of one size.
#[derive(Clone, Debug, Serialize)]
pub struct Rule {
    pub size: u16,
    /// Nothing if it does nothing that is known here.
    pub deeds: Vec<Deed>,
}

/// A value that code takes from the data, by the offset of its first byte.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Datum {
    Byte(u16),
    Word(u16),
    /// What the variable holds whose number is in a byte.
    Variable(u16),
    /// What the routine returns whose packed address is in a word, and the call.
    Returned {
        at: u16,
        by: u32,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Act {
    /// An object becomes a child of the value.
    Enter,
    /// The value is the packed address of a text that is printed.
    Print,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Test {
    /// The value is a number.
    Is(Datum, u16),
    /// The value is an object with an attribute.
    Attribute(Datum, u16),
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct Deed {
    pub act: Act,
    pub datum: Datum,
    /// The instruction of the reader.
    pub at: u32,
    /// The instruction that does it, which can be in a routine that the reader calls.
    pub by: u32,
    /// The tests of the data on every way to it, with their results.
    pub tests: Vec<(Test, bool)>,
    /// Branches on every way to it that depend on the data by a test that is not known here.
    pub unclear: Vec<u32>,
    /// Assumptions of the facts at these instructions.
    pub assumes: BTreeSet<String>,
}

/// A property number and the words that give it.
#[derive(Clone, Debug, Serialize)]
pub struct Direction {
    pub number: u16,
    pub words: Vec<String>,
    /// The instructions that take the number from a word.
    pub by: BTreeSet<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// It leads to an object.
    To,
    /// It leads there if a global is not 0.
    Global,
    /// It leads there if an object has an attribute, or has not.
    Attribute,
    /// It leads there under a condition that is not known here.
    Unclear,
    /// It leads to what a routine returns, unless that is 0.
    Routine,
    /// It prints a text.
    Text,
    /// No code explains its size, or its data do not fit the code.
    Unknown,
}

/// The attribute that an object has to have, or not.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Attribute {
    pub object: u16,
    pub number: u16,
    pub set: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct Exit {
    pub reader: u32,
    pub object: u16,
    pub name: String,
    pub direction: u8,
    /// The address of the data.
    pub address: u32,
    pub size: u16,
    pub kind: Kind,
    pub to: Option<u16>,
    /// The address of the text that is printed, in any case or if the condition does not hold.
    pub text: Option<u32>,
    pub routine: Option<u32>,
    /// All objects that the routine can return, if that is known.
    pub returns: Option<Vec<u16>>,
    pub global: Option<u8>,
    pub attribute: Option<Attribute>,
}

pub fn find(whole: &Whole, words: &Words) -> Result<Exits, Error> {
    let objects = whole.story.objects()?;
    let all = || {
        objects
            .iter()
            .flat_map(|o| o.properties.iter().map(move |p| (o, p)))
    };
    let sizes: BTreeSet<u16> = all().map(|(_, p)| p.data.len() as u16).collect();
    let mut found = Exits {
        extent: Extent::Nothing,
        missing: Vec::new(),
        readers: Vec::new(),
        directions: Vec::new(),
        exits: Vec::new(),
    };
    let most = if whole.story.layout().version == 3 {
        31
    } else {
        63
    };
    for (routine, at, number) in candidates(whole) {
        let rule = |&size: &u16| {
            let deeds = Site::new(whole, routine, at, size).deeds();
            Rule { size, deeds }
        };
        let rules: Vec<Rule> = sizes.iter().map(rule).collect();
        let mut deeds = rules.iter().flat_map(|rule| &rule.deeds);
        if !deeds.any(|deed| deed.act == Act::Enter) {
            continue;
        }
        let directions = directions(whole, words, (routine, at), &number, most);
        let mut reader = Reader {
            routine: whole.bodies[routine].address,
            at,
            rules,
        };
        let numbers: BTreeSet<u16> = directions.iter().map(|d| d.number).collect();
        let mut used = BTreeSet::new();
        for (object, property) in all().filter(|(_, p)| numbers.contains(&p.id.into())) {
            let size = property.data.len() as u16;
            used.insert(size);
            let rule = reader.rules.iter().find(|rule| rule.size == size);
            let deeds = rule.map_or(&[][..], |rule| &rule.deeds);
            found.exits.push(exit(
                whole,
                objects.len(),
                (routine, at),
                (object, property),
                deeds,
            ));
        }
        reader
            .rules
            .retain(|rule| !rule.deeds.is_empty() || used.contains(&rule.size));
        found.readers.push(reader);
        for direction in directions {
            match found
                .directions
                .iter_mut()
                .find(|d| d.number == direction.number)
            {
                Some(known) => {
                    known.by.extend(direction.by);
                    known.words.extend(direction.words);
                    known.words.sort();
                    known.words.dedup();
                }
                None => found.directions.push(direction),
            }
        }
    }
    // Code that takes the number from elsewhere can move something else than the player.
    if found.directions.is_empty() {
        let why = |reader: &Reader| {
            format!(
                "no word was found that gives the number of the property at {:x}",
                reader.at
            )
        };
        found.missing.extend(found.readers.iter().map(why));
    } else {
        found
            .readers
            .retain(|reader| found.exits.iter().any(|exit| exit.reader == reader.at));
    }
    found.directions.sort_by_key(|d| d.number);
    let unknown = found
        .exits
        .iter()
        .filter(|e| e.kind == Kind::Unknown)
        .count();
    if unknown > 0 {
        found.missing.push(format!("{unknown} exits are unknown"));
    }
    if found.readers.is_empty() {
        let why = "no code tests the size of a property with a variable number and moves an object \
                   to what is in it";
        found.missing.push(why.into());
    }
    found.extent = match (
        found.exits.is_empty() && found.readers.is_empty(),
        &found.missing[..],
    ) {
        (true, _) => Extent::Nothing,
        (_, []) => Extent::Whole,
        _ => Extent::Partial,
    };
    Ok(found)
}

/// The `get_prop_addr` whose number is not always a constant.
fn candidates<'a>(whole: &'a Whole) -> impl Iterator<Item = (usize, u32, Origins)> + 'a {
    let all = whole.bodies.iter().enumerate();
    all.flat_map(move |(routine, body)| {
        let reached = body.flow.before.keys();
        let sites = reached.filter(move |pc| body.code[pc].op == Op::GetPropAddr);
        sites.filter_map(move |&pc| {
            let number = whole.operands(routine, pc).swap_remove(1);
            let open = number.iter().any(|o| !matches!(o, Origin::Constant(_)));
            open.then_some((routine, pc, number))
        })
    })
}

/// The words that give a number. What gives something else than a property number for any word is
/// not about directions.
fn directions(
    whole: &Whole,
    words: &Words,
    (routine, at): (usize, u32),
    number: &Origins,
    most: u16,
) -> Vec<Direction> {
    let mut getters: BTreeMap<Getter, BTreeSet<u32>> = BTreeMap::new();
    let ends = whole.sources(routine, number, |place| {
        words.getter(whole, place).is_some()
    });
    for place in ends {
        if let Some((getter, insn)) = words.getter(whole, place).zip(whole.insn(place)) {
            getters.entry(getter).or_default().insert(insn.pc);
        }
    }
    let mut found: BTreeMap<u16, Direction> = BTreeMap::new();
    for (getter, by) in getters {
        let values = words.apply(whole, &getter);
        let fits = |value: &Option<u16>| value.is_some_and(|n| n <= most);
        if !values.iter().all(fits) {
            continue;
        }
        let given = words.all.iter().zip(values.into_iter().flatten());
        for (word, number) in given.filter(|&(_, number)| number != 0) {
            let new = || Direction {
                number,
                words: Vec::new(),
                by: BTreeSet::new(),
            };
            let direction = found.entry(number).or_insert_with(new);
            if !direction.words.contains(&word.text) {
                direction.words.push(word.text.clone());
            }
            direction.by.extend(&by);
        }
    }
    if found.is_empty() {
        return typed(whole, words, at, most);
    }
    found.into_values().collect()
}

/// The same by runs with each word: the number is a byte of its data if the reader gets that byte
/// for every word with which a run comes to both.
fn typed(whole: &Whole, words: &Words, at: u32, most: u16) -> Vec<Direction> {
    let mut found: BTreeMap<u16, Direction> = BTreeMap::new();
    let typed = words.typed(whole);
    let Some((typed, asked)) = typed.and_then(|typed| Some((typed, typed.asked.get(&at)?))) else {
        return Vec::new();
    };
    for (&(by, size, _), given) in &typed.data {
        let of = |text: &String| {
            let of = given.iter().filter(|(_, texts)| texts.contains(text));
            of.map(|(&number, _)| number).collect::<BTreeSet<u16>>()
        };
        let pairs = asked.iter().flat_map(|(&number, texts)| {
            let given = texts.iter().map(of).filter(|given| !given.is_empty());
            given.map(move |given| given == BTreeSet::from([number]))
        });
        let same: BTreeSet<bool> = pairs.collect();
        let fits = given.keys().all(|&number| number != 0 && number <= most);
        if size != 1 || same != BTreeSet::from([true]) || !fits {
            continue;
        }
        words.rests.get_or_init(|| ());
        for (&number, texts) in given {
            let direction = found.entry(number).or_insert_with(|| Direction {
                number,
                words: Vec::new(),
                by: BTreeSet::new(),
            });
            direction.words.extend(texts.iter().cloned());
            direction.words.sort();
            direction.words.dedup();
            direction.by.insert(by);
        }
    }
    found.into_values().collect()
}

/// What the data of a property mean by the deeds for its size.
fn exit(
    whole: &Whole,
    objects: usize,
    (routine, reader): (usize, u32),
    (object, property): (&Object, &Property),
    deeds: &[Deed],
) -> Exit {
    let data = &property.data;
    let layout = whole.story.layout();
    let byte = |at: u16| data.get(usize::from(at)).copied();
    let word = |at: u16| Some(u16::from_be_bytes([byte(at)?, byte(at + 1)?]));
    let plain = |datum| match datum {
        Datum::Byte(at) => byte(at).map(u16::from),
        Datum::Word(at) => word(at),
        _ => None,
    };
    let mut exit = Exit {
        reader,
        object: object.id,
        name: object.name.clone(),
        direction: property.id,
        address: property.address,
        size: data.len() as u16,
        kind: Kind::Unknown,
        to: None,
        text: None,
        routine: None,
        returns: None,
        global: None,
        attribute: None,
    };
    let is_object = |n: &u16| (1..=objects).contains(&usize::from(*n));
    for deed in deeds.iter().filter(|deed| deed.act == Act::Print) {
        exit.text = plain(deed.datum)
            .filter(|&n| n != 0)
            .map(|n| layout.string(n));
        let readable = exit.text.is_none_or(|at| whole.story.text(at).is_ok());
        if !readable {
            return Exit { text: None, ..exit };
        }
    }
    let ways: Vec<&Deed> = deeds.iter().filter(|deed| deed.act == Act::Enter).collect();
    let [deed, others @ ..] = &ways[..] else {
        exit.kind = exit.text.map_or(Kind::Unknown, |_| Kind::Text);
        return exit;
    };
    // Which of several ways a run takes is not known.
    if others.iter().any(|other| other.datum != deed.datum) {
        return exit;
    }
    let mut kind = match ways.iter().all(|deed| !deed.unclear.is_empty()) {
        true => Kind::Unclear,
        false => Kind::To,
    };
    let common = |test: &&(Test, bool)| others.iter().all(|other| other.tests.contains(test));
    for &(test, holds) in deed.tests.iter().filter(common) {
        match test {
            Test::Is(Datum::Variable(at), 0) if !holds => {
                exit.global = byte(at).filter(|&n| n >= super::flow::GLOBAL);
                kind = exit.global.map_or(Kind::Unclear, |_| Kind::Global);
            }
            Test::Attribute(datum, number) => {
                let object = plain(datum).filter(is_object);
                exit.attribute = object.map(|object| Attribute {
                    object,
                    number,
                    set: holds,
                });
                kind = exit.attribute.map_or(Kind::Unknown, |_| Kind::Attribute);
            }
            _ => {}
        }
    }
    match deed.datum {
        Datum::Returned { at, by } => {
            exit.routine = word(at).filter(|&n| n != 0).map(|n| layout.routine(n));
            exit.returns = exit
                .routine
                .and_then(|at| whole.constants(at, (routine, by)));
            kind = exit.routine.map_or(Kind::Unknown, |_| Kind::Routine);
        }
        datum => {
            exit.to = plain(datum).filter(is_object);
            kind = exit.to.map_or(Kind::Unknown, |_| kind);
        }
    }
    Exit { kind, ..exit }
}

/// A `get_prop_addr` whose data have a certain size, and what runs do after it.
struct Site<'a> {
    whole: &'a Whole<'a>,
    routine: usize,
    at: u32,
    flow: Flow,
}

impl<'a> Site<'a> {
    fn new(whole: &'a Whole, routine: usize, at: u32, size: u16) -> Site<'a> {
        let body = &whole.bodies[routine];
        let insn = body.code[&at];
        let (_, mut after) = body.flow.before[&at].clone().through(insn);
        after.taken.clear();
        let flow = follow(&body.code, insn.next, after, Some(Data { at, size }));
        Site {
            whole,
            routine,
            at,
            flow,
        }
    }

    fn insn(&self, pc: u32) -> &'a Insn {
        self.whole.bodies[self.routine].code[&pc]
    }

    fn operands(&self, pc: u32) -> Vec<Origins> {
        self.flow.before[&pc].clone().operands(self.insn(pc))
    }

    /// The instruction after the site that all runs have a value from, with its operands.
    fn result(&self, origins: &Origins) -> Option<(&'a Insn, Vec<Origins>)> {
        let Origin::Result(pc) = single(origins)? else {
            return None;
        };
        self.flow
            .before
            .contains_key(&pc)
            .then(|| (self.insn(pc), self.operands(pc)))
    }

    /// The offset in the data of the address that a value is.
    fn offset(&self, origins: &Origins) -> Option<u16> {
        if single(origins)? == Origin::Result(self.at) {
            return Some(0);
        }
        let (_, operands) = self
            .result(origins)
            .filter(|(insn, _)| insn.op == Op::Add)?;
        let [a, b] = &operands[..] else { return None };
        let sum = |a, b| Some(constant(a)?.wrapping_add(self.offset(b)?));
        sum(a, b).or_else(|| sum(b, a))
    }

    /// What of the data a value is, if it can be nothing else.
    fn datum(&self, origins: &Origins) -> Option<Datum> {
        let (insn, operands) = self.result(origins)?;
        match insn.op {
            Op::Loadb => {
                let at = self
                    .offset(&operands[0])?
                    .checked_add(constant(&operands[1])?)?;
                Some(Datum::Byte(at))
            }
            Op::Loadw => {
                let index = constant(&operands[1])?.checked_mul(2)?;
                let at = self.offset(&operands[0])?.checked_add(index)?;
                Some(Datum::Word(at))
            }
            Op::Load => match self.datum(&operands[0])? {
                Datum::Byte(at) => Some(Datum::Variable(at)),
                _ => None,
            },
            _ if insn.routine().is_some() => match self.datum(&operands[0])? {
                Datum::Word(at) => Some(Datum::Returned { at, by: insn.pc }),
                _ => None,
            },
            _ => None,
        }
    }

    /// Whether a value can depend on what is in the data.
    fn depends(&self, origins: &Origins) -> bool {
        let mut seen = origins.clone();
        let mut work: Vec<Origin> = seen.iter().copied().collect();
        while let Some(origin) = work.pop() {
            match origin {
                Origin::Result(pc) if pc == self.at => return true,
                Origin::Result(pc) if self.flow.before.contains_key(&pc) => {
                    let new = self.operands(pc).into_iter().flatten();
                    work.extend(new.filter(|&o| seen.insert(o)));
                }
                _ => {}
            }
        }
        false
    }

    fn deeds(&self) -> Vec<Deed> {
        let mut deeds = Vec::new();
        for (&at, state) in &self.flow.before {
            let insn = self.insn(at);
            for (place, operand) in self.operands(at).iter().enumerate() {
                let Some(datum) = self.datum(operand) else {
                    continue;
                };
                for (act, by) in acts(self.whole, insn, place) {
                    // A text is known to be one only where it is printed.
                    if act == Act::Print && (by != at || !matches!(datum, Datum::Word(_))) {
                        continue;
                    }
                    let (tests, unclear) = self.tests(state);
                    let places = [self.at, at, by].into_iter().chain(unclear.iter().copied());
                    let assumes = self.whole.assumptions(places);
                    deeds.push(Deed {
                        act,
                        datum,
                        at,
                        by,
                        tests,
                        unclear,
                        assumes,
                    });
                }
            }
        }
        deeds
    }

    /// The tests that all runs have passed that come to a state.
    fn tests(&self, state: &State) -> (Vec<(Test, bool)>, Vec<u32>) {
        let (mut tests, mut unclear) = (BTreeSet::new(), Vec::new());
        for &(pc, side) in &state.taken {
            let operands = self.operands(pc);
            let second = operands.get(1).and_then(constant);
            let test = self
                .datum(&operands[0])
                .and_then(|datum| match self.insn(pc).op {
                    Op::Jz => Some(Test::Is(datum, 0)),
                    Op::Je if operands.len() == 2 => Some(Test::Is(datum, second?)),
                    Op::TestAttr => Some(Test::Attribute(datum, second?)),
                    _ => None,
                });
            match test {
                Some(test) => drop(tests.insert((test, side))),
                None if operands.iter().any(|o| self.depends(o)) => unclear.push(pc),
                None => {}
            }
        }
        (tests.into_iter().collect(), unclear)
    }
}

fn single(origins: &Origins) -> Option<Origin> {
    origins.first().copied().filter(|_| origins.len() == 1)
}

fn constant(origins: &Origins) -> Option<u16> {
    match single(origins)? {
        Origin::Constant(n) => Some(n),
        _ => None,
    }
}

/// What an instruction does with one of its operands, itself or in the routines that it calls, and
/// where.
fn acts(whole: &Whole, insn: &Insn, place: usize) -> BTreeMap<Act, u32> {
    let mut found = BTreeMap::new();
    let mut seen = BTreeSet::new();
    let mut work = vec![(insn, place)];
    while let Some((insn, place)) = work.pop() {
        let act = match (insn.op, place) {
            (Op::InsertObj, 1) => Some(Act::Enter),
            (Op::PrintPaddr, 0) => Some(Act::Print),
            _ => None,
        };
        if let Some(act) = act {
            found.entry(act).or_insert(insn.pc);
        }
        if insn.routine().is_none() || place == 0 {
            continue;
        }
        for callee in whole
            .callees(insn)
            .into_iter()
            .filter(|&c| seen.insert((c, place)))
        {
            let body = &whole.bodies[callee];
            for (pc, state) in &body.flow.before {
                let operands = state.clone().operands(body.code[pc]);
                let given = Origin::Variable(place as u8);
                let holds = operands
                    .iter()
                    .enumerate()
                    .filter(|(_, o)| o.contains(&given));
                work.extend(holds.map(|(n, _)| (body.code[pc], n)));
            }
        }
    }
    found
}
