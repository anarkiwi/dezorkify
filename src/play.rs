//! The commands that run a story.
use clap::Args;
use dezorkify::{
    Config, Coverage, Input, Job, Machine, Observer, Program, Snapshot, Stop, Story, run_batch,
};
use indicatif::{ProgressBar, ProgressStyle};
use rayon::prelude::*;
use serde::Serialize;
use std::{
    error::Error,
    fs::File,
    io::{self, BufRead, BufReader, IsTerminal, Write},
    path::{Path, PathBuf},
    sync::Arc,
    time::Instant,
};

#[derive(Args)]
pub struct Run {
    pub story: PathBuf,
    /// Read the inputs from this file instead of standard input.
    #[arg(long, value_name = "FILE")]
    inputs: Option<PathBuf>,
    /// The seed of random numbers.
    #[arg(long, value_name = "N", default_value_t = 1)]
    seed: u32,
    /// The most instructions to run for an input.
    #[arg(long, value_name = "N", default_value_t = u64::MAX)]
    budget: u64,
    /// Print a line of JSON for each stop.
    #[arg(long)]
    json: bool,
}

#[derive(Args)]
pub struct Bench {
    pub story: PathBuf,
    /// Read the inputs from this file. Without it the turn before the first input is repeated.
    #[arg(long, value_name = "FILE")]
    inputs: Option<PathBuf>,
    /// The number of turns in each measurement.
    #[arg(long, value_name = "N", default_value_t = 100_000)]
    turns: usize,
    /// The number of threads, by default one for each processor.
    #[arg(long, value_name = "N", default_value_t = 0)]
    threads: usize,
    /// Print JSON.
    #[arg(long)]
    json: bool,
}

/// What `run` prints for a stop.
#[derive(Serialize)]
struct Report {
    stop: &'static str,
    pc: u32,
    steps: u64,
    text: String,
    upper: Vec<String>,
    windows: Vec<(u8, String)>,
    room: Option<u8>,
    typed: Option<u8>,
    timer: Option<Timer>,
    error: Option<String>,
}

#[derive(Serialize)]
struct Timer {
    tenths: u16,
    routine: u32,
}

/// What a line of the inputs means at a stop, if the story waits.
fn answer(program: &Program, stop: Stop, line: &str) -> Option<Input> {
    match stop {
        Stop::Line { .. } => Some(Input::Line(line.into())),
        Stop::Key { .. } => Some(Input::Key(match line.chars().next() {
            Some(c) => program.zscii(c).unwrap_or(b'?'),
            None => 13,
        })),
        _ => None,
    }
}

fn open(path: &Path) -> Result<BufReader<File>, Box<dyn Error>> {
    let file = File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(BufReader::new(file))
}

pub fn run(options: &Run, story: Story, out: &mut impl Write) -> Result<(), Box<dyn Error>> {
    let echo = options.inputs.is_some() || !io::stdin().is_terminal();
    let mut inputs: Box<dyn BufRead> = match &options.inputs {
        Some(path) => Box::new(open(path)?),
        None => Box::new(io::stdin().lock()),
    };
    let program = Program::new(story);
    let config = Config {
        seed: options.seed,
        ..Config::default()
    };
    let mut machine = Machine::new(program.clone(), config);
    loop {
        let stop = machine.run(&mut (), options.budget);
        let output = machine.take_output();
        let (name, timer) = match stop {
            Stop::Line { timer, .. } => ("line", timer),
            Stop::Key { timer } => ("key", timer),
            Stop::Quit => ("quit", None),
            Stop::Budget | Stop::Observer => ("budget", None),
            Stop::Fault(_) => ("fault", None),
        };
        if options.json {
            let (room, typed) = match stop {
                Stop::Line { room, typed, .. } => (Some(room), Some(typed)),
                _ => (None, None),
            };
            let report = Report {
                stop: name,
                pc: machine.pc(),
                steps: machine.steps(),
                text: output.text,
                upper: output.upper,
                windows: output.windows,
                room,
                typed,
                timer: timer.map(|t| Timer {
                    tenths: t.tenths,
                    routine: t.routine,
                }),
                error: match stop {
                    Stop::Fault(fault) => Some(fault.to_string()),
                    _ => None,
                },
            };
            serde_json::to_writer(&mut *out, &report)?;
            writeln!(out)?;
        } else {
            out.write_all(output.text.as_bytes())?;
        }
        out.flush()?;
        if let Stop::Fault(fault) = stop {
            return Err(fault.into());
        }
        let mut line = String::new();
        if !matches!(stop, Stop::Line { .. } | Stop::Key { .. })
            || inputs.read_line(&mut line)? == 0
        {
            return Ok(());
        }
        let line = line.trim_end_matches(['\n', '\r']);
        if echo && !options.json {
            writeln!(out, "{line}")?;
        }
        if let Some(input) = answer(&program, stop, line) {
            machine.give(&input)?;
        }
    }
}

