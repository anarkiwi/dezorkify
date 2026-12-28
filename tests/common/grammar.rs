//! Derived lines against what a story does with a command that is made from each of them.
#![allow(dead_code)]
use crate::{
    exits::{opened, operands},
    play::BUDGET,
};
use dezorkify::{
    Input, Machine, Observer, Operand, Snapshot, Story,
    idioms::{Grammar, Line, Verb},
};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Default)]
pub struct Played {
    /// The words that stand for objects.
    pub nouns: Vec<String>,
    pub turns: usize,
    /// The number that the parser took is that of the line.
    pub agree: usize,
    /// It took none, or only another one before it knew the whole command, as something else ended
    /// it.
    pub held: BTreeMap<String, usize>,
    /// The parser had other prepositions than the command was made with, and took a line with these.
    pub other: BTreeSet<String>,
    /// The forms that were taken at least once, and all.
    pub forms: (usize, usize),
    /// The first routine that ran for an action is that of the line, or of another action that code
    /// put in its place.
    pub acted: usize,
    pub replaced: BTreeSet<String>,
    pub wrong: Vec<String>,
}

/// What the parser and the code that runs actions did in a turn.
struct Asked<'a> {
    story: &'a Story,
    grammar: &'a Grammar,
    /// The addresses of the numbers that were read.
    taken: Vec<u32>,
    /// Whether the parser also takes lines before it knows the whole command. Then the last one
    /// before an action runs is that of the command.
    ahead: bool,
    /// The numbers of prepositions that the parser had then, for each place.
    had: Vec<(usize, u16)>,
    /// The place of the table, the number, and the first routine that a call of the table gets
    /// after that.
    acts: Vec<(usize, u16, Option<u32>)>,
}

impl Observer for Asked<'_> {
    const STEPS: bool = true;
    fn step(&mut self, machine: &Machine, pc: u32) -> bool {
        let choices = &self.grammar.choices;
        let known = self.ahead && !self.acts.is_empty();
        if !known && choices.iter().any(|choice| choice.actions.contains(&pc)) {
            let [base, offset] = operands(machine, self.story, pc);
            self.taken.push(base.wrapping_add(offset).into());
            let word = |at: u32| {
                let at = at as usize;
                u16::from_be_bytes([machine.memory()[at], machine.memory()[at + 1]])
            };
            let kept = choices.iter().flat_map(|choice| (1..).zip(&choice.kept));
            let had = kept.filter_map(|(place, all)| Some((place, word(*all.first()?))));
            self.had = had.filter(|&(_, number)| number != 0).collect();
        }
        let tables = &self.grammar.tables;
        if let Some(n) = tables.iter().position(|table| table.at == pc) {
            let [_, number] = operands(machine, self.story, pc);
            self.acts.push((n, number, None));
        }
        if let Some(act) = self.acts.last_mut().filter(|act| act.2.is_none())
            && tables[act.0].by.contains(&pc)
        {
            let insn = self.story.decode(pc).unwrap();
            let mut frame = machine.frames().pop().unwrap();
            let packed = match insn.operands()[0] {
                Operand::Variable(0) => frame.stack.pop().unwrap(),
                Operand::Variable(n @ 1..16) => frame.locals[usize::from(n) - 1],
                operand => panic!("{operand:?} is no routine of a table"),
            };
            act.2 = Some(self.story.layout().routine(packed));
        }
        true
    }
}

fn say(machine: &mut Machine, state: &Snapshot, line: &str, asked: &mut Asked) -> String {
    machine.restore(state).unwrap();
    asked.taken.clear();
    asked.acts.clear();
    if let Err(error) = machine.give(&Input::Line(line.into())) {
        return format!("{error:?}");
    }
    machine.run(asked, BUDGET);
    machine.take_output().text
}

type Form = (u16, Vec<(usize, u16)>);

fn form(line: &Line) -> Form {
    let prepositions = line.prepositions.iter().map(|p| (p.place, p.number));
    (line.objects.unwrap(), prepositions.collect())
}

