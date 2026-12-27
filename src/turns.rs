//! Batches of turns that can stop at a goal, find new instructions and be cancelled.
use crate::{
    Config, InputError, Job, Machine, Observer, Output, Pcs, Program, Snapshot, Stop,
    batch::{each, prepare},
};
use std::{
    ops::Range,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
    },
};

/// What a run looks for. It stops after the instruction that meets it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Goal {
    /// The word at an address becomes a value: an instruction left it so, and it was another one
    /// before that instruction.
    Word { address: u32, value: u16 },
    /// Bytes at any of these addresses differ from those at the start of the run.
    Changed(Vec<Range<u32>>),
    /// The instruction at an address is next. A run without an input that starts there goes on.
    At(u32),
}

impl Goal {
    /// The addresses in memory that it depends on.
    fn ranges(&self) -> &[Range<u32>] {
        match self {
            Goal::Changed(ranges) => ranges,
            Goal::Word { .. } | Goal::At(_) => &[],
        }
    }

    fn depends_on(&self, address: u32) -> bool {
        match self {
            Goal::Word { address: word, .. } => address.wrapping_sub(*word) < 2,
            Goal::Changed(ranges) => ranges.iter().any(|r| r.contains(&address)),
            Goal::At(_) => false,
        }
    }
}

/// How to run a batch.
pub struct Plan<'a> {
    pub config: &'a Config,
    /// The most instructions of each job.
    pub budget: u64,
    pub goal: Option<&'a Goal>,
    /// The instructions that are not new.
    pub known: Option<&'a Pcs>,
    /// Setting it ends the batch soon.
    pub cancel: &'a AtomicBool,
}

/// What came of a job.
#[derive(Clone, Debug)]
pub struct Row {
    /// `Stop::Observer` when the goal is met. A job whose input does not fit does not run.
    pub stop: Result<Stop, InputError>,
    /// After the run, or as it was.
    pub snapshot: Snapshot,
    pub output: Output,
    /// The address of the next instruction, or of the pending input instruction.
    pub pc: u32,
    pub steps: u64,
    /// The results of `random` with a positive range.
    pub draws: u64,
    /// The number of instructions that are not in `Plan::known`.
    pub fresh: u32,
}

/// What came of a batch.
pub struct Turns {
    /// In the order of the jobs.
    pub rows: Vec<Row>,
    /// The instructions that are not in `Plan::known`.
    pub fresh: Pcs,
}

/// An observer that a worker keeps for all of its jobs.
trait Eye: Observer {
    /// A job begins. `goes_on` tells that it has no input.
    fn begin(&mut self, _machine: &Machine, _goes_on: bool) {}
    fn met(&self, _machine: &Machine) -> bool {
        false
    }
    /// The job is over. Add what is new, and return how much that is.
    fn end(&mut self, _known: &Pcs, _fresh: &[AtomicU64]) -> u32 {
        0
    }
}

impl Eye for () {}

/// Looks for a goal, notes the instructions, or both.
struct Watch<'a, const GOAL: bool, const PCS: bool> {
    goal: &'a Goal,
    /// Whether an instruction has written what the goal depends on.
    check: bool,
    /// Whether the next instruction cannot be the goal.
    passes: bool,
    /// Whether the word of the goal had its value when it was last looked at.
    had: bool,
    /// What the ranges of the goal held at the start.
    before: Vec<u8>,
    seen: Vec<u64>,
    /// The places in `seen` that are not 0.
    places: Vec<u32>,
}

/// The bytes of the ranges.
fn bytes<'a>(memory: &'a [u8], ranges: &'a [Range<u32>]) -> impl Iterator<Item = u8> + 'a {
    let part = |r: &Range<u32>| {
        let end = memory.len().min(r.end as usize);
        &memory[end.min(r.start as usize)..end]
    };
    ranges.iter().flat_map(part).copied()
}

impl<const GOAL: bool, const PCS: bool> Watch<'_, GOAL, PCS> {
    fn holds(&self, machine: &Machine) -> bool {
        let memory = machine.memory();
        match self.goal {
            Goal::Word { address, value } => {
                let word = memory.get(*address as usize..*address as usize + 2);
                word == Some(&value.to_be_bytes()[..])
            }
            Goal::Changed(ranges) => !bytes(memory, ranges).eq(self.before.iter().copied()),
            Goal::At(_) => false,
        }
    }
}

impl<const GOAL: bool, const PCS: bool> Observer for Watch<'_, GOAL, PCS> {
    const STEPS: bool = GOAL || PCS;
    const MEMORY: bool = GOAL;

    #[inline(always)]
    fn step(&mut self, machine: &Machine, pc: u32) -> bool {
        if GOAL {
            let passes = std::mem::take(&mut self.passes);
            if *self.goal == Goal::At(pc) && !passes {
                return false;
            }
            if std::mem::take(&mut self.check) {
                let holds = self.holds(machine);
                if holds && !self.had {
                    return false;
                }
                self.had = holds;
            }
        }
        if PCS {
            let place = pc as usize / 64;
            if place >= self.seen.len() {
                self.seen.resize(place + 1, 0);
            }
            if self.seen[place] == 0 {
                self.places.push(place as u32);
            }
            self.seen[place] |= 1 << (pc % 64);
        }
        true
    }

    #[inline(always)]
    fn write(&mut self, _: u32, address: u32, size: u8, _: u16, _: u16) {
        let mut written = address..address + u32::from(size);
        self.check |= written.any(|at| self.goal.depends_on(at));
    }

    fn reset(&mut self, _: u32) {
        self.check = true;
    }
}

