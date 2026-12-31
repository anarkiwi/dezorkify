//! Compare consecutive input boundaries, including the stop after the last input.
use super::Paths;
use super::{Machine, Observer, Report, Run, Snapshot};
use crate::{Info, Object};
use serde::Serialize;
use serde_json::{Value, json};
use std::io::{self, Write};

pub(super) struct Trace {
    baseline: bool,
    pub(super) execution: Option<Execution>,
    previous: Option<Snapshot>,
    number: usize,
}

fn change<T: Serialize + PartialEq + ?Sized>(state: &mut Value, key: &str, before: &T, after: &T) {
    if before != after {
        state[key] = json!({"before": before, "after": after});
    }
}

#[derive(Serialize)]
struct MemoryChange {
    address: u32,
    before: Vec<u8>,
    after: Vec<u8>,
}

#[derive(Serialize)]
struct Move<'a> {
    #[serde(flatten)]
    report: Report,
    r#move: usize,
    input: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    baseline: Option<Baseline<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    execution: Option<&'a Execution>,
    memory: Vec<MemoryChange>,
    state: Value,
}

#[derive(Serialize)]
struct Baseline<'a> {
    story: &'a [u8],
    info: Info,
    dynamic: &'a [u8],
    objects: Vec<Option<Object>>,
    globals: Vec<u16>,
}

impl<'a> Baseline<'a> {
    fn new(machine: &'a Machine) -> io::Result<Self> {
        let story = machine.program.story();
        let objects = machine.objects();
        Ok(Self {
            story: story.bytes(),
            info: Info::new(story).map_err(io::Error::other)?,
            dynamic: &machine.memory()[..machine.dynamic],
            objects: (1..=objects.count()).map(|id| objects.get(id)).collect(),
            globals: (16..=255).map(|v| machine.global(v)).collect(),
        })
    }
}

fn initial(current: &Snapshot) -> Value {
    let b = &current.0;
    json!({
        "pc": b.play.pc,
        "stack": b.play.stack,
        "calls": b.play.calls,
        "random": b.random,
        "pending": b.state.pending,
        "interrupted": b.state.interrupted,
        "line": b.state.line,
        "tables": b.state.tables,
        "screen": b.state.screen,
        "upper": b.upper.cells(),
        "undo": current.undo_hash(),
    })
}

fn changes(previous: &Snapshot, current: &Snapshot) -> (Vec<MemoryChange>, Value) {
    let memory: Vec<_> = previous
        .changes(current)
        .into_iter()
        .map(|range| MemoryChange {
            address: range.start,
            before: previous.bytes(range.clone()),
            after: current.bytes(range),
        })
        .collect();
    let (a, b) = (&previous.0, &current.0);
    let mut state = json!({});
    change(&mut state, "pc", &a.play.pc, &b.play.pc);
    change(&mut state, "stack", &a.play.stack, &b.play.stack);
    change(&mut state, "calls", &a.play.calls, &b.play.calls);
    change(&mut state, "random", &a.random, &b.random);
    change(&mut state, "pending", &a.state.pending, &b.state.pending);
    change(
        &mut state,
        "interrupted",
        &a.state.interrupted,
        &b.state.interrupted,
    );
    change(&mut state, "line", &a.state.line, &b.state.line);
    change(&mut state, "tables", &a.state.tables, &b.state.tables);
    change(&mut state, "screen", &a.state.screen, &b.state.screen);
    change(&mut state, "upper", a.upper.cells(), b.upper.cells());
    if !previous.same_undo(current) {
        change(
            &mut state,
            "undo",
            &previous.undo_hash(),
            &current.undo_hash(),
        );
    }
    (memory, state)
}

impl Trace {
    pub fn new(options: &Run) -> Self {
        Self {
            baseline: options.baseline || options.trace,
            execution: options.trace.then(Execution::default),
            previous: None,
            number: 0,
        }
    }

    pub fn stop(
        &mut self,
        machine: &mut Machine,
        input: &str,
        typed: Option<&crate::Input>,
        report: Report,
        out: &mut impl Write,
    ) -> io::Result<()> {
        let current = machine.snapshot();
        let (memory, state) = if let Some(previous) = &self.previous {
            self.number += 1;
            changes(previous, &current)
        } else if self.baseline {
            (Vec::new(), initial(&current))
        } else {
            self.previous = Some(current);
            return Ok(());
        };
        let row = Move {
            report,
            r#move: self.number,
            input: self.previous.as_ref().map(|_| match typed {
                Some(value) => json!(value),
                None => json!(input),
            }),
            baseline: self
                .previous
                .is_none()
                .then(|| Baseline::new(machine))
                .transpose()?,
            execution: self.execution.as_ref(),
            memory,
            state,
        };
        serde_json::to_writer(&mut *out, &row)?;
        if let Some(execution) = &mut self.execution {
            execution.events.clear();
            execution.covered.clear();
        }
        self.previous = Some(current);
        writeln!(out)
    }
}

#[derive(Default, Serialize)]
pub(super) struct Execution {
    #[serde(skip)]
    pub(super) paths: Paths,
    covered: Vec<u32>,
    events: Vec<Event>,
}

#[derive(Serialize)]
#[serde(rename_all = "lowercase")]
enum Event {
    Step(u32),
    Read(u32, u32, u8, u16),
    Write(u32, u32, u8, u16, u16),
    Reset(u32),
    Call(u32, u32, Vec<u16>),
    Leave(u32, u32, Option<u16>),
    Branch(u32, bool),
    Random(u32, i16, u16),
}

impl Observer for Execution {
    const STEPS: bool = true;
    const MEMORY: bool = true;
    const FLOW: bool = true;

    fn step(&mut self, machine: &Machine, pc: u32) -> bool {
        if !self.paths.executed.contains(pc) {
            self.paths.step(machine, pc);
            self.covered.push(pc);
        }
        self.events.push(Event::Step(pc));
        true
    }
    fn read(&mut self, pc: u32, address: u32, size: u8, value: u16) {
        self.events.push(Event::Read(pc, address, size, value));
    }
    fn write(&mut self, pc: u32, address: u32, size: u8, old: u16, new: u16) {
        self.events.push(Event::Write(pc, address, size, old, new));
    }
    fn reset(&mut self, pc: u32) {
        self.events.push(Event::Reset(pc));
    }
    fn call(&mut self, pc: u32, routine: u32, arguments: &[u16]) {
        self.events
            .push(Event::Call(pc, routine, arguments.to_vec()));
    }
    fn leave(&mut self, pc: u32, resume: u32, value: Option<u16>) {
        self.events.push(Event::Leave(pc, resume, value));
    }
    fn branch(&mut self, pc: u32, taken: bool) {
        self.paths.branch(pc, taken);
        self.events.push(Event::Branch(pc, taken));
    }
    fn random(&mut self, pc: u32, range: i16, value: u16) {
        self.events.push(Event::Random(pc, range, value));
    }
}