/// The nth command of a line: the verb, and for each place the preposition and an object.
fn command(verb: &Verb, line: &Line, n: usize, nouns: &[String]) -> Option<String> {
    let mut words = vec![verb.words.get(n % verb.words.len())?.clone()];
    let objects = usize::from(line.objects?);
    let last = line.prepositions.iter().map(|p| p.place).max();
    for place in 1..=objects.max(last.unwrap_or(0)) {
        let mut all = line.prepositions.iter().filter(|p| p.place == place);
        if let Some(preposition) = all.next() {
            words.push(
                preposition
                    .words
                    .get(n % preposition.words.len().max(1))?
                    .clone(),
            );
        }
        if place <= objects {
            // Without a word between them, a second noun has to be another object.
            let apart = line.prepositions.iter().any(|p| p.place == place);
            let noun = nouns.get(place - 1).or(nouns.first().filter(|_| apart));
            words.push(noun?.clone());
        }
    }
    Some(words.join(" "))
}

/// Two words that are neither verbs nor prepositions and with which a command comes to its action.
/// They stand for two objects: a verb whose lines have at most one does not take both.
fn nouns(
    machine: &mut Machine,
    start: &Snapshot,
    grammar: &Grammar,
    asked: &mut Asked,
) -> Vec<String> {
    let verbs = grammar.verbs.iter();
    let lines = || grammar.verbs.iter().flat_map(|verb| &verb.lines);
    let prepositions = lines().flat_map(|line| &line.prepositions);
    let used: BTreeSet<&String> = verbs
        .flat_map(|verb| &verb.words)
        .chain(prepositions.flat_map(|p| &p.words))
        .collect();
    let words = asked.story.dictionary().unwrap();
    let words: Vec<String> = words.into_iter().map(|word| word.text).collect();
    let mut counts: BTreeMap<&String, usize> = BTreeMap::new();
    let plain = |verb: &&Verb| verb.lines.iter().any(|line| form(line) == (1, vec![]));
    for verb in grammar.verbs.iter().filter(plain).take(8) {
        for word in words.iter().filter(|word| !used.contains(word)) {
            say(machine, start, &format!("{} {word}", verb.words[0]), asked);
            if !asked.taken.is_empty() && !asked.acts.is_empty() {
                *counts.entry(word).or_default() += 1;
            }
        }
    }
    let mut all: Vec<_> = counts.into_iter().collect();
    all.sort_by_key(|&(_, count)| std::cmp::Reverse(count));
    let all: Vec<&String> = all.into_iter().map(|(word, _)| word).collect();
    let one = |verb: &&Verb| verb.lines.iter().all(|line| line.objects.unwrap() < 2);
    let mut verbs = grammar.verbs.iter().filter(plain).filter(one);
    let verb = verbs.next().map(|verb| &verb.words[0]);
    for (n, second) in all.iter().enumerate() {
        for first in &all[..n] {
            let command = verb.map(|verb| format!("{verb} {first} {second}"));
            say(machine, start, &command.unwrap_or_default(), asked);
            if asked.taken.is_empty() {
                return vec![first.to_string(), second.to_string()];
            }
        }
    }
    all.into_iter().take(1).cloned().collect()
}

