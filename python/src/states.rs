//! Sequences of states.
use crate::{
    arrays::{Numbers, column, numbers, place, row, table, wrong},
    program::{Coverage, Goal, Mask, objects},
    turns::{Repeated, Turns, code},
    work::{Many, cancellable, work},
};
use dezorkify::{Config, Input, Job, Plan, Program, Prompt, Snapshot, poke_all, run_turns, unique};
use numpy::{PyArray1, PyArray2};
use pyo3::{
    exceptions::{PyIndexError, PyTypeError, PyValueError},
    prelude::*,
    types::PySlice,
};
use rayon::prelude::*;
use std::sync::{Arc, LazyLock};

type Column<'py, T> = Bound<'py, PyArray1<T>>;
type Table<'py, T> = Bound<'py, PyArray2<T>>;

/// A mask that leaves out nothing.
pub static EVERYTHING: LazyLock<dezorkify::Mask> =
    LazyLock::new(|| dezorkify::Mask::new(&[], false));

#[pyclass(frozen, module = "dezorkify")]
pub struct States {
    pub program: Arc<Program>,
    pub config: Config,
    pub all: Arc<Many<Snapshot>>,
}

/// A routine that runs.
#[pyclass(frozen, get_all, module = "dezorkify")]
pub struct Frame {
    routine: u32,
    resume: u32,
    store: Option<u8>,
    arguments: u8,
    locals: Vec<u16>,
    stack: Vec<u16>,
}

#[pymethods]
impl Frame {
    fn __repr__(&self) -> String {
        let Frame {
            routine,
            resume,
            store,
            arguments,
            locals,
            stack,
        } = self;
        let store = store.map_or("None".into(), |s| s.to_string());
        format!(
            "Frame(routine={routine}, resume={resume}, store={store}, arguments={arguments}, \
             locals={locals:?}, stack={stack:?})"
        )
    }
}

impl States {
    pub fn with(&self, all: Vec<Snapshot>) -> Self {
        States {
            program: self.program.clone(),
            config: self.config.clone(),
            all: Arc::new(all.into()),
        }
    }

    /// Whether states of the other can be with these.
    pub fn fits(&self, other: &Self) -> PyResult<()> {
        let screen = |c: &Config| (c.columns, c.rows, c.interpreter);
        match Arc::ptr_eq(&self.program, &other.program)
            && screen(&self.config) == screen(&other.config)
        {
            true => Ok(()),
            false => Err(PyValueError::new_err(
                "the states are of another program or screen",
            )),
        }
    }

    fn at(&self, index: i64) -> PyResult<&Snapshot> {
        let found = place(index, self.all.len()).map(|n| &self.all[n]);
        found.ok_or_else(|| PyIndexError::new_err(format!("no state {index}")))
    }

    /// Addresses of values of `size` bytes that can be read.
    fn addresses(&self, value: &Bound<'_, PyAny>, size: u32) -> PyResult<Vec<u32>> {
        let addresses: Vec<u32> = row(value, "addresses")?;
        let end = self.program.story().layout().length.min(1 << 16);
        let outside = addresses.iter().find(|&&at| at > end - size);
        match outside {
            Some(at) => Err(PyIndexError::new_err(format!("no memory at {at:#x}"))),
            None => Ok(addresses),
        }
    }

    /// `width` values of each state.
    fn read<'py, T: numpy::Element>(
        &self,
        py: Python<'py>,
        width: usize,
        read: impl Fn(&Snapshot, usize) -> T + Sync,
    ) -> PyResult<Table<'py, T>> {
        let height = self.all.len();
        let values = work(py, || {
            let read = |n| read(&self.all[n / width], n % width);
            (0..height * width).into_par_iter().map(read).collect()
        })?;
        table(py, values, height, width)
    }
}

/// The parent and the line of each job, with -1 for no line.
struct Pairs {
    parent: Vec<i64>,
    line: Vec<i64>,
}

