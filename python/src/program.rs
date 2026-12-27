//! Stories, and what a batch is told about them.
use crate::{
    arrays::{ranges, row, wrong},
    explored::Explored,
    facts::Facts,
    states::States,
    turns::Turns,
    work::cancellable,
};
use dezorkify::{
    Config, Exploration, Info, Job, Machine, Pcs, Plan, Story, audit, disassemble_with, explore,
    run_turns,
};
use pyo3::{exceptions::PyValueError, prelude::*};
use serde::Serialize;
use std::{
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

#[pyclass(frozen, module = "dezorkify")]
pub struct Program(pub Arc<dezorkify::Program>);

/// What the module `json` makes of a value.
pub fn objects<'py>(py: Python<'py>, value: &impl Serialize) -> PyResult<Bound<'py, PyAny>> {
    let text = serde_json::to_string(value).map_err(|e| PyValueError::new_err(e.to_string()))?;
    py.import("json")?.call_method1("loads", (text,))
}

fn invalid(error: dezorkify::Error) -> PyErr {
    PyValueError::new_err(error.to_string())
}

#[pymethods]
impl Program {
    #[new]
    #[pyo3(signature = (data, compiled = true))]
    fn new(py: Python<'_>, data: Vec<u8>, compiled: bool) -> PyResult<Self> {
        let make = match compiled {
            true => dezorkify::Program::new,
            false => dezorkify::Program::interpreted,
        };
        py.detach(|| Ok(Program(make(Story::new(data).map_err(invalid)?))))
    }

    #[staticmethod]
    #[pyo3(signature = (path, compiled = true))]
    fn open(py: Python<'_>, path: PathBuf, compiled: bool) -> PyResult<Self> {
        let data = std::fs::read(&path)?;
        Self::new(py, data, compiled).map_err(|e| wrong(&path.display().to_string(), e.value(py)))
    }

    #[getter]
    fn version(&self) -> u8 {
        self.0.story().layout().version
    }

    #[getter]
    fn sha256(&self) -> String {
        self.0.story().sha256()
    }

    #[getter]
    fn dictionary(&self) -> PyResult<Vec<String>> {
        let words = self.0.story().dictionary().map_err(invalid)?;
        Ok(words.into_iter().map(|word| word.text).collect())
    }

    /// The text at an address of the file, and the address after it.
    fn text(&self, address: u32) -> PyResult<(String, u32)> {
        self.0.story().text(address).map_err(invalid)
    }

    /// The facts of the story in a file.
    fn facts(&self, py: Python<'_>, path: PathBuf) -> PyResult<Facts> {
        let data = std::fs::read(&path)?;
        let found = py.detach(|| dezorkify::Facts::read(&data, self.0.story()));
        found
            .map(Facts)
            .map_err(|e| wrong(&path.display().to_string(), e))
    }

    /// An interpretation of the code by its facts.
    fn idioms<'py>(&self, py: Python<'py>, facts: &Facts) -> PyResult<Bound<'py, PyAny>> {
        let found = py.detach(|| dezorkify::interpret(self.0.story(), &facts.0));
        objects(py, &found.map_err(invalid)?)
    }

    fn info<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        objects(py, &Info::new(self.0.story()).map_err(invalid)?)
    }

    #[pyo3(signature = (routines = None, sweep = true))]
    fn disasm<'py>(
        &self,
        py: Python<'py>,
        routines: Option<&Bound<'py, PyAny>>,
        sweep: bool,
    ) -> PyResult<Bound<'py, PyAny>> {
        let routines = routines.map_or(Ok(vec![]), |r| row(r, "routines"))?;
        let story = self.0.story();
        let found = py.detach(|| disassemble_with(story, &routines, sweep, |_, _| ()));
        objects(py, &found)
    }

    fn audit<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let found = py.detach(|| audit(self.0.story()));
        objects(py, &found)
    }

    #[pyo3(signature = (seeds = None, columns = 80, rows = 24, interpreter = 6, budget = 10_000_000, *, coverage = None))]
    #[expect(clippy::too_many_arguments, reason = "each has a name")]
    fn start(
        &self,
        py: Python<'_>,
        seeds: Option<&Bound<'_, PyAny>>,
        columns: u8,
        rows: u8,
        interpreter: u8,
        budget: u64,
        coverage: Option<&Coverage>,
    ) -> PyResult<Turns> {
        let seeds: Vec<u32> = seeds.map_or(Ok(vec![1]), |s| row(s, "seeds"))?;
        let config = Config {
            columns,
            rows,
            interpreter,
            ..Config::default()
        };
        let first = Machine::new(self.0.clone(), config.clone()).snapshot();
        let count = seeds.len();
        let known = coverage.map(|c| c.pcs().clone());
        let turns = cancellable(py, 0, |cancel| {
            let plan = Plan {
                config: &config,
                budget,
                goal: None,
                known: known.as_ref(),
                cancel,
            };
            run_turns(&self.0, &plan, count, |n| Job {
                seed: Some(seeds[n]),
                ..Job::new(&first)
            })
        })?;
        let turns = turns.ok_or_else(|| PyValueError::new_err("the batch was cancelled"))?;
        if let Some(coverage) = coverage {
            coverage.pcs().merge(&turns.fresh);
        }
        let states = States {
            program: self.0.clone(),
            config,
            all: Arc::new(vec![first].into()),
        };
        let (none, fresh) = (vec![-1; count], coverage.is_some());
        Turns::new(py, &states, turns.rows, none.clone(), none, true, fresh)
    }

    #[pyo3(signature = (inputs = None, *, seed = 1, players = 100, turns = 60, rounds = 4, budget = 1_000_000, threads = 0))]
    #[expect(clippy::too_many_arguments, reason = "all but one have names")]
    fn explore(
        &self,
        py: Python<'_>,
        inputs: Option<Vec<String>>,
        seed: u32,
        players: usize,
        turns: usize,
        rounds: usize,
        budget: u64,
        threads: usize,
    ) -> PyResult<Explored> {
        let config = Config {
            seed,
            ..Config::default()
        };
        let inputs = inputs.unwrap_or_default();
        let found = cancellable(py, threads, |cancel| {
            let plan = Exploration {
                config: &config,
                budget,
                players,
                turns,
                rounds,
                inputs: &inputs,
                cancel,
            };
            explore(&self.0, &plan, |_, _, _| ())
        })?;
        let found = found.ok_or_else(|| PyValueError::new_err("the exploration was cancelled"))?;
        let all: Vec<_> = found.sides.iter().map(|side| side.state.clone()).collect();
        let states = States {
            program: self.0.clone(),
            config,
            all: Arc::new(all.into()),
        };
        Explored::new(py, states, &found)
    }
}