pub fn play(story: &[u8], grammar: &Grammar, lines: &[&str]) -> Played {
    let mut played = Played::default();
    let read = Story::new(story.to_vec()).unwrap();
    let Some(mut machine) = opened(story, lines).filter(|_| !grammar.verbs.is_empty()) else {
        return played;
    };
    let mut asked = Asked {
        story: &read,
        grammar,
        taken: Vec::new(),
        ahead: grammar.choices.iter().any(|choice| choice.table.is_none()),
        had: Vec::new(),
        acts: Vec::new(),
    };
    let start = machine.snapshot();
    played.nouns = nouns(&mut machine, &start, grammar, &mut asked);
    for verb in &grammar.verbs {
        let mut forms = BTreeSet::new();
        for line in &verb.lines {
            // The parser takes the first line that fits.
            if !forms.insert(form(line)) {
                continue;
            }
            played.forms.1 += 1;
            let mut taken = false;
            for n in 0..verb.words.len() {
                let Some(command) = command(verb, line, n, &played.nouns) else {
                    continue;
                };
                let text = say(&mut machine, &start, &command, &mut asked);
                played.turns += 1;
                let last = asked.taken.last().filter(|_| asked.ahead);
                let open = asked.ahead && asked.acts.is_empty();
                let at = last.or(asked.taken.first()).copied();
                let Some(at) = at.filter(|&at| at == line.at || !open) else {
                    let text: String = text.chars().take(24).collect();
                    *played.held.entry(text).or_default() += 1;
                    continue;
                };
                let mut lines = verb.lines.iter();
                let had = lines.find(|line| line.at == at).map(form);
                if had.is_some_and(|had| had.1 == asked.had && had.1 != form(line).1) {
                    played.other.insert(command);
                    continue;
                }
                if at != line.at {
                    let text: String = text.chars().take(200).collect();
                    played
                        .wrong
                        .push(format!("{command}: {line:?} took {at:x}: {text}"));
                    continue;
                }
                played.agree += 1;
                taken = true;
                let Some(&(_, number, _)) = asked.acts.first() else {
                    continue;
                };
                if number != line.action {
                    let what = format!("{command}: {} by {number}", line.action);
                    played.replaced.insert(what);
                    continue;
                }
                // What is called next is something else if a table has nothing for the action.
                let mut acts = asked.acts.iter().filter(|act| act.1 == number);
                let other =
                    acts.find(|act| line.routines[act.0].is_some_and(|at| act.2 != Some(at)));
                match other {
                    Some(act) => played
                        .wrong
                        .push(format!("{command}: {line:?} ran {act:x?}")),
                    None => played.acted += 1,
                }
            }
            played.forms.0 += usize::from(taken);
        }
    }
    played
}

/// What was derived, and how much of it play has shown.
pub fn row(grammar: &Grammar, played: &Played) -> String {
    let lines = grammar
        .verbs
        .iter()
        .map(|verb| verb.lines.len())
        .sum::<usize>();
    let words = grammar
        .verbs
        .iter()
        .map(|verb| verb.words.len())
        .sum::<usize>();
    format!(
        "{}, {} verbs, {words} words, {lines} lines, {} turns, {} agree, {} held, {} of {} forms \
         taken, {} ran, {} replaced, {} other forms, {} disagree, nouns {:?}, {}",
        grammar.extent,
        grammar.verbs.len(),
        played.turns,
        played.agree,
        played.held.values().sum::<usize>(),
        played.forms.0,
        played.forms.1,
        played.acted,
        played.replaced.len(),
        played.other.len(),
        played.wrong.len(),
        played.nouns,
        grammar.missing.join("; "),
    )
}

/// The attributes that the parser gives to `test_attr` when it looks for an object itself.
#[derive(Debug, Default)]
pub struct Wants {
    /// All derived attributes with their numbers, those whose byte was read, and those whose number
    /// a test got after that.
    pub all: BTreeMap<u32, u16>,
    pub read: BTreeSet<u32>,
    pub seen: BTreeSet<u32>,
    pub tests: usize,
    pub wrong: BTreeSet<String>,
}

/// What a turn reads of the derived attributes, and what tests of a number that varies get.
struct Looks<'a> {
    story: &'a Story,
    /// The place and the number of the attribute at each address.
    known: &'a BTreeMap<u32, (Option<usize>, u16)>,
    /// The loads of the routines of actions. From the first one on the parser is done.
    acts: BTreeSet<u32>,
    done: bool,
    /// The tests that can consume a number from a line.
    tests: BTreeSet<u32>,
    /// Each address that was read, with the first test after that and the number that it got.
    looks: Vec<(u32, Option<(u32, u16)>)>,
}

