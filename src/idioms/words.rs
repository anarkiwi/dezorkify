//! What the parser takes from the data of a word of the dictionary.
use super::{
    flow::{GLOBAL, Origin, Origins},
    typed::Typed,
    whole::{Place, Whole, parses},
};
use crate::{Config, Error, Machine, Op, Program, Stop, Story, Word};
use rayon::prelude::*;
use std::{collections::BTreeSet, sync::OnceLock};

/// How code gets a number from a word.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Getter {
    /// A routine called with the word and constants, of which the word is one of the arguments.
    Call {
        routine: u16,
        arguments: Vec<Option<u16>>,
    },
    /// The byte at an offset from the word.
    Byte(u16),
}

/// The words of a story, and the tables that input fills with their addresses.
pub struct Words {
    pub all: Vec<Word>,
    tables: BTreeSet<Origin>,
    typed: OnceLock<Option<Typed>>,
    /// Set if something that was found rests on these runs.
    pub rests: OnceLock<()>,
}

/// More than a routine needs that takes a number out of a word.
const BUDGET: u64 = 10_000;

impl Words {
    pub fn new(whole: &Whole) -> Result<Words, Error> {
        let mut tables = BTreeSet::new();
        for (routine, body) in whole.bodies.iter().enumerate() {
            for (&pc, insn) in &body.code {
                if let Some(place) = parses(insn) {
                    let operands = whole.operands(routine, pc);
                    tables.extend(bases(whole, routine, &operands[place]));
                }
            }
        }
        tables.remove(&Origin::Constant(0));
        let all = whole.story.dictionary()?;
        Ok(Words {
            all,
            tables,
            typed: OnceLock::new(),
            rests: OnceLock::new(),
        })
    }

    /// What runs with each word show, if the story reads a line.
    pub fn typed(&self, whole: &Whole) -> Option<&Typed> {
        let typed = self.typed.get_or_init(|| Typed::new(whole, &self.all));
        typed.as_ref()
    }

    /// The same, if something has asked for it before.
    pub fn known(&self) -> Option<&Typed> {
        self.typed.get()?.as_ref()
    }

    /// Whether a value is a word that was read from a table of input.
    pub fn is_word(&self, whole: &Whole, (routine, origin): Place) -> bool {
        let Some(insn) = whole.insn((routine, origin)) else {
            return false;
        };
        insn.op == Op::Loadw && {
            let operands = whole.operands(routine, insn.pc);
            let from = bases(whole, routine, &operands[0]);
            !from.is_disjoint(&self.tables)
        }
    }

    fn can_be_word(&self, whole: &Whole, routine: usize, origins: &Origins) -> bool {
        let ends = whole.sources(routine, origins, |place| self.is_word(whole, place));
        ends.into_iter().any(|place| self.is_word(whole, place))
    }

    /// How an instruction gets its result from a word, if it does.
    pub fn getter(&self, whole: &Whole, place: Place) -> Option<Getter> {
        let insn = whole.insn(place)?;
        let operands = whole.operands(place.0, insn.pc);
        let single = |origins: &Origins| match origins.first() {
            Some(&Origin::Constant(n)) if origins.len() == 1 => Some(n),
            _ => None,
        };
        let constants: Vec<Option<u16>> = operands.iter().map(single).collect();
        let is_word = |n: usize| self.can_be_word(whole, place.0, &operands[n]);
        if insn.op == Op::Loadb {
            let offset = constants[1]?;
            return is_word(0).then_some(Getter::Byte(offset));
        }
        let routine = insn.routine()?.constant()?;
        let mut open = (1..operands.len()).filter(|&n| constants[n].is_none());
        let word = open.next().filter(|_| open.next().is_none())?;
        let arguments = constants[1..].to_vec();
        is_word(word).then_some(Getter::Call { routine, arguments })
    }

    /// What a getter gives for each word, if it gives anything.
    pub fn apply(&self, whole: &Whole, getter: &Getter) -> Vec<Option<u16>> {
        let get = |word: &Word| match getter {
            Getter::Byte(offset) => {
                let byte = whole.memory().byte(word.address + u32::from(*offset));
                byte.ok().map(u16::from)
            }
            Getter::Call { routine, arguments } => {
                let given = arguments.iter().map(|a| a.unwrap_or(word.address as u16));
                call(whole.story, *routine, &given.collect::<Vec<_>>())
            }
        };
        self.all.par_iter().map(get).collect()
    }
}

/// The globals and constants that an address comes from through arguments and results.
fn bases(whole: &Whole, routine: usize, origins: &Origins) -> BTreeSet<Origin> {
    let end = |(_, origin): Place| matches!(origin, Origin::Variable(GLOBAL..));
    let ends = whole.sources(routine, origins, end).into_iter();
    let known = |origin: &Origin| !matches!(origin, Origin::Result(_));
    ends.map(|(_, origin)| origin).filter(known).collect()
}

/// What a routine returns if the story calls it before anything else.
fn call(story: &Story, routine: u16, arguments: &[u16]) -> Option<u16> {
    const RESULT: u8 = GLOBAL;
    if arguments.len() > 3 {
        return None;
    }
    let types = (0x3f_u16 >> (2 * arguments.len())) as u8;
    // call_vs routine arguments -> RESULT; quit
    let mut code = vec![0xe0, types];
    code.extend(
        [routine]
            .iter()
            .chain(arguments)
            .flat_map(|n| n.to_be_bytes()),
    );
    code.extend([RESULT, 0xba]);
    let mut bytes = story.bytes().to_vec();
    let at = story.layout().initial_pc as usize;
    bytes.get_mut(at..at + code.len())?.copy_from_slice(&code);
    let program = Program::uncached(Story::new(bytes).ok()?);
    let mut machine = Machine::new(program, Config::default());
    let stop = machine.run(&mut (), BUDGET);
    (stop == Stop::Quit).then(|| machine.global(RESULT))
}