#[pyclass(frozen, module = "dezorkify")]
pub struct Mask(pub dezorkify::Mask);

#[pymethods]
impl Mask {
    #[new]
    #[pyo3(signature = (ranges = None, random = false))]
    fn new(ranges: Option<&Bound<'_, PyAny>>, random: bool) -> PyResult<Self> {
        let ranges = ranges.map_or(Ok(vec![]), self::ranges)?;
        Ok(Mask(dezorkify::Mask::new(&ranges, random)))
    }
}

#[pyclass(frozen, module = "dezorkify")]
pub struct Goal(dezorkify::Goal);

impl Goal {
    /// The goal, if a story has the addresses that it names.
    pub fn of(&self, program: &dezorkify::Program) -> PyResult<&dezorkify::Goal> {
        let story = program.story();
        let writable = story.layout().static_base;
        let (end, limit) = match &self.0 {
            dezorkify::Goal::Word { address, .. } => (address.saturating_add(2), writable),
            dezorkify::Goal::Changed(ranges) => {
                (ranges.iter().map(|r| r.end).max().unwrap_or(0), writable)
            }
            dezorkify::Goal::At(pc) => (pc.saturating_add(1), story.bytes().len() as u32),
        };
        match end <= limit {
            true => Ok(&self.0),
            false => Err(wrong("goal", format!("the addresses end at {limit:#x}"))),
        }
    }
}

#[pymethods]
impl Goal {
    #[staticmethod]
    fn word(address: u32, value: u16) -> Self {
        Goal(dezorkify::Goal::Word { address, value })
    }

    #[staticmethod]
    fn changed(ranges: &Bound<'_, PyAny>) -> PyResult<Self> {
        Ok(Goal(dezorkify::Goal::Changed(self::ranges(ranges)?)))
    }

    #[staticmethod]
    fn at(pc: u32) -> Self {
        Goal(dezorkify::Goal::At(pc))
    }

    fn __repr__(&self) -> String {
        match &self.0 {
            dezorkify::Goal::Word { address, value } => format!("Goal.word({address}, {value})"),
            dezorkify::Goal::Changed(ranges) => {
                let pairs: Vec<_> = ranges.iter().map(|r| (r.start, r.end)).collect();
                format!("Goal.changed({pairs:?})")
            }
            dezorkify::Goal::At(pc) => format!("Goal.at({pc})"),
        }
    }
}

#[pyclass(frozen, module = "dezorkify")]
#[derive(Default)]
pub struct Coverage(Mutex<Pcs>);

impl Coverage {
    pub fn pcs(&self) -> MutexGuard<'_, Pcs> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[pymethods]
impl Coverage {
    #[new]
    fn new() -> Self {
        Self::default()
    }

    fn __len__(&self) -> usize {
        self.pcs().len()
    }

    fn __contains__(&self, pc: u32) -> bool {
        self.pcs().contains(pc)
    }

    fn __or__(&self, other: &Self) -> Self {
        let mut all = self.pcs().clone();
        let more = other.pcs().clone();
        all.merge(&more);
        Coverage(Mutex::new(all))
    }

    #[pyo3(name = "pcs")]
    fn addresses<'py>(&self, py: Python<'py>) -> Bound<'py, numpy::PyArray1<u32>> {
        numpy::PyArray1::from_vec(py, self.pcs().iter().collect())
    }
}
