//! The commands that run a story.
mod diff;
use super::roundtrip::coverage::Paths;

use crate::{
    Config, Coverage, End, Exploration, InputError, Job, Machine, Mask, Observer, Program,
    Repeated, Seen, Snapshot, Stop, Story, batch::each, explore::answer, run_batch,
};
use clap::Args;
use indicatif::{ProgressBar, ProgressStyle};
use rayon::prelude::*;
use serde::Serialize;
use std::{
    error::Error,
    fs::File,
    io::{self, BufRead, BufReader, IsTerminal, Write},
    path::{Path, PathBuf},
    sync::{Arc, atomic::AtomicBool},
    time::{Duration, Instant},
};

#[derive(Args)]
pub struct Run {
    pub story: PathBuf,
    /// Read the inputs from this file instead of standard input.
    #[arg(long, value_name = "FILE")]
    inputs: Option<PathBuf>,
    /// Read one serialized Input per line, including special keys and timer expirations.
    #[arg(long)]
    inputs_json: bool,
    /// The seed of random numbers.
    #[arg(long, value_name = "N", default_value_t = 1)]
    seed: u32,
    /// The most instructions to run for an input.
    #[arg(long, value_name = "N", default_value_t = u64::MAX)]
    budget: u64,
    /// Print a line of JSON for each stop.
    #[arg(long)]
    json: bool,
    /// Print a JSON state diff for each input, starting at the first prompt.
    #[arg(long)]
    diff: bool,
    /// Include story data and the state at the first stop as move zero.
    #[arg(long, requires = "diff")]
    baseline: bool,
    /// Include the baseline, ordered VM events and newly executed PCs.
    #[arg(long, requires = "diff")]
    trace: bool,
    /// Save path coverage and executed PCs to a new JSON file.
    #[arg(long, value_name = "FILE")]
    coverage: Option<PathBuf>,
    #[arg(skip)]
    fit_line: bool,
}

impl Run {
    pub(super) fn replay(inputs: PathBuf, seed: u32, budget: u64, fit_line: bool) -> Self {
        Self {
            story: PathBuf::new(),
            inputs: Some(inputs),
            inputs_json: false,
            seed,
            budget,
            json: true,
            diff: false,
            baseline: false,
            trace: false,
            coverage: None,
            fit_line,
        }
    }
}

#[derive(Args)]
pub struct Repeat {
    pub story: PathBuf,
    /// The lines to repeat, in order.
    #[arg(long = "line", value_name = "TEXT", required = true)]
    lines: Vec<String>,
    /// The ZSCII code of the key for prompts that want one.
    #[arg(long, value_name = "N", default_value_t = 13)]
    key: u8,
    /// Play the inputs of this file first.
    #[arg(long, value_name = "FILE")]
    inputs: Option<PathBuf>,
    /// The most inputs to repeat.
    #[arg(long, value_name = "N", default_value_t = 1000)]
    turns: usize,
    /// The most instructions to run for an input.
    #[arg(long, value_name = "N", default_value_t = u64::MAX)]
    budget: u64,
    /// Print a line of JSON for each turn and for the end.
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
    /// Drop the text that the story prints.
    #[arg(long)]
    no_text: bool,
    /// Never translate the story to machine code.
    #[arg(long)]
    interpreted: bool,
    /// Print JSON.
    #[arg(long)]
    json: bool,
}

#[derive(Args)]
pub struct Explore {
    /// Seek a VM call at every unresolved call PC in this story's ZIL IR.
    #[arg(long, value_name = "IR")]
    references: Option<PathBuf>,
    pub story: PathBuf,
    /// What each player gives first.
    #[arg(long, value_name = "FILE")]
    inputs: Option<PathBuf>,
    /// The seed of the first player. Each other one has the next.
    #[arg(long, value_name = "N", default_value_t = 1)]
    seed: u32,
    /// The number of players who start at the beginning.
    #[arg(long, value_name = "N", default_value_t = 100)]
    players: usize,
    /// The number of inputs of each player.
    #[arg(long, value_name = "N", default_value_t = 60)]
    turns: usize,
    /// How often to look for sides that are left.
    #[arg(long, value_name = "N", default_value_t = 4)]
    rounds: usize,
    /// The most instructions to run for an input.
    #[arg(long, value_name = "N", default_value_t = 1_000_000)]
    budget: u64,
    /// Print JSON, with the way to each side.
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

/// What `repeat` prints for a turn.
#[derive(Serialize)]
struct Change<'a> {
    /// The number of the turn, from 1.
    turn: usize,
    stop: &'static str,
    steps: u64,
    draws: u32,
    restarts: u32,
    frames: u32,
    /// The first address of each range and the one after the last.
    changes: Vec<(u32, u32)>,
    text: &'a str,
}

