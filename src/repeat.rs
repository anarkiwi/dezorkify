//! The same inputs again and again, until a state comes again or the story ends.
use crate::{Config, Fault, Input, InputError, Machine, Program, Snapshot, Stop};
use std::{
    collections::HashMap,
    ops::Range,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
};

impl From<InputError> for End {
    fn from(error: InputError) -> End {
        End::Refused(error)
    }
}

/// What came of repeated input.
#[derive(Clone, Debug)]
pub struct Repeated {
    pub turns: Vec<Turn>,
    pub end: End,
    /// The state at the end.
    pub last: Snapshot,
}

/// What an input did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Turn {
    /// Where dynamic memory differs from that before the turn.
    pub changes: Vec<Range<u32>>,
    pub text: String,
    /// The results of `random` with a positive range.
    pub draws: u32,
    pub restarts: u32,
    /// The routines that run at the end of the turn.
    pub frames: u32,
    /// The instructions that ran.
    pub steps: u64,
    pub stop: Stop,
}

/// Why the repetition ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    /// The state after `tail` turns came again after `period` more, and so it does for ever.
    Repeats {
        tail: usize,
        period: usize,
    },
    /// The story ended itself.
    Quit,
    Fault(Fault),
    /// A turn used up its budget.
    Budget,
    /// All turns ran.
    Turns,
    /// The story takes no such input, or the snapshot is of another story.
    Refused(InputError),
    Cancelled,
}

/// What is kept of a state to find it again.
#[derive(Clone, Copy)]
struct Trace {
    place: usize,
    undone: u32,
    undo_hash: u64,
}

impl Trace {
    /// Whether the undo levels allow that the turns after two equal snapshots are the same. Levels
    /// do not count when nothing took one in between, as then nothing takes one later.
    fn allows(&self, earlier: &Trace) -> bool {
        self.place == earlier.place
            && (self.undone == earlier.undone || self.undo_hash == earlier.undo_hash)
    }
}

/// A machine that is given the inputs.
struct Player<'a> {
    machine: Machine,
    lines: &'a [&'a str],
    /// The place of the next line.
    place: usize,
    key: u8,
    budget: u64,
    cancel: &'a AtomicBool,
    stop: Stop,
}

impl Player<'_> {
    fn turn(&mut self) -> Result<(), End> {
        if self.cancel.load(Relaxed) {
            return Err(End::Cancelled);
        }
        match self.stop {
            Stop::Line { .. } => {
                let line = self.lines.get(self.place).ok_or(InputError::Unexpected)?;
                self.machine.give(&Input::Line((*line).into()))?;
                self.place = (self.place + 1) % self.lines.len();
            }
            _ => self.machine.give(&Input::Key(self.key))?,
        }
        self.stop = self.machine.run(&mut (), self.budget);
        Ok(())
    }

    fn trace(&self, now: &Snapshot) -> Trace {
        Trace {
            place: self.place,
            undone: self.machine.counts.undone,
            undo_hash: now.undo_hash(),
        }
    }
}

/// Give a line prompt the next of `lines`, from the start again after the last, and a key prompt
/// `key`, until a state comes again, the story ends, or `turns` inputs are given. Each turn has
/// `budget` instructions. A snapshot that waits for no input is refused, as is a line prompt when
/// there are no lines.
pub fn repeat(
    program: &Arc<Program>,
    config: &Config,
    from: &Snapshot,
    lines: &[&str],
    key: u8,
    turns: usize,
    budget: u64,
) -> Repeated {
    let cancel = &AtomicBool::new(false);
    repeat_until(program, config, from, lines, key, turns, budget, cancel)
}

/// `repeat` that ends before the next turn when `cancel` is set.
#[allow(clippy::too_many_arguments)]
pub fn repeat_until(
    program: &Arc<Program>,
    config: &Config,
    from: &Snapshot,
    lines: &[&str],
    key: u8,
    turns: usize,
    budget: u64,
    cancel: &AtomicBool,
) -> Repeated {
    let mut found = Repeated {
        turns: Vec::new(),
        end: End::Turns,
        last: from.clone(),
    };
    let start = || {
        let mut machine = Machine::new(program.clone(), config.clone());
        machine.restore(from)?;
        Ok(Player {
            stop: machine.run(&mut (), 0),
            machine,
            lines,
            place: 0,
            key,
            budget,
            cancel,
        })
    };
    found.end = go(&start, &mut found, turns).unwrap_or_else(|end| end);
    found
}

fn go<'a>(
    start: &impl Fn() -> Result<Player<'a>, InputError>,
    found: &mut Repeated,
    turns: usize,
) -> Result<End, End> {
    let mut player = start()?;
    // The states by the hash of the snapshot, each with the number of turns before it. The
    // snapshots are not kept, as each has a copy of the stack.
    let mut seen: HashMap<u64, Vec<(usize, Trace)>> = HashMap::new();
    loop {
        let count = found.turns.len();
        match player.stop {
            Stop::Quit => return Ok(End::Quit),
            Stop::Fault(fault) => return Ok(End::Fault(fault)),
            Stop::Budget if count > 0 => return Ok(End::Budget),
            _ => {}
        }
        let now = player.trace(&found.last);
        let same = seen.entry(found.last.hash()).or_default();
        for &(tail, _) in same.iter().rev().filter(|(_, then)| now.allows(then)) {
            // Play up to the earlier state again, as only equality is a proof.
            let mut earlier = start()?;
            for _ in 0..tail {
                earlier.turn()?;
            }
            let then = earlier.machine.snapshot();
            let undone = earlier.machine.counts.undone;
            if found.last == then && (now.undone == undone || found.last.same_undo(&then)) {
                let period = count - tail;
                return Ok(End::Repeats { tail, period });
            }
        }
        same.push((count, now));
        if count == turns {
            return Ok(End::Turns);
        }
        let (steps, counts) = (player.machine.steps(), player.machine.counts);
        player.turn()?;
        let machine = &mut player.machine;
        let snapshot = machine.snapshot();
        found.turns.push(Turn {
            changes: found.last.changes(&snapshot),
            text: machine.take_output().text,
            draws: machine.counts.draws.wrapping_sub(counts.draws),
            restarts: machine.counts.restarts.wrapping_sub(counts.restarts),
            frames: machine.core.calls.len() as u32,
            steps: machine.steps() - steps,
            stop: player.stop,
        });
        found.last = snapshot;
    }
}
