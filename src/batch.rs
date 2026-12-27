//! Many turns on all threads of the pool.
use crate::{Config, Input, InputError, Machine, Observer, Output, Program, Snapshot, Stop};
use rayon::prelude::*;
use std::{cell::RefCell, sync::Arc};
use thread_local::ThreadLocal;

/// A run from a snapshot.
#[derive(Clone, Debug)]
pub struct Job<'a> {
    pub from: &'a Snapshot,
    /// What to give before the run, if the story waits for something.
    pub input: Option<Input>,
    /// What to reseed with before the run.
    pub seed: Option<u32>,
    /// What to choose for the next draws. Without any the draws of the snapshot stay.
    pub draws: &'a [u16],
    /// What to change in dynamic memory, by address.
    pub pokes: &'a [(u32, &'a [u8])],
}

impl<'a> Job<'a> {
    /// Go on from a snapshot as it is.
    pub fn new(from: &'a Snapshot) -> Self {
        Job {
            from,
            input: None,
            seed: None,
            draws: &[],
            pokes: &[],
        }
    }
}

/// What came of a job.
#[derive(Clone, Debug)]
pub struct Outcome<O> {
    pub stop: Stop,
    pub snapshot: Snapshot,
    pub output: Output,
    /// The instructions that ran.
    pub steps: u64,
    /// The results of `random` with a positive range.
    pub draws: u64,
    pub observer: O,
}

/// Do something for each place of a batch, in parallel, with a value that each thread makes once.
pub(crate) fn each<W: Send, T: Send, C: FromParallelIterator<T>>(
    count: usize,
    worker: impl Fn() -> W + Sync,
    run: impl Fn(&mut W, usize) -> T + Sync + Send,
) -> C {
    let workers = ThreadLocal::new();
    // In memory of the thread's own, as `ThreadLocal` puts the values of threads side by side.
    let own = || Box::new(RefCell::new(worker()));
    let run = |place| match workers.get_or(own).try_borrow_mut() {
        Ok(mut worker) => run(&mut worker, place),
        // An observer that waits for other work of the pool can begin this within its own.
        Err(_) => run(&mut worker(), place),
    };
    (0..count).into_par_iter().map(run).collect()
}

/// Bring a machine to the start of a job.
pub(crate) fn prepare(machine: &mut Machine, job: &Job) -> Result<(), InputError> {
    machine.restore(job.from)?;
    for (address, bytes) in job.pokes {
        machine.poke(*address, bytes)?;
    }
    if let Some(seed) = job.seed {
        machine.reseed(seed);
    }
    if !job.draws.is_empty() {
        machine.choose(job.draws);
    }
    job.input
        .as_ref()
        .map_or(Ok(()), |input| machine.give(input))
}

/// Run each job for at most `budget` instructions. The outcomes are in the order of the jobs, and a
/// job applies its pokes, seed, draws and input in this order.
pub fn run_batch<O: Observer + Default + Send>(
    program: &Arc<Program>,
    config: &Config,
    jobs: &[Job],
    budget: u64,
) -> Vec<Result<Outcome<O>, InputError>> {
    run_batch_with(program, config, jobs, budget, |_| O::default())
}

/// `run_batch` with an observer that a function makes for each job by its place.
pub fn run_batch_with<O: Observer + Send>(
    program: &Arc<Program>,
    config: &Config,
    jobs: &[Job],
    budget: u64,
    observer: impl Fn(usize) -> O + Sync,
) -> Vec<Result<Outcome<O>, InputError>> {
    let machine = || Machine::new(program.clone(), config.clone());
    let run = |machine: &mut Machine, place: usize| {
        prepare(machine, &jobs[place])?;
        let before = (machine.steps(), machine.draws());
        let mut observer = observer(place);
        let stop = machine.run(&mut observer, budget);
        Ok(Outcome {
            stop,
            snapshot: machine.snapshot(),
            output: machine.take_output(),
            steps: machine.steps() - before.0,
            draws: machine.draws() - before.1,
            observer,
        })
    };
    each(jobs.len(), machine, run)
}