/// What `repeat` prints for the end.
#[derive(Serialize)]
struct Ending {
    end: &'static str,
    turns: usize,
    tail: Option<usize>,
    period: Option<usize>,
    error: Option<String>,
}

fn name(stop: Stop) -> &'static str {
    match stop {
        Stop::Line { .. } => "line",
        Stop::Key { .. } => "key",
        Stop::Quit => "quit",
        Stop::Budget | Stop::Observer => "budget",
        Stop::Fault(_) => "fault",
    }
}

fn open(path: &Path) -> Result<BufReader<File>, Box<dyn Error>> {
    let file = File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(BufReader::new(file))
}

pub fn run(options: &Run, story: Story, out: &mut impl Write) -> Result<(), Box<dyn Error>> {
    observed(options, Program::new(story), out, &mut (), |_| {})
}

pub(super) fn observed(
    options: &Run,
    program: Arc<Program>,
    out: &mut impl Write,
    observer: &mut impl Observer,
    mut stopped: impl FnMut(&Machine),
) -> Result<(), Box<dyn Error>> {
    let echo = options.inputs.is_some() || !io::stdin().is_terminal();
    let mut inputs: Box<dyn BufRead> = match &options.inputs {
        Some(path) => Box::new(open(path)?),
        None => Box::new(io::stdin().lock()),
    };
    let config = Config {
        seed: options.seed,
        ..Config::default()
    };
    let mut machine = Machine::new(program.clone(), config);
    let mut trace = diff::Trace::new(options);
    let mut coverage = options.coverage.as_ref().map(|_| Paths::default());
    let mut buffer = String::new();
    let mut typed_input = None;
    let result = (|| {
        loop {
            let stop = match &mut trace.execution {
                Some(execution) => machine.run(execution, options.budget),
                None => match &mut coverage {
                    Some(paths) => machine.run(paths, options.budget),
                    None => machine.run(observer, options.budget),
                },
            };
            stopped(&machine);
            let output = machine.take_output();
            let timer = match stop {
                Stop::Line { timer, .. } | Stop::Key { timer } => timer,
                _ => None,
            };
            if options.json || options.diff {
                let (room, typed) = match stop {
                    Stop::Line { room, typed, .. } => (Some(room), Some(typed)),
                    _ => (None, None),
                };
                let report = Report {
                    stop: name(stop),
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
                if options.diff {
                    trace.stop(&mut machine, &buffer, typed_input.as_ref(), report, out)?;
                } else {
                    serde_json::to_writer(&mut *out, &report)?;
                    writeln!(out)?;
                }
            } else {
                out.write_all(output.text.as_bytes())?;
            }
            out.flush()?;
            if let Stop::Fault(fault) = stop {
                return Err(fault.into());
            }
            buffer.clear();
            if !matches!(stop, Stop::Line { .. } | Stop::Key { .. })
                || inputs.read_line(&mut buffer)? == 0
            {
                return Ok(());
            }
            buffer.truncate(buffer.trim_end_matches(['\n', '\r']).len());
            let line = buffer.as_str();
            if options.inputs_json {
                let input = serde_json::from_str(line)?;
                machine.give(&input)?;
                typed_input = Some(input);
                continue;
            }
            if echo && !options.json && !options.diff {
                writeln!(out, "{line}")?;
            }
            let line = match stop {
                Stop::Line { room, .. } if options.fit_line => line
                    .char_indices()
                    .nth(usize::from(room))
                    .map_or(line, |(end, _)| &line[..end]),
                _ => line,
            };
            if let Some(input) = answer(&program, stop, line) {
                machine.give(&input)?;
            }
        }
    })();
    if let (Some(path), Some(paths)) = (&options.coverage, coverage) {
        let paths = trace.execution.map_or(paths, |e| e.paths);
        let found = crate::disassemble(program.story(), &[], true);
        let report = paths.detail(&found);
        let mut file = File::create_new(path)?;
        file.write_all(&serde_json::to_vec(&report)?)?;
    }
    result
}

pub fn repeat(options: &Repeat, story: Story, out: &mut impl Write) -> Result<(), Box<dyn Error>> {
    let program = Program::new(story);
    let config = Config::default();
    let mut machine = Machine::new(program.clone(), config.clone());
    let mut stop = machine.run(&mut (), options.budget);
    if let Some(path) = &options.inputs {
        for line in open(path)?.lines() {
            let Some(input) = answer(&program, stop, &line?) else {
                break;
            };
            machine.give(&input)?;
            stop = machine.run(&mut (), options.budget);
        }
    }
    let lines: Vec<&str> = options.lines.iter().map(String::as_str).collect();
    let (from, key, turns) = (machine.snapshot(), options.key, options.turns);
    let bar = ProgressBar::new_spinner().with_message("repeating");
    bar.enable_steady_tick(Duration::from_millis(100));
    let found = match stop {
        Stop::Budget => Repeated {
            turns: Vec::new(),
            end: End::Budget,
            last: from,
        },
        _ => crate::repeat(&program, &config, &from, &lines, key, turns, options.budget),
    };
    bar.finish_and_clear();
    for (n, turn) in found.turns.iter().enumerate() {
        if n > 0 && found.turns[n - 1] == *turn {
            continue;
        }
        let change = Change {
            turn: n + 1,
            stop: name(turn.stop),
            steps: turn.steps,
            draws: turn.draws,
            restarts: turn.restarts,
            frames: turn.frames,
            changes: turn.changes.iter().map(|r| (r.start, r.end)).collect(),
            text: &turn.text,
        };
        if options.json {
            serde_json::to_writer(&mut *out, &change)?;
            writeln!(out)?;
            continue;
        }
        let Change {
            turn,
            stop,
            steps,
            draws,
            restarts,
            frames,
            ..
        } = change;
        write!(
            out,
            "turn {turn}: {stop}, {steps} steps, {draws} draws, {restarts} restarts, {frames} frames, changes"
        )?;
        for (start, end) in &change.changes {
            write!(out, " {start:x}-{:x}", end - 1)?;
        }
        writeln!(out, "\n{}", change.text)?;
    }
    let (end, error): (_, Option<Box<dyn Error>>) = match found.end {
        End::Repeats { .. } => ("repeats", None),
        End::Quit => ("quit", None),
        End::Fault(fault) => ("fault", Some(fault.into())),
        End::Budget => ("budget", None),
        End::Turns => ("turns", None),
        End::Refused(error) => ("refused", Some(error.into())),
        End::Cancelled => ("cancelled", None),
    };
    let (tail, period) = match found.end {
        End::Repeats { tail, period } => (Some(tail), Some(period)),
        _ => (None, None),
    };
    let count = found.turns.len();
    if options.json {
        let ending = Ending {
            end,
            turns: count,
            tail,
            period,
            error: error.as_ref().map(|e| e.to_string()),
        };
        serde_json::to_writer(&mut *out, &ending)?;
        writeln!(out)?;
    } else {
        write!(out, "end after {count} turns: {end}")?;
        if let (Some(tail), Some(period)) = (tail, period) {
            write!(out, " every {period} turns after the first {tail}")?;
        }
        writeln!(out)?;
    }
    out.flush()?;
    error.map_or(Ok(()), Err)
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

/// The jobs that a batch has for each thread.
const BATCH: usize = 4096;

/// Repeat the jobs, `turns` in all and `size` at a time. The function runs a batch and returns its
/// instructions.
fn measure(
    name: &'static str,
    jobs: &[Job],
    turns: usize,
    size: usize,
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
        let batch: Vec<Job> = all.by_ref().take(left.min(size)).collect();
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

/// The most instructions of a turn that `bench` tries, as the lines can be wrong for the state.
const BUDGET: u64 = 10_000_000;

/// Every line for every state, next to each other for a state.
fn children<'a>(
    program: &Program,
    states: &'a [(Snapshot, Stop)],
    lines: &[String],
) -> Vec<Job<'a>> {
    let each = |(from, stop): &'a (Snapshot, Stop)| {
        let inputs = lines.iter().filter_map(|line| answer(program, *stop, line));
        inputs.map(|input| Job {
            input: Some(input),
            ..Job::new(from)
        })
    };
    states.iter().flat_map(each).collect()
}