impl Pairs {
    fn new(
        states: usize,
        lines: Option<usize>,
        parents: Option<&Bound<'_, PyAny>>,
        which: Option<&Bound<'_, PyAny>>,
    ) -> PyResult<Self> {
        let places = |value, name: &str, length: usize| -> PyResult<Vec<i64>> {
            let places: Vec<i64> = row(value, name)?;
            match places.iter().find(|&&n| !(0..length as i64).contains(&n)) {
                Some(n) => Err(PyIndexError::new_err(format!("{name}: no {n} of {length}"))),
                None => Ok(places),
            }
        };
        let (parent, line) = match (lines, parents, which) {
            (Some(lines), Some(parents), Some(which)) => {
                let parent = places(parents, "parents", states)?;
                let line = places(which, "which", lines)?;
                if parent.len() != line.len() {
                    return Err(wrong("which", "not as long as parents"));
                }
                (parent, line)
            }
            (None, Some(parents), None) => {
                let parent = places(parents, "parents", states)?;
                let line = vec![-1; parent.len()];
                (parent, line)
            }
            (Some(lines), None, None) => {
                let jobs = states.checked_mul(lines);
                let jobs = jobs.ok_or_else(|| wrong("lines", "too many jobs"))?;
                let pair = |n| ((n / lines) as i64, (n % lines) as i64);
                (0..jobs).map(pair).unzip()
            }
            (None, None, None) => ((0..states as i64).collect(), vec![-1; states]),
            _ => {
                let text = "lines with parents need which, and which needs both";
                return Err(PyTypeError::new_err(text));
            }
        };
        Ok(Pairs { parent, line })
    }
}

#[pymethods]
impl States {
    fn __len__(&self) -> usize {
        self.all.len()
    }

    fn __repr__(&self) -> String {
        format!("<{} States>", self.all.len())
    }

    fn __getitem__(&self, index: &Bound<'_, PyAny>) -> PyResult<Self> {
        let all = &self.all;
        if let Ok(slice) = index.cast::<PySlice>() {
            let part = slice.indices(all.len() as isize)?;
            let places = (0..part.slicelength as isize).map(|n| part.start + n * part.step);
            return Ok(self.with(places.map(|n| all[n as usize].clone()).collect()));
        }
        if let Ok(index) = index.extract::<i64>() {
            return Ok(self.with(vec![self.at(index)?.clone()]));
        }
        let numpy = index.py().import("numpy")?;
        let array = numpy.call_method1("asarray", (index,))?;
        let kind: String = array.getattr("dtype")?.getattr("kind")?.extract()?;
        let places = match kind == "b" {
            true => {
                let shape: Vec<usize> = array.getattr("shape")?.extract()?;
                if shape != [all.len()] {
                    let text = format!("{shape:?} booleans for {} states", all.len());
                    return Err(PyIndexError::new_err(text));
                }
                numpy.call_method1("flatnonzero", (array,))?
            }
            false => array,
        };
        let places: Vec<i64> = row(&places, "index")?;
        let states = places.into_iter().map(|n| self.at(n).cloned());
        Ok(self.with(states.collect::<PyResult<_>>()?))
    }

    fn __add__(&self, other: &Self) -> PyResult<Self> {
        self.fits(other)?;
        Ok(self.with(self.all.iter().chain(&**other.all).cloned().collect()))
    }

    /// What each state waits for, or why it waits for nothing.
    fn stop(&self, py: Python<'_>) -> Py<PyArray1<u8>> {
        let stop = |s: &Snapshot| match s.prompt() {
            Prompt::Line => code::LINE,
            Prompt::Key => code::KEY,
            Prompt::Quit => code::QUIT,
            Prompt::Fault => code::FAULT,
            Prompt::None => code::BUDGET,
        };
        column(py, self.all.iter().map(stop).collect())
    }

