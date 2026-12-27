//! Derived exits against what happens to the player when a story gets each direction in each place.
#![allow(dead_code)]
use crate::play::{self, BUDGET, squeeze};
use dezorkify::{
    Input, Machine, Observer, Op, Operand, Snapshot, Stop, Story,
    idioms::{Attribute, Exit, Exits, Extent, Kind},
};
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};

/// How the turns ended for the exits of one kind.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tally {
    pub agree: usize,
    /// The player stayed, and what stopped them is no part of the exit.
    pub held: usize,
    /// The exit does not say enough to be wrong.
    pub open: usize,
    pub disagree: usize,
}

#[derive(Debug, Default)]
pub struct Played {
    pub places: usize,
    pub exits: BTreeSet<(u16, u8)>,
    pub kinds: BTreeMap<Kind, Tally>,
    /// Words that gave the number that was derived, and others.
    pub words: (usize, usize),
    pub others: BTreeSet<String>,
    pub wrong: Vec<String>,
}

/// What the reader of exits was asked, and what the exit rests on at that time.
struct Asked<'a> {
    story: &'a Story,
    exits: &'a Exits,
    seen: Vec<(u16, u16, Option<bool>)>,
    /// Without a player, any object that is put somewhere counts.
    player: Option<u16>,
    moved: Option<u16>,
    /// Whether the instructions that have run insert an object.
    inserts: HashMap<u32, bool>,
    /// Where the player was put first after a reader ran, which can be the same place again.
    to: Option<u16>,
    /// The routines that ran then, and whether the reader was one.
    within: Vec<u32>,
    by_reader: bool,
}

/// The first two operands of the next instruction, of which the first is on top of the stack.
pub fn operands(machine: &Machine, story: &Story, pc: u32) -> [u16; 2] {
    let mut frame = machine.frames().pop().unwrap();
    let insn = story.decode(pc).unwrap();
    [0, 1].map(|n| match insn.operands()[n] {
        Operand::Variable(0) => frame.stack.pop().unwrap(),
        Operand::Variable(n @ 1..16) => frame.locals[usize::from(n) - 1],
        Operand::Variable(n) => machine.global(n),
        operand => operand.constant().unwrap(),
    })
}

/// Whether the condition of an exit holds, if it has one that is known.
fn condition(exit: &Exit, machine: &Machine) -> Option<bool> {
    let global = exit.global.map(|n| machine.global(n) != 0);
    let has = |a: Attribute| machine.objects().attribute(a.object, a.number) == a.set;
    global.or_else(|| exit.attribute.map(has))
}

impl Observer for Asked<'_> {
    const STEPS: bool = true;
    fn step(&mut self, machine: &Machine, pc: u32) -> bool {
        let story = self.story;
        let inserts = self.inserts.entry(pc);
        let inserts = inserts.or_insert_with(|| story.decode(pc).unwrap().op == Op::InsertObj);
        if *inserts && self.to.is_none() && !self.seen.is_empty() {
            let [object, to] = operands(machine, story, pc);
            let within: Vec<u32> = machine.frames().iter().map(|frame| frame.routine).collect();
            let mut readers = self.exits.readers.iter();
            let by_reader = readers.any(|reader| within.contains(&reader.routine));
            if self.player.map_or(by_reader, |player| player == object) {
                self.moved = Some(object);
                self.to = Some(to);
                (self.within, self.by_reader) = (within, by_reader);
            }
        }
        if self.exits.readers.iter().any(|reader| reader.at == pc) {
            let [object, number] = operands(machine, story, pc);
            let exit = find(self.exits, object, number);
            let holds = exit.and_then(|exit| condition(exit, machine));
            self.seen.push((object, number, holds));
        }
        true
    }
}

fn find(exits: &Exits, object: u16, number: u16) -> Option<&Exit> {
    let mut all = exits.exits.iter();
    all.find(|e| e.object == object && u16::from(e.direction) == number)
}

fn go(machine: &mut Machine, line: &str, asked: &mut Asked) -> Option<String> {
    asked.seen.clear();
    (asked.to, asked.moved) = (None, None);
    asked.within.clear();
    machine.give(&Input::Line(line.into())).ok()?;
    let stop = machine.run(asked, BUDGET);
    let text = machine.take_output().text;
    matches!(stop, Stop::Line { .. }).then_some(text)
}

