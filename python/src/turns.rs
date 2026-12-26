//! What came of batches, as columns.
use crate::{
    arrays::{column, place},
    states::States,
    work::work,
};
use dezorkify::{End, InputError, Output, Row, Snapshot, Stop};
use numpy::{PyArray1, PyArrayMethods};
use pyo3::{
    exceptions::{PyIndexError, PyValueError},
    prelude::*,
    sync::PyOnceLock,
};
use rayon::prelude::*;
use std::{ops::Range, sync::Arc};
use xxhash_rust::xxh3::xxh3_64;

/// The values of the class `Stop` of the package.
pub mod code {
    pub const LINE: u8 = 0;
    pub const KEY: u8 = 1;
    pub const QUIT: u8 = 2;
    pub const BUDGET: u8 = 3;
    pub const GOAL: u8 = 4;
    pub const FAULT: u8 = 5;
    pub const REFUSED: u8 = 6;
}

fn number(stop: &Result<Stop, InputError>) -> u8 {
    match stop {
        Ok(Stop::Line { .. }) => code::LINE,
        Ok(Stop::Key { .. }) => code::KEY,
        Ok(Stop::Quit) => code::QUIT,
        Ok(Stop::Budget) => code::BUDGET,
        Ok(Stop::Observer) => code::GOAL,
        Ok(Stop::Fault(_)) => code::FAULT,
        Err(_) => code::REFUSED,
    }
}

type Column<T> = Py<PyArray1<T>>;
/// The row, start and end of each range.
type Changes = (Column<i64>, Column<u32>, Column<u32>);

fn changes(py: Python<'_>, all: &[Vec<Range<u32>>]) -> Changes {
    let rows = all
        .iter()
        .zip(0..)
        .flat_map(|(c, n)| c.iter().map(move |_| n));
    let ranges = || all.iter().flatten();
    (
        column(py, rows.collect()),
        column(py, ranges().map(|r| r.start).collect()),
        column(py, ranges().map(|r| r.end).collect()),
    )
}

#[pyclass(frozen, module = "dezorkify")]
pub struct Turns {
    #[pyo3(get)]
    states: Py<States>,
    #[pyo3(get)]
    parent: Column<i64>,
    #[pyo3(get)]
    line: Column<i64>,
    #[pyo3(get)]
    stop: Column<u8>,
    #[pyo3(get)]
    pc: Column<u32>,
    #[pyo3(get)]
    steps: Column<u64>,
    #[pyo3(get)]
    room: Column<u8>,
    #[pyo3(get)]
    typed: Column<u8>,
    #[pyo3(get)]
    timer: Column<u16>,
    #[pyo3(get)]
    fresh: Option<Column<u32>>,
    /// The states that the jobs began with.
    from: Arc<[Snapshot]>,
    /// None if the text was dropped.
    outputs: Option<Vec<Output>>,
    stops: Vec<Result<Stop, InputError>>,
    text_hash: PyOnceLock<Column<u64>>,
}

impl Turns {
    pub fn new(
        py: Python<'_>,
        from: &States,
        rows: Vec<Row>,
        parent: Vec<i64>,
        line: Vec<i64>,
        text: bool,
        covered: bool,
    ) -> PyResult<Self> {
        let prompt = |stop: &Result<Stop, InputError>| match *stop {
            Ok(Stop::Line { timer, room, typed }) => (timer, room, typed),
            Ok(Stop::Key { timer }) => (timer, 0, 0),
            _ => (None, 0, 0),
        };
        let prompts = || rows.iter().map(|row| prompt(&row.stop));
        let timers = prompts().map(|(timer, ..)| timer.map_or(0, |t| t.tenths));
        let states = rows.iter().map(|row| row.snapshot.clone()).collect();
        Ok(Turns {
            states: Py::new(py, from.with(states))?,
            parent: column(py, parent),
            line: column(py, line),
            stop: column(py, rows.iter().map(|row| number(&row.stop)).collect()),
            pc: column(py, rows.iter().map(|row| row.pc).collect()),
            steps: column(py, rows.iter().map(|row| row.steps).collect()),
            room: column(py, prompts().map(|(_, room, _)| room).collect()),
            typed: column(py, prompts().map(|(.., typed)| typed).collect()),
            timer: column(py, timers.collect()),
            fresh: covered.then(|| column(py, rows.iter().map(|row| row.fresh).collect())),
            from: from.all.clone(),
            stops: rows.iter().map(|row| row.stop).collect(),
            outputs: text.then(|| rows.into_iter().map(|row| row.output).collect()),
            text_hash: PyOnceLock::new(),
        })
    }

    fn place(&self, index: i64) -> PyResult<usize> {
        let found = place(index, self.stops.len());
        found.ok_or_else(|| PyIndexError::new_err(format!("no turn {index}")))
    }

