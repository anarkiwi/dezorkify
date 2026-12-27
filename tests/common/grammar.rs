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