/// A machine that got these lines. A line `#N` is the key N. Where a story waits for a key and the
/// next line is none, it gets the return key.
pub fn opened(story: &[u8], lines: &[&str]) -> Option<Machine> {
    let mut machine = Machine::new(play::program(story.to_vec()), play::seeded(1));
    let mut stop = machine.run(&mut (), BUDGET);
    for line in lines.iter().map(Some).chain([None]) {
        let mut seen = BTreeSet::new();
        while let (Stop::Key { .. }, false) = (stop, line.is_some_and(|l| l.starts_with('#'))) {
            if !seen.insert(machine.take_output().text) {
                return None;
            }
            machine.give(&Input::Key(13)).unwrap();
            stop = machine.run(&mut (), BUDGET);
        }
        if let Some(&line) = line {
            let input = match line.strip_prefix('#') {
                Some(key) => Input::Key(key.parse().unwrap()),
                None => Input::Line(line.into()),
            };
            machine.give(&input).unwrap();
            stop = machine.run(&mut (), BUDGET);
        }
    }
    machine.take_output();
    Some(machine)
}

/// Give every word of a direction in every place that these lead to from the state after the lines.
pub fn play(story: &[u8], exits: &Exits, lines: &[&str], words: &[(String, u16)]) -> Played {
    let mut played = Played::default();
    if words.is_empty() {
        return played;
    }
    let read = Story::new(story.to_vec()).unwrap();
    let Some(mut machine) = opened(story, lines) else {
        return played;
    };
    let mut asked = Asked {
        story: &read,
        exits,
        seen: Vec::new(),
        player: None,
        moved: None,
        inserts: HashMap::new(),
        to: None,
        within: Vec::new(),
        by_reader: false,
    };
    let start = machine.snapshot();
    let Some(player) = player(&mut machine, &start, words, &mut asked) else {
        return played;
    };
    asked.player = Some(player);
    let mut try_all = |state: &Snapshot, played: &mut Played| {
        let mut ends = Vec::new();
        for (word, number) in words {
            machine.restore(state).unwrap();
            let text = go(&mut machine, word, &mut asked);
            if let [(object, given, holds)] = asked.seen[..] {
                match given == *number {
                    true => played.words.0 += 1,
                    false => {
                        played.words.1 += 1;
                        let what = format!("{word} is {number} and gave {given}");
                        played.others.insert(what);
                    }
                }
                if let Some(exit) = find(exits, object, given) {
                    let text = text.as_deref().unwrap_or_default();
                    // A routine can move the player itself, of which the exit says nothing.
                    let own = exit.routine.is_some_and(|at| asked.within.contains(&at));
                    // What moves the player after the reader has returned is another event.
                    let to = asked.to.filter(|_| !own && asked.by_reader);
                    judge(&read, exit, holds, to, text, played);
                }
            }
            if text.is_some() {
                ends.push((machine.objects().parent(player), machine.snapshot()));
            }
        }
        ends
    };
    let mut places = BTreeSet::new();
    let mut work = VecDeque::from([start.clone()]);
    while let Some(state) = work.pop_front() {
        for (place, state) in try_all(&state, &mut played) {
            if place != 0 && places.insert(place) {
                work.push_back(state);
            }
        }
    }
    played.places = places.len();
    let rooms: BTreeSet<u16> = exits.exits.iter().map(|e| e.object).collect();
    for room in rooms {
        if let Some(state) = placed(&read, exits, &start, player, room) {
            try_all(&state, &mut played);
        }
    }
    played
}

/// The state with the player in another place, and with the global that says so.
fn placed(
    story: &Story,
    exits: &Exits,
    start: &Snapshot,
    player: u16,
    room: u16,
) -> Option<Snapshot> {
    let mut machine = Machine::new(play::program(story.bytes().to_vec()), play::seeded(1));
    machine.restore(start).unwrap();
    let layout = story.layout();
    // The defaults, the size of an entry, where the parent, sibling and child are, and their size.
    let (defaults, size, links, width) = match layout.version {
        3 => (62, 9, 4, 1),
        _ => (126, 14, 6, 2),
    };
    let link = |id: u16, n: u32| {
        layout.objects + defaults + (u32::from(id) - 1) * size + links + n * width
    };
    let bytes = |id: u16| id.to_be_bytes()[2 - width as usize..].to_vec();
    let objects = machine.objects();
    let (old, next) = (objects.parent(player), objects.sibling(player));
    if old == 0 || old == room || room == player {
        return None;
    }
    let mut before = link(old, 2);
    let mut child = objects.child(old);
    while child != player {
        before = link(child, 1);
        child = objects.sibling(child);
    }
    let first = objects.child(room);
    let mut changes = vec![
        (before, bytes(next)),
        (link(player, 0), bytes(room)),
        (link(player, 1), bytes(first)),
        (link(room, 2), bytes(player)),
    ];
    for reader in &exits.readers {
        if let Operand::Variable(n @ 16..) = story.decode(reader.at).unwrap().operands()[0] {
            let at = layout.globals + 2 * u32::from(n - 16);
            changes.push((at, room.to_be_bytes().to_vec()));
        }
    }
    for (at, bytes) in changes {
        machine.poke(at, &bytes).unwrap();
    }
    Some(machine.snapshot())
}