impl<const GOAL: bool, const PCS: bool> Eye for Watch<'_, GOAL, PCS> {
    fn begin(&mut self, machine: &Machine, goes_on: bool) {
        (self.check, self.passes) = (false, goes_on);
        self.before.clear();
        let before = bytes(machine.memory(), self.goal.ranges());
        self.before.extend(before);
        self.had = self.holds(machine);
    }

    fn met(&self, machine: &Machine) -> bool {
        let next = *self.goal == Goal::At(machine.pc()) && !self.passes;
        GOAL && (next || self.check && !self.had && self.holds(machine))
    }

    fn end(&mut self, known: &Pcs, fresh: &[AtomicU64]) -> u32 {
        let mut count = 0;
        for place in self.places.drain(..) {
            let place = place as usize;
            let new = std::mem::take(&mut self.seen[place]) & !known.word(place);
            if new != 0 {
                fresh[place].fetch_or(new, Relaxed);
                count += new.count_ones();
            }
        }
        count
    }
}

/// Change bytes of dynamic memory in each snapshot. The values of a snapshot are in the order of
/// the addresses.
pub fn poke_all<'a>(
    program: &Arc<Program>,
    config: &Config,
    snapshots: &[Snapshot],
    addresses: &[u32],
    values: impl Fn(usize) -> &'a [u8] + Sync,
) -> Result<Vec<Snapshot>, InputError> {
    let machine = || Machine::new(program.clone(), config.clone());
    let poke = |machine: &mut Machine, place: usize| {
        machine.restore(&snapshots[place])?;
        for (&address, value) in addresses.iter().zip(values(place)) {
            machine.poke(address, std::slice::from_ref(value))?;
        }
        Ok(machine.snapshot())
    };
    each(snapshots.len(), machine, poke)
}

/// The instructions between two looks at `Plan::cancel`.
const SLICE: u64 = 1 << 22;

/// Run as many jobs as `count` on the threads of the pool. A job that has no input while its
/// snapshot waits for one is refused. None if the batch was cancelled.
pub fn run_turns<'a>(
    program: &Arc<Program>,
    plan: &Plan,
    count: usize,
    job: impl Fn(usize) -> Job<'a> + Sync,
) -> Option<Turns> {
    let none = Goal::At(u32::MAX);
    let goal = plan.goal.unwrap_or(&none);
    match (plan.goal.is_some(), plan.known.is_some()) {
        (false, false) => run_with(program, plan, count, job, || ()),
        (true, false) => run_with(program, plan, count, job, || watch::<true, false>(goal)),
        (false, true) => run_with(program, plan, count, job, || watch::<false, true>(goal)),
        (true, true) => run_with(program, plan, count, job, || watch::<true, true>(goal)),
    }
}

fn watch<const GOAL: bool, const PCS: bool>(goal: &Goal) -> Watch<'_, GOAL, PCS> {
    Watch {
        goal,
        check: false,
        passes: false,
        had: false,
        before: Vec::new(),
        seen: Vec::new(),
        places: Vec::new(),
    }
}

fn run_with<'a, E: Eye + Send>(
    program: &Arc<Program>,
    plan: &Plan,
    count: usize,
    job: impl Fn(usize) -> Job<'a> + Sync,
    eye: impl Fn() -> E + Sync + Send,
) -> Option<Turns> {
    let none = Pcs::default();
    let known = plan.known.unwrap_or(&none);
    let words = match plan.known {
        Some(_) => program.story().bytes().len() / 64 + 1,
        None => 0,
    };
    let fresh: Vec<AtomicU64> = (0..words).map(|_| AtomicU64::new(0)).collect();
    let worker = || (Machine::new(program.clone(), plan.config.clone()), eye());
    let run = |(machine, eye): &mut (Machine, E), place| {
        let job = job(place);
        let none = plan.cancel.load(Relaxed) || job.input.is_none() && job.from.waits();
        let ready = match none {
            true => Err(InputError::Unexpected),
            false => prepare(machine, &job),
        };
        if let Err(error) = ready {
            return Row {
                stop: Err(error),
                snapshot: job.from.clone(),
                output: Output::default(),
                pc: job.from.pc(),
                steps: 0,
                draws: 0,
                fresh: 0,
            };
        }
        let before = (machine.steps(), machine.draws());
        eye.begin(machine, job.input.is_none());
        let mut left = plan.budget;
        let mut stop = loop {
            let slice = left.min(SLICE);
            let stop = machine.run(eye, slice);
            left -= slice;
            if stop != Stop::Budget || left == 0 || plan.cancel.load(Relaxed) {
                break stop;
            }
        };
        if stop == Stop::Budget && eye.met(machine) {
            stop = Stop::Observer;
        }
        Row {
            stop: Ok(stop),
            snapshot: machine.snapshot(),
            output: machine.take_output(),
            pc: machine.pc(),
            steps: machine.steps() - before.0,
            draws: machine.draws() - before.1,
            fresh: eye.end(known, &fresh),
        }
    };
    // The length is known, so each row is written to its place.
    let rows: Vec<Row> = each(count, worker, run);
    if plan.cancel.load(Relaxed) {
        return None;
    }
    let fresh = fresh.into_iter().map(AtomicU64::into_inner).collect();
    Some(Turns { rows, fresh })
}