impl Observer for Looks<'_> {
    const STEPS: bool = true;
    const MEMORY: bool = true;

    fn step(&mut self, machine: &Machine, pc: u32) -> bool {
        self.done |= self.acts.contains(&pc);
        if self.done {
            return true;
        }
        let story = self.story;
        if self.tests.contains(&pc)
            && let Some(look) = self.looks.last_mut()
        {
            look.1
                .get_or_insert_with(|| (pc, operands(machine, story, pc)[1]));
        }
        true
    }

    fn read(&mut self, _: u32, address: u32, size: u8, _: u16) {
        if size == 1 && !self.done && self.known.contains_key(&address) {
            self.looks.push((address, None));
        }
    }
}

/// Give each line without its last object, for which the parser then looks.
pub fn wants(story: &[u8], grammar: &Grammar, lines: &[&str], nouns: &[String]) -> Wants {
    let mut wants = Wants::default();
    let all = || grammar.verbs.iter().flat_map(|verb| &verb.lines);
    let known = all().flat_map(|line| &line.attributes);
    let known: BTreeMap<_, _> = known.map(|a| (a.at, (a.place, a.number))).collect();
    let read = Story::new(story.to_vec()).unwrap();
    let Some(mut machine) = opened(story, lines).filter(|_| !known.is_empty()) else {
        return wants;
    };
    wants.all = known.iter().map(|(&at, known)| (at, known.1)).collect();
    let mut looks = Looks {
        story: &read,
        known: &known,
        acts: grammar.tables.iter().map(|table| table.at).collect(),
        done: false,
        tests: grammar
            .choices
            .iter()
            .flat_map(|choice| choice.attribute_tests.iter().copied())
            .collect(),
        looks: Vec::new(),
    };
    let start = machine.snapshot();
    let mut commands = BTreeSet::new();
    for verb in &grammar.verbs {
        for line in verb.lines.iter().filter(|line| !line.attributes.is_empty()) {
            for given in 0..usize::from(line.objects.unwrap()) {
                let mut words = vec![verb.words[0].clone()];
                for place in 1..=given + 1 {
                    let mut all = line.prepositions.iter().filter(|p| p.place == place);
                    words.extend(all.next().and_then(|p| p.words.first().cloned()));
                    words.extend(nouns.get(place - 1).filter(|_| place <= given).cloned());
                }
                commands.insert((words.join(" "), given + 1));
            }
        }
    }
    for (command, missing) in commands {
        machine.restore(&start).unwrap();
        looks.looks.clear();
        looks.done = false;
        if machine.give(&Input::Line(command.clone())).is_err() {
            continue;
        }
        machine.run(&mut looks, BUDGET);
        // A parser may continue to a second omitted noun in the same command.
        let mut next = missing;
        for (at, test) in &looks.looks {
            let (place, number) = known[at];
            wants.read.insert(*at);
            if let &Some((pc, got)) = test {
                wants.tests += 1;
                if got == number && place.is_some_and(|place| (missing..=next).contains(&place)) {
                    wants.seen.insert(*at);
                    next = next.max(place.unwrap() + 1);
                } else {
                    let what =
                        format!("{command}: {at:x} is {number} for {place:?}, {pc:x} got {got}");
                    wants.wrong.insert(what);
                }
            }
        }
    }
    wants
}

impl std::fmt::Display for Wants {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        for zero in [false, true] {
            let of = |at: &&u32| (self.all[*at] == 0) == zero;
            let [all, read, seen] = [
                self.all.keys().filter(of).count(),
                self.read.iter().filter(of).count(),
                self.seen.iter().filter(of).count(),
            ];
            let name = if zero { ", attribute 0" } else { "attributes" };
            write!(f, "{name}: {seen} tested, {read} read, {all} derived")?;
        }
        write!(f, ", {} tests, {} disagree", self.tests, self.wrong.len())
    }
}