/// A measurement.
#[derive(Serialize)]
struct Rate {
    name: &'static str,
    turns: usize,
    seconds: f64,
    turns_per_second: f64,
    instructions_per_second: f64,
}

#[derive(Serialize)]
struct Rates {
    threads: usize,
    /// The turns that are repeated.
    different_turns: usize,
    rates: Vec<Rate>,
}

/// The jobs that a progress step has. One batch keeps all threads busy.
const BATCH: usize = 4096;

/// Repeat the jobs `turns` times in all. The function runs a batch and returns its instructions.
fn measure(
    name: &'static str,
    jobs: &[Job],
    turns: usize,
    run: impl Fn(&[Job]) -> u64,
) -> Result<Rate, Box<dyn Error>> {
    let style = "{msg:9} {bar:40} {pos}/{len} turns {per_sec} {eta}";
    let bar = ProgressBar::new(turns as u64)
        .with_style(ProgressStyle::with_template(style)?)
        .with_message(name);
    let mut all = jobs.iter().cycle().cloned();
    let mut left = turns;
    let (mut steps, mut seconds) = (0, 0.0);
    while left > 0 {
        let batch: Vec<Job> = all.by_ref().take(left.min(BATCH)).collect();
        let start = Instant::now();
        steps += run(&batch);
        seconds += start.elapsed().as_secs_f64();
        left -= batch.len();
        bar.inc(batch.len() as u64);
    }
    bar.finish_and_clear();
    let rate = |n: f64| if seconds > 0.0 { n / seconds } else { 0.0 };
    Ok(Rate {
        name,
        turns,
        seconds,
        turns_per_second: rate(turns as f64),
        instructions_per_second: rate(steps as f64),
    })
}

pub fn bench(options: &Bench, story: Story, out: &mut impl Write) -> Result<(), Box<dyn Error>> {
    let program = Program::new(story);
    let config = Config::default();
    let mut machine = Machine::new(program.clone(), config.clone());
    let start = machine.snapshot();
    let mut stop = machine.run(&mut (), u64::MAX);
    let mut turns: Vec<(Snapshot, Option<Input>)> = Vec::new();
    if let Some(path) = &options.inputs {
        for line in open(path)?.lines() {
            let Some(input) = answer(&program, stop, &line?) else {
                break;
            };
            let from = machine.snapshot();
            machine.give(&input)?;
            turns.push((from, Some(input)));
            stop = machine.run(&mut (), u64::MAX);
        }
    }
    if turns.is_empty() {
        turns.push((start, None));
    }
    let jobs: Vec<Job> = turns
        .iter()
        .map(|(from, input)| Job {
            input: input.clone(),
            ..Job::new(from)
        })
        .collect();
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(options.threads)
        .build()?;
    let restore = |jobs: &[Job]| {
        let machine = || Machine::new(program.clone(), config.clone());
        let restore = |m: &mut Machine, job: &Job| m.restore(job.from).is_ok();
        let restored = jobs.par_iter().map_init(machine, restore);
        assert!(restored.all(|ok| ok));
        0
    };
    let measure = |name, run: &(dyn Fn(&[Job]) -> u64 + Sync)| {
        measure(name, &jobs, options.turns, |jobs| {
            pool.install(|| run(jobs))
        })
    };
    let rates = Rates {
        threads: pool.current_num_threads(),
        different_turns: jobs.len(),
        rates: vec![
            measure("plain", &|jobs| batch::<()>(&program, &config, jobs))?,
            measure("coverage", &|jobs| {
                batch::<Coverage>(&program, &config, jobs)
            })?,
            measure("restore", &restore)?,
        ],
    };
    if options.json {
        serde_json::to_writer(&mut *out, &rates)?;
        return Ok(writeln!(out)?);
    }
    let (threads, count) = (rates.threads, rates.different_turns);
    writeln!(out, "{threads} threads, {count} different turns")?;
    for rate in &rates.rates {
        let (turns, steps) = (rate.turns_per_second, rate.instructions_per_second);
        write!(out, "{:9} {turns:12.0} turns/s", rate.name)?;
        match steps {
            0.0 => writeln!(out)?,
            _ => writeln!(out, " {:8.1} million instructions/s", steps / 1e6)?,
        }
    }
    Ok(())
}

/// Run a batch and count its instructions.
fn batch<O: Observer + Default + Send>(
    program: &Arc<Program>,
    config: &Config,
    jobs: &[Job],
) -> u64 {
    let outcomes = run_batch::<O>(program, config, jobs, u64::MAX);
    outcomes.iter().flatten().map(|o| o.steps).sum()
}