/// Search from some states, breadth first, until there are enough for `count` turns or no more.
fn widen(
    program: &Arc<Program>,
    config: &Config,
    mut states: Vec<(Snapshot, Stop)>,
    lines: &[String],
    count: usize,
) -> Vec<(Snapshot, Stop)> {
    let mut seen = Seen::new(Mask::new(&[], true));
    let snapshots = |of: &[(Snapshot, Stop)]| of.iter().map(|s| s.0.clone()).collect::<Vec<_>>();
    seen.add(&snapshots(&states));
    let mut first = 0;
    while first < states.len() && states.len() * lines.len() < count {
        let jobs = children(program, &states[first..], lines);
        first = states.len();
        let found = run_batch::<()>(program, config, &jobs, BUDGET)
            .into_iter()
            .flatten();
        let waits = |stop| matches!(stop, Stop::Line { .. } | Stop::Key { .. });
        let found = found
            .map(|o| (o.snapshot, o.stop))
            .filter(|&(_, stop)| waits(stop));
        let found: Vec<_> = found.collect();
        let new = seen.add(&snapshots(&found));
        states.extend(
            found
                .into_iter()
                .zip(new)
                .filter_map(|(state, new)| new.then_some(state)),
        );
    }
    states
}

pub fn bench(options: &Bench, story: Story, out: &mut impl Write) -> Result<(), Box<dyn Error>> {
    let program = match options.interpreted {
        true => Program::interpreted(story),
        false => Program::new(story),
    };
    let config = Config {
        text: !options.no_text,
        ..Config::default()
    };
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(options.threads)
        .build()?;
    let threads = pool.current_num_threads();
    let mut machine = Machine::new(program.clone(), config.clone());
    let start = machine.snapshot();
    let mut stop = machine.run(&mut (), u64::MAX);
    let mut parents = Vec::new();
    let mut lines: Vec<String> = Vec::new();
    if let Some(path) = &options.inputs {
        for line in open(path)?.lines() {
            let line = line?;
            let Some(input) = answer(&program, stop, &line) else {
                break;
            };
            parents.push((machine.snapshot(), stop));
            machine.give(&input)?;
            stop = machine.run(&mut (), u64::MAX);
            if !lines.contains(&line) {
                lines.push(line);
            }
        }
    }
    let most = options.turns.min(BATCH * threads);
    let parents = pool.install(|| widen(&program, &config, parents, &lines, most));
    let mut jobs = children(&program, &parents, &lines);
    jobs.truncate(most);
    if jobs.is_empty() {
        jobs.push(Job::new(&start));
    }
    let restore = |jobs: &[Job]| {
        let machine = || Machine::new(program.clone(), config.clone());
        let restore = |m: &mut Machine, place: usize| m.restore(jobs[place].from);
        let restored: Result<(), InputError> = each(jobs.len(), machine, restore);
        restored.expect("a state of the same program");
        0
    };
    let measure = |name, run: &(dyn Fn(&[Job]) -> u64 + Sync)| {
        measure(name, &jobs, options.turns, BATCH * threads, |jobs| {
            pool.install(|| run(jobs))
        })
    };
    let rates = Rates {
        threads,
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
    let outcomes = run_batch::<O>(program, config, jobs, BUDGET);
    // The threads drop the outcomes too.
    let steps = outcomes.into_par_iter().flatten().map(|o| o.steps);
    steps.sum()
}

fn unresolved(story: &Story, path: &Path) -> Result<crate::explore::References, Box<dyn Error>> {
    use crate::explore::References;
    #[derive(serde::Deserialize)]
    struct Ir {
        story: Identity,
        routines: Vec<Routine>,
        #[serde(default)]
        exits: Exits,
    }
    #[derive(Default, serde::Deserialize)]
    struct Exits {
        directions: Vec<Direction>,
        exits: Vec<Exit>,
    }
    #[derive(serde::Deserialize)]
    struct Direction {
        number: u16,
        words: Vec<String>,
    }
    #[derive(serde::Deserialize)]
    struct Exit {
        reader: u32,
        object: u16,
        direction: u16,
        routine: Option<u32>,
    }
    #[derive(serde::Deserialize)]
    struct Identity {
        sha256: String,
    }
    #[derive(serde::Deserialize)]
    struct Routine {
        instructions: Vec<Instruction>,
    }
    #[derive(serde::Deserialize)]
    struct Instruction {
        pc: u32,
        call: Option<Call>,
    }
    #[derive(serde::Deserialize)]
    struct Call {
        targets: serde_json::Value,
    }
    let ir: Ir = serde_json::from_reader(open(path)?)?;
    if ir.story.sha256 != story.sha256() {
        return Err("IR belongs to a different story".into());
    }
    let mut sites = crate::Pcs::default();
    for insn in ir.routines.into_iter().flat_map(|r| r.instructions) {
        if insn.call.is_some_and(|call| call.targets.is_null()) {
            if story.decode(insn.pc)?.routine_place().is_none() {
                return Err(format!("invalid call PC {}", insn.pc).into());
            }
            sites.insert(insn.pc);
        }
    }
    let mut refs = References {
        sites,
        ..References::default()
    };
    for exit in ir.exits.exits.into_iter().filter(|e| e.routine.is_some()) {
        let reader = story.decode(exit.reader)?;
        if reader.op == crate::Op::GetPropAddr
            && let [crate::Operand::Variable(variable @ 16..), _] = reader.operands()
            && let Some(direction) = ir
                .exits
                .directions
                .iter()
                .find(|d| d.number == exit.direction)
        {
            for word in &direction.words {
                refs.exits
                    .entry(word.clone())
                    .or_default()
                    .entry((exit.reader, *variable))
                    .or_default()
                    .insert(exit.object);
            }
        }
    }
    Ok(refs)
}

pub fn explore(
    options: &Explore,
    story: Story,
    out: &mut impl Write,
) -> Result<(), Box<dyn Error>> {
    let inputs = options.inputs.as_deref().map(open).transpose()?;
    let inputs: Vec<String> = inputs.map_or(Ok(vec![]), |lines| lines.lines().collect())?;
    let config = Config {
        seed: options.seed,
        ..Config::default()
    };
    let plan = Exploration {
        config: &config,
        budget: options.budget,
        players: options.players,
        turns: options.turns,
        rounds: options.rounds,
        inputs: &inputs,
        cancel: &AtomicBool::new(false),
    };
    let style = ProgressStyle::with_template("{msg} {bar:40} {pos}/{len} {per_sec} {eta}")?;
    let bar = ProgressBar::new(0).with_style(style);
    let sites = options
        .references
        .as_deref()
        .map(|p| unresolved(&story, p))
        .transpose()?;
    let found = crate::explore::search(
        &Program::new(story),
        &plan,
        |round, done, count| {
            if done == 1 {
                bar.reset();
                bar.set_message(format!("round {round}"));
                bar.set_length(count as u64);
            }
            bar.inc(1);
        },
        sites.as_ref(),
    );
    bar.finish_and_clear();
    let (found, targets) = found.ok_or("the exploration was cancelled")?;
    if sites.is_some() {
        let covered = targets.values().filter(|v| !v.is_empty()).count();
        if options.json {
            serde_json::to_writer(
                &mut *out,
                &serde_json::json!({"total":targets.len(),"covered":covered,"sites":targets}),
            )?;
            return Ok(writeln!(out)?);
        }
        writeln!(
            out,
            "{covered}/{} unresolved call sites reached",
            targets.len()
        )?;
        for (pc, edges) in targets {
            if edges.is_empty() {
                writeln!(out, "{pc:#x} unseen")?;
            }
            for (target, way) in edges {
                writeln!(
                    out,
                    "{pc:#x} -> {target:#x} ({} changes)",
                    way.changes.len()
                )?;
            }
        }
        return Ok(());
    }
    if options.json {
        serde_json::to_writer(&mut *out, &found)?;
        return Ok(writeln!(out)?);
    }
    let played = found.sides.iter().filter(|s| s.way.changes.is_empty());
    let (played, left) = (played.count(), found.left.len());
    let changed = found.sides.len() - played;
    writeln!(
        out,
        "{played} sides of branches by play, {changed} with changes of memory, {left} left"
    )?;
    for side in &found.left {
        let how = if side.taken { "taken" } else { "passed" };
        writeln!(out, "left  {:x} {how}", side.pc)?;
    }
    for broken in &found.faults {
        let by = match broken.way.changes.len() {
            0 => "by play".into(),
            1 => "with 1 change of memory".into(),
            count => format!("with {count} changes of memory"),
        };
        writeln!(out, "fault {}, {by}", broken.fault)?;
    }
    Ok(())
}