/// The object that most often is the first that a reader puts somewhere.
fn player(
    machine: &mut Machine,
    start: &Snapshot,
    words: &[(String, u16)],
    asked: &mut Asked,
) -> Option<u16> {
    let mut counts: BTreeMap<u16, usize> = BTreeMap::new();
    for first in 0..words.len() {
        machine.restore(start).unwrap();
        for (word, _) in words
            .iter()
            .cycle()
            .skip(first)
            .step_by(first + 1)
            .take(words.len())
        {
            if go(machine, word, asked).is_none() {
                break;
            }
            if let Some(id) = asked.moved {
                *counts.entry(id).or_default() += 1;
            }
        }
    }
    let most = counts.into_iter().max_by_key(|&(_, count)| count);
    most.map(|(id, _)| id)
}

fn judge(
    story: &Story,
    exit: &Exit,
    holds: Option<bool>,
    to: Option<u16>,
    text: &str,
    played: &mut Played,
) {
    let known = exit.text.map(|at| squeeze(&story.text(at).unwrap().0));
    let printed = known.is_some_and(|known| squeeze(text).contains(&known));
    let tally = played.kinds.entry(exit.kind).or_default();
    let blocked = holds == Some(false) || exit.kind == Kind::Text;
    let right = match (to, &exit.returns) {
        _ if exit.kind == Kind::Unknown => None,
        (Some(_), _) if blocked => Some(false),
        (Some(to), Some(all)) => Some(all.contains(&to)),
        (Some(_), None) if exit.kind == Kind::Routine => None,
        (Some(to), None) => Some(exit.to == Some(to)),
        (None, _) if blocked && (printed || exit.text.is_none()) => Some(true),
        (None, _) => {
            tally.held += 1;
            return;
        }
    };
    played.exits.insert((exit.object, exit.direction));
    match right {
        Some(true) => tally.agree += 1,
        None => tally.open += 1,
        Some(false) => {
            tally.disagree += 1;
            let text: String = text.chars().take(300).collect();
            played
                .wrong
                .push(format!("{exit:?} {holds:?} to {to:?}: {text}"));
        }
    }
}

/// The words of all directions with their numbers.
pub fn words(exits: &Exits) -> Vec<(String, u16)> {
    let words = exits.directions.iter();
    words
        .flat_map(|d| d.words.iter().map(|word| (word.clone(), d.number)))
        .collect()
}

/// Whether nothing is said that could be wrong.
pub fn silent(exits: &Exits) -> bool {
    exits.extent == Extent::Nothing && exits.exits.is_empty() && !exits.missing.is_empty()
}

/// What was derived, and how much of it play has shown.
pub fn row(exits: &Exits, played: &Played) -> String {
    let count = |kind| exits.exits.iter().filter(|e| e.kind == kind).count();
    let sum = |of: fn(&Tally) -> usize| played.kinds.values().map(of).sum::<usize>();
    let Exits {
        extent,
        readers,
        directions,
        exits: all,
        missing,
    } = exits;
    format!(
        "{extent}, {} readers, {} directions, {} words, {} exits, {} unknown, {} places, {} exits \
         judged, {} agree, {} held, {} open, {} disagree, {} other numbers, {}",
        readers.len(),
        directions.len(),
        directions.iter().map(|d| d.words.len()).sum::<usize>(),
        all.len(),
        count(Kind::Unknown),
        played.places,
        played.exits.len(),
        sum(|t| t.agree),
        sum(|t| t.held),
        sum(|t| t.open),
        sum(|t| t.disagree),
        played.words.1,
        missing.join("; "),
    )
}