    #[pyo3(signature = (mask = None))]
    fn hash<'py>(&self, py: Python<'py>, mask: Option<&Mask>) -> PyResult<Column<'py, u64>> {
        let mask = mask.map_or(&*EVERYTHING, |mask| &mask.0);
        let hashes = work(py, || {
            let hashes = self.all.par_iter().map(|s| s.hash_without(mask));
            hashes.collect()
        })?;
        Ok(PyArray1::from_vec(py, hashes))
    }

    #[pyo3(signature = (mask = None))]
    fn unique<'py>(&self, py: Python<'py>, mask: Option<&Mask>) -> PyResult<Column<'py, i64>> {
        let mask = mask.map_or(&*EVERYTHING, |mask| &mask.0);
        let places = work(py, || unique(&self.all, mask))?;
        let places = places.into_iter().map(|n| n as i64);
        Ok(PyArray1::from_vec(py, places.collect()))
    }

    #[pyo3(signature = (other, mask = None))]
    fn same<'py>(
        &self,
        py: Python<'py>,
        other: &Self,
        mask: Option<&Mask>,
    ) -> PyResult<Column<'py, bool>> {
        self.fits(other)?;
        if self.all.len() != other.all.len() {
            let text = format!("{} for {} states", other.all.len(), self.all.len());
            return Err(wrong("other", text));
        }
        let mask = mask.map_or(&*EVERYTHING, |mask| &mask.0);
        let same = work(py, || {
            let pairs = self.all.par_iter().zip(&**other.all);
            pairs.map(|(a, b)| a.same_without(b, mask)).collect()
        })?;
        Ok(PyArray1::from_vec(py, same))
    }

    fn words<'py>(
        &self,
        py: Python<'py>,
        addresses: &Bound<'py, PyAny>,
    ) -> PyResult<Table<'py, u16>> {
        let addresses = self.addresses(addresses, 2)?;
        self.read(py, addresses.len(), |s, n| {
            s.word(&self.program, addresses[n]).unwrap_or(0)
        })
    }

    fn bytes<'py>(
        &self,
        py: Python<'py>,
        addresses: &Bound<'py, PyAny>,
    ) -> PyResult<Table<'py, u8>> {
        let addresses = self.addresses(addresses, 1)?;
        self.read(py, addresses.len(), |s, n| {
            s.byte(&self.program, addresses[n]).unwrap_or(0)
        })
    }

    fn globals<'py>(&self, py: Python<'py>) -> PyResult<Table<'py, u16>> {
        self.read(py, 240, |s, n| s.global(&self.program, n as u8 + 16))
    }

    fn score<'py>(&self, py: Python<'py>) -> Option<Column<'py, i16>> {
        if self.program.story().layout().version != 3 {
            return None;
        }
        let scores = self.all.iter().map(|s| s.score(&self.program));
        Some(PyArray1::from_vec(py, scores.collect::<Option<_>>()?))
    }

    fn memory<'py>(&self, py: Python<'py>, index: i64) -> PyResult<Column<'py, u8>> {
        Ok(PyArray1::from_vec(py, self.at(index)?.memory()))
    }

    fn objects<'py>(&self, py: Python<'py>, index: i64) -> PyResult<Bound<'py, PyAny>> {
        let found = self.at(index)?.objects(&self.program);
        let found = found.map_err(|e| PyValueError::new_err(e.to_string()))?;
        let all: Vec<_> = (1..=found.count()).filter_map(|id| found.get(id)).collect();
        objects(py, &all)
    }

    fn frames(&self, index: i64) -> PyResult<Vec<Frame>> {
        let mut machine = dezorkify::Machine::new(self.program.clone(), self.config.clone());
        let restored = machine.restore(self.at(index)?);
        restored.map_err(|e| PyValueError::new_err(e.to_string()))?;
        let frame = |f: dezorkify::Frame| Frame {
            routine: f.routine,
            resume: f.resume,
            store: f.store,
            arguments: f.arguments,
            locals: f.locals,
            stack: f.stack,
        };
        Ok(machine.frames().into_iter().map(frame).collect())
    }

    fn poke(
        &self,
        py: Python<'_>,
        addresses: &Bound<'_, PyAny>,
        values: &Bound<'_, PyAny>,
    ) -> PyResult<Self> {
        let addresses: Vec<u32> = row(addresses, "addresses")?;
        let end = self.program.story().layout().static_base;
        if let Some(at) = addresses.iter().find(|&&at| at >= end) {
            let text = format!("no dynamic memory at {at:#x}");
            return Err(PyIndexError::new_err(text));
        }
        let (n, k) = (self.all.len(), addresses.len());
        let Numbers { values, shape } = numbers::<u8>(values, "values")?;
        let step = match shape {
            shape if shape == [k] => 0,
            shape if shape == [n, k] => k,
            shape => {
                return Err(wrong(
                    "values",
                    format!("{shape:?} for [{k}] or [{n}, {k}]"),
                ));
            }
        };
        let states = work(py, || {
            let values = |n| &values[n * step..n * step + k];
            poke_all(&self.program, &self.config, &self.all, &addresses, values)
        })?;
        let states = states.map_err(|e| PyValueError::new_err(e.to_string()))?;
        Ok(self.with(states))
    }

    #[allow(clippy::too_many_arguments)]
    #[pyo3(signature = (lines = None, parents = None, which = None, *, key = None, timeout = false,
        seeds = None, draws = None, goal = None, coverage = None, text = true, budget = 10_000_000,
        threads = 0))]
    fn run(
        &self,
        py: Python<'_>,
        lines: Option<Vec<String>>,
        parents: Option<&Bound<'_, PyAny>>,
        which: Option<&Bound<'_, PyAny>>,
        key: Option<&Bound<'_, PyAny>>,
        timeout: bool,
        seeds: Option<&Bound<'_, PyAny>>,
        draws: Option<&Bound<'_, PyAny>>,
        goal: Option<&Goal>,
        coverage: Option<&Coverage>,
        text: bool,
        budget: u64,
        threads: usize,
    ) -> PyResult<Turns> {
        if timeout && (lines.is_some() || key.is_some()) {
            let text = "timeout takes the place of lines and key";
            return Err(PyTypeError::new_err(text));
        }
        let Pairs { parent, line } =
            Pairs::new(self.all.len(), lines.as_ref().map(Vec::len), parents, which)?;
        let jobs = parent.len();
        // A number is a key for all jobs.
        let keys: Option<Vec<u8>> = match key {
            None => None,
            Some(key) => {
                let keys = numbers(key, "key")?;
                Some(match keys.shape.is_empty() {
                    true => vec![keys.values[0]; jobs],
                    false => keys.row("key", Some(jobs))?,
                })
            }
        };
        let seeds: Option<Vec<u32>> = match seeds {
            None => None,
            Some(seeds) => Some(numbers(seeds, "seeds")?.row("seeds", Some(jobs))?),
        };
        let (draws, drawn) = match draws {
            None => (Vec::new(), 0),
            Some(draws) => {
                let Numbers { values, shape } = numbers::<u16>(draws, "draws")?;
                match shape[..] {
                    [rows, width] if rows == jobs => (values, width),
                    _ => return Err(wrong("draws", format!("{shape:?} for [{jobs}, k]"))),
                }
            }
        };
        let goal = goal.map(|goal| goal.of(&self.program)).transpose()?;
        let known = coverage.map(|c| c.pcs().clone());
        let config = Config {
            text,
            ..self.config.clone()
        };
        let input = |from: &Snapshot, n: usize| {
            let key = keys.as_ref().map(|keys| Input::Key(keys[n]));
            let line = lines.as_ref().map(|all| &all[line[n] as usize]);
            match from.prompt() {
                _ if timeout => Some(Input::Timeout),
                Prompt::Key if key.is_some() => key,
                _ => line.map(|line| Input::Line(line.clone())).or(key),
            }
        };
        let batch = cancellable(py, threads, |cancel| {
            let plan = Plan {
                config: &config,
                budget,
                goal,
                known: known.as_ref(),
                cancel,
            };
            run_turns(&self.program, &plan, jobs, |n| {
                let from = &self.all[parent[n] as usize];
                Job {
                    input: input(from, n),
                    seed: seeds.as_ref().map(|seeds| seeds[n]),
                    draws: &draws[n * drawn..(n + 1) * drawn],
                    ..Job::new(from)
                }
            })
        })?;
        let batch = batch.ok_or_else(|| PyValueError::new_err("the batch was cancelled"))?;
        if let Some(coverage) = coverage {
            coverage.pcs().merge(&batch.fresh);
        }
        Turns::new(py, self, batch.rows, parent, line, text, coverage.is_some())
    }
}

/// Give one state the lines again and again until it comes again or the story ends.
#[pyfunction]
#[pyo3(signature = (state, lines, key = 13, turns = 1000, budget = 10_000_000))]
pub fn repeat(
    py: Python<'_>,
    state: &States,
    lines: Vec<String>,
    key: u8,
    turns: usize,
    budget: u64,
) -> PyResult<Repeated> {
    let [from] = &**state.all else {
        return Err(wrong("state", format!("{} for one", state.all.len())));
    };
    let config = Config {
        text: true,
        ..state.config.clone()
    };
    let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
    let found = cancellable(py, 0, |cancel| {
        let program = &state.program;
        dezorkify::repeat_until(program, &config, from, &lines, key, turns, budget, cancel)
    })?;
    Repeated::new(py, state, found)
}