    fn outputs(&self) -> PyResult<&[Output]> {
        let none = || PyValueError::new_err("the batch ran without text");
        self.outputs.as_deref().ok_or_else(none)
    }

    fn output(&self, index: i64) -> PyResult<&Output> {
        let place = self.place(index)?;
        Ok(&self.outputs()?[place])
    }
}

#[pymethods]
impl Turns {
    fn __len__(&self) -> usize {
        self.stops.len()
    }

    fn __repr__(&self) -> String {
        format!("<{} Turns>", self.stops.len())
    }

    fn text(&self, index: i64) -> PyResult<&str> {
        Ok(&self.output(index)?.text)
    }

    fn texts(&self) -> PyResult<Vec<&str>> {
        Ok(self.outputs()?.iter().map(|o| &*o.text).collect())
    }

    #[getter]
    fn text_hash(&self, py: Python<'_>) -> PyResult<Column<u64>> {
        let outputs = self.outputs()?;
        let hashes = self.text_hash.get_or_try_init(py, || {
            let hash = |o: &Output| xxh3_64(o.text.as_bytes());
            let hashes = work(py, || outputs.par_iter().map(hash).collect())?;
            Ok::<_, PyErr>(column(py, hashes))
        });
        Ok(hashes?.clone_ref(py))
    }

    fn windows(&self, index: i64) -> PyResult<Vec<(u8, String)>> {
        Ok(self.output(index)?.windows.clone())
    }

    fn upper(&self, index: i64) -> PyResult<Vec<String>> {
        Ok(self.output(index)?.upper.clone())
    }

    /// The text of a fault or a refusal.
    fn error(&self, index: i64) -> PyResult<Option<String>> {
        Ok(match &self.stops[self.place(index)?] {
            Ok(Stop::Fault(fault)) => Some(fault.to_string()),
            Err(error) => Some(error.to_string()),
            _ => None,
        })
    }

    fn changes(&self, py: Python<'_>) -> PyResult<Changes> {
        let states = &self.states.get().all;
        let parent = self.parent.bind(py).readonly();
        let parent = parent.as_slice()?;
        let all: Vec<_> = work(py, || {
            let pairs = states.par_iter().zip(parent);
            let pairs = pairs.map(|(s, &n)| s.changes(&self.from[n as usize]));
            pairs.collect()
        })?;
        Ok(changes(py, &all))
    }
}

/// What came of repeated input.
#[pyclass(frozen, module = "dezorkify")]
pub struct Repeated {
    /// Why it ended.
    #[pyo3(get)]
    end: &'static str,
    #[pyo3(get)]
    tail: Option<usize>,
    #[pyo3(get)]
    period: Option<usize>,
    #[pyo3(get)]
    error: Option<String>,
    #[pyo3(get)]
    last: Py<States>,
    #[pyo3(get)]
    stop: Column<u8>,
    #[pyo3(get)]
    steps: Column<u64>,
    #[pyo3(get)]
    draws: Column<u32>,
    #[pyo3(get)]
    restarts: Column<u32>,
    #[pyo3(get)]
    frames: Column<u32>,
    turns: Vec<dezorkify::Turn>,
}

impl Repeated {
    pub fn new(py: Python<'_>, from: &States, found: dezorkify::Repeated) -> PyResult<Self> {
        let dezorkify::Repeated { turns, end, last } = found;
        let (tail, period) = match end {
            End::Repeats { tail, period } => (Some(tail), Some(period)),
            _ => (None, None),
        };
        let (end, error) = match end {
            End::Repeats { .. } => ("repeats", None),
            End::Quit => ("quit", None),
            End::Fault(fault) => ("fault", Some(fault.to_string())),
            End::Budget => ("budget", None),
            End::Turns => ("turns", None),
            End::Refused(error) => ("refused", Some(error.to_string())),
            End::Cancelled => ("cancelled", None),
        };
        Ok(Repeated {
            end,
            tail,
            period,
            error,
            last: Py::new(py, from.with([last].into()))?,
            stop: column(py, turns.iter().map(|t| number(&Ok(t.stop))).collect()),
            steps: column(py, turns.iter().map(|t| t.steps).collect()),
            draws: column(py, turns.iter().map(|t| t.draws).collect()),
            restarts: column(py, turns.iter().map(|t| t.restarts).collect()),
            frames: column(py, turns.iter().map(|t| t.frames).collect()),
            turns,
        })
    }
}

#[pymethods]
impl Repeated {
    fn __len__(&self) -> usize {
        self.turns.len()
    }

    fn __repr__(&self) -> String {
        format!("<Repeated {} after {} turns>", self.end, self.turns.len())
    }

    fn texts(&self) -> Vec<&str> {
        self.turns.iter().map(|t| &*t.text).collect()
    }

    fn changes(&self, py: Python<'_>) -> Changes {
        let all: Vec<_> = self.turns.iter().map(|t| t.changes.clone()).collect();
        changes(py, &all)
    }
}
