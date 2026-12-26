//! What a caller can see of a run.
use crate::Machine;
use std::collections::BTreeSet;

/// Hooks that a run calls. The constants select those that it calls at all.
#[allow(unused_variables)]
pub trait Observer {
    /// Call `step`.
    const STEPS: bool = false;
    /// Call `read`, `write` and `reset`.
    const MEMORY: bool = false;
    /// Call `call`, `leave`, `branch` and `random`.
    const FLOW: bool = false;
    /// Called before each instruction. False stops the run before it.
    fn step(&mut self, machine: &Machine, pc: u32) -> bool {
        true
    }
    fn read(&mut self, pc: u32, address: u32, size: u8, value: u16) {}
    fn write(&mut self, pc: u32, address: u32, size: u8, old: u16, new: u16) {}
    /// `restart` or `restore_undo` has replaced dynamic memory.
    fn reset(&mut self, pc: u32) {}
    fn call(&mut self, pc: u32, routine: u32, arguments: &[u16]) {}
    /// `throw` ends frames without a value, all but the last.
    fn leave(&mut self, pc: u32, resume: u32, value: Option<u16>) {}
    fn branch(&mut self, pc: u32, taken: bool) {}
    fn random(&mut self, pc: u32, range: i16, value: u16) {}
}

impl Observer for () {}

macro_rules! both {
    ($when:ident $name:ident($($argument:ident: $kind:ty),*)) => {
        fn $name(&mut self, $($argument: $kind),*) {
            if A::$when {
                self.0.$name($($argument),*);
            }
            if B::$when {
                self.1.$name($($argument),*);
            }
        }
    };
}

/// Both observe, and either can stop the run.
impl<A: Observer, B: Observer> Observer for (A, B) {
    const STEPS: bool = A::STEPS || B::STEPS;
    const MEMORY: bool = A::MEMORY || B::MEMORY;
    const FLOW: bool = A::FLOW || B::FLOW;
    fn step(&mut self, machine: &Machine, pc: u32) -> bool {
        let first = !A::STEPS || self.0.step(machine, pc);
        let second = !B::STEPS || self.1.step(machine, pc);
        first && second
    }
    both!(MEMORY read(pc: u32, address: u32, size: u8, value: u16));
    both!(MEMORY write(pc: u32, address: u32, size: u8, old: u16, new: u16));
    both!(MEMORY reset(pc: u32));
    both!(FLOW call(pc: u32, routine: u32, arguments: &[u16]));
    both!(FLOW leave(pc: u32, resume: u32, value: Option<u16>));
    both!(FLOW branch(pc: u32, taken: bool));
    both!(FLOW random(pc: u32, range: i16, value: u16));
}

/// A set of addresses of instructions, with a bit for each address.
#[derive(Clone, Debug, Default)]
pub struct Pcs(Vec<u64>);

impl Pcs {
    pub(crate) fn word(&self, place: usize) -> u64 {
        self.0.get(place).copied().unwrap_or(0)
    }

    #[inline]
    pub fn insert(&mut self, pc: u32) {
        let place = pc as usize / 64;
        if place >= self.0.len() {
            self.0.resize(place + 1, 0);
        }
        self.0[place] |= 1 << (pc % 64);
    }

    pub fn contains(&self, pc: u32) -> bool {
        self.word(pc as usize / 64) >> (pc % 64) & 1 != 0
    }

    pub fn len(&self) -> usize {
        self.0.iter().map(|word| word.count_ones() as usize).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.0.iter().all(|&word| word == 0)
    }

    /// The addresses in order.
    pub fn iter(&self) -> impl Iterator<Item = u32> {
        let words = (0..).step_by(64).zip(&self.0);
        words.flat_map(|(base, &word)| {
            let rest = std::iter::successors(Some(word), |w| Some(w & w.wrapping_sub(1)));
            let rest = rest.take_while(|&w| w != 0);
            rest.map(move |w| base + w.trailing_zeros())
        })
    }

    pub fn merge(&mut self, other: &Self) {
        let size = self.0.len().max(other.0.len());
        self.0.resize(size, 0);
        for (word, more) in self.0.iter_mut().zip(&other.0) {
            *word |= more;
        }
    }
}

/// From words of 64 addresses each.
impl FromIterator<u64> for Pcs {
    fn from_iter<I: IntoIterator<Item = u64>>(words: I) -> Self {
        Pcs(words.into_iter().collect())
    }
}

/// The instructions that ran and the calls that they made.
#[derive(Clone, Debug, Default)]
pub struct Coverage {
    executed: Pcs,
    calls: BTreeSet<(u32, u32)>,
}

impl Coverage {
    /// The addresses of the instructions that ran, in order.
    pub fn executed(&self) -> impl Iterator<Item = u32> {
        self.executed.iter()
    }

    /// The call sites, each with a routine that it entered.
    pub fn calls(&self) -> &BTreeSet<(u32, u32)> {
        &self.calls
    }

    pub fn merge(&mut self, other: &Self) {
        self.executed.merge(&other.executed);
        self.calls.extend(&other.calls);
    }
}

impl Observer for Coverage {
    const STEPS: bool = true;
    const FLOW: bool = true;

    fn step(&mut self, _: &Machine, pc: u32) -> bool {
        self.executed.insert(pc);
        true
    }

    fn call(&mut self, pc: u32, routine: u32, _: &[u16]) {
        self.calls.insert((pc, routine));
    }
}
