//! Many turns on all threads of the pool.
use crate::{Config, Input, InputError, Machine, Observer, Output, Program, Snapshot, Stop};
use rayon::prelude::*;
use std::sync::Arc;

/// A run from a snapshot.
#[derive(Clone, Debug)]
pub struct Job<'a> {
    pub from: &'a Snapshot,
    /// What to give before the run, if the story waits for something.
    pub input: Option<Input>,
    /// What to reseed with before the run.
    pub seed: Option<u32>,
}

/// What came of a job.
#[derive(Clone, Debug)]
pub struct Outcome<O> {
    pub stop: Stop,
    pub snapshot: Snapshot,
    pub output: Output,
    /// The instructions that ran.
    pub steps: u64,
    pub observer: O,
}

/// Run each job for at most `budget` instructions. The outcomes are in the order of the jobs.
pub fn run_batch<O: Observer + Default + Send>(
    program: &Arc<Program>,
    config: &Config,
    jobs: &[Job],
    budget: u64,
) -> Vec<Result<Outcome<O>, InputError>> {
    let machine = || Machine::new(program.clone(), config.clone());
    let run = |machine: &mut Machine, job: &Job| {
        machine.restore(job.from)?;
        if let Some(seed) = job.seed {
            machine.reseed(seed);
        }
        if let Some(input) = &job.input {
            machine.give(input)?;
        }
        let before = machine.steps();
        let mut observer = O::default();
        let stop = machine.run(&mut observer, budget);
        Ok(Outcome {
            stop,
            snapshot: machine.snapshot(),
            output: machine.take_output(),
            steps: machine.steps() - before,
            observer,
        })
    };
    jobs.par_iter().map_init(machine, run).collect()
}
