//! What a story takes from the data of a word when that word is all that the player types.
use super::{flow::GLOBAL, whole::Whole};
use crate::{Config, Input, Machine, Observer, Op, Operand, Program, Snapshot, Stop, Story, Word};
use rayon::prelude::*;
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    ops::Range,
    sync::Arc,
};

/// The words for each number.
pub type Texts = BTreeMap<u16, BTreeSet<String>>;

/// What the runs did, over all words.
#[derive(Debug, Default)]
pub struct Typed {
    /// The numbers that each instruction loads from the data of words, by their size and their
    /// offset from the word.
    pub data: BTreeMap<(u32, u8, u16), Texts>,
    /// The instructions that load the addresses of words.
    pub loads: BTreeSet<u32>,
    /// The words that each word stands for, itself and those that its data lead to.
    pub words: Texts,
    /// The numbers of properties that each `get_prop_addr` gets.
    pub asked: BTreeMap<u32, Texts>,
}

/// More than a story needs from one input to the next.
const BUDGET: u64 = 50_000_000;

/// More states than the keys before the first line lead to.
const STATES: usize = 1 << 10;

/// The run for one word.
struct Run<'a> {
    words: &'a BTreeMap<u32, Range<u32>>,
    /// The operand with the number, and how many values above it another operand takes.
    asks: &'a BTreeMap<u32, (Operand, usize)>,
    /// The words that this one stands for.
    stands: BTreeSet<u32>,
    data: BTreeSet<((u32, u8, u16), u16)>,
    loads: BTreeSet<u32>,
    asked: BTreeSet<(u32, u16)>,
}

impl Observer for Run<'_> {
    const STEPS: bool = true;
    const MEMORY: bool = true;

    fn step(&mut self, machine: &Machine, pc: u32) -> bool {
        if let Some(&(number, above)) = self.asks.get(&pc) {
            let frame = machine.frames().pop();
            let number = frame.and_then(|frame| match number {
                Operand::Variable(0) => frame.stack.iter().rev().nth(above).copied(),
                Operand::Variable(n @ 1..GLOBAL) => frame.locals.get(usize::from(n) - 1).copied(),
                Operand::Variable(n) => Some(machine.global(n)),
                known => known.constant(),
            });
            self.asked.extend(number.map(|number| (pc, number)));
        }
        true
    }

    fn read(&mut self, pc: u32, address: u32, size: u8, value: u16) {
        if size == 2 && self.stands.contains(&value.into()) {
            self.loads.insert(pc);
        }
        let mut of = self
            .stands
            .iter()
            .filter(|word| self.words[word].contains(&address));
        if let Some(&word) = of.next() {
            self.data
                .insert(((pc, size, (address - word) as u16), value));
            if size == 2 && self.words.contains_key(&value.into()) {
                self.stands.insert(value.into());
            }
        }
    }
}

/// The nearest state in which a story reads a line, with keys where it waits for them. Of the keys
/// that a story answers alike in a state, one stands for all.
fn start(program: Arc<Program>) -> Option<Snapshot> {
    let mut machine = Machine::new(program, Config::default());
    let first = machine.run(&mut (), BUDGET);
    let mut work = VecDeque::from([(machine.snapshot(), first)]);
    for _ in 0..STATES {
        let (state, stop) = work.pop_front()?;
        match stop {
            Stop::Line { .. } => return Some(state),
            Stop::Key { .. } => {}
            _ => continue,
        }
        let mut answers = Vec::new();
        for key in b"\r ".iter().copied().chain(b'a'..=b'z') {
            machine.restore(&state).ok()?;
            machine.take_output();
            machine.give(&Input::Key(key)).ok()?;
            let answer = (machine.run(&mut (), BUDGET), machine.take_output());
            if !answers.contains(&answer) {
                work.push_back((machine.snapshot(), answer.0));
                answers.push(answer);
            }
        }
    }
    None
}

impl Typed {
    /// Type each word at the first line that the story reads.
    pub fn new(whole: &Whole, all: &[Word]) -> Option<Typed> {
        let story = Story::new(whole.story.bytes().to_vec()).ok()?;
        let program = Program::uncached(story);
        let state = start(program.clone())?;
        let letters = match whole.story.layout().version {
            3 => 4,
            _ => 6,
        };
        let words = all.iter().map(|word| {
            let end = word.address + letters + word.data.len() as u32;
            (word.address, word.address..end)
        });
        let words = words.collect();
        let code = whole.bodies.iter().flat_map(|body| &body.code);
        let asks = code.filter(|(_, insn)| insn.op == Op::GetPropAddr);
        let asks = asks.map(|(&pc, insn)| {
            let [object, number] = [0, 1].map(|n| insn.operands()[n]);
            (pc, (number, usize::from(object == Operand::Variable(0))))
        });
        let asks = asks.collect();
        let run = |word: &Word| {
            let mut machine = Machine::new(program.clone(), Config::default());
            machine.restore(&state).ok()?;
            machine.give(&Input::Line(word.text.clone())).ok()?;
            let mut run = Run {
                words: &words,
                asks: &asks,
                stands: BTreeSet::from([word.address]),
                data: BTreeSet::new(),
                loads: BTreeSet::new(),
                asked: BTreeSet::new(),
            };
            machine.run(&mut run, BUDGET);
            Some((word.text.clone(), run))
        };
        let runs: Vec<_> = all.par_iter().filter_map(run).collect();
        let mut typed = Typed::default();
        for (text, run) in runs {
            let give = |texts: &mut Texts, number: u16| {
                texts.entry(number).or_default().insert(text.clone());
            };
            for (place, number) in run.data {
                give(typed.data.entry(place).or_default(), number);
            }
            for (pc, number) in run.asked {
                give(typed.asked.entry(pc).or_default(), number);
            }
            for word in run.stands {
                give(&mut typed.words, word as u16);
            }
            typed.loads.extend(run.loads);
        }
        Some(typed)
    }
}
