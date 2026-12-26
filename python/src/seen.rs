//! The states that a search has met.
use crate::{
    program::Mask,
    states::{EVERYTHING, States},
    work::work_with,
};
use numpy::PyArray1;
use pyo3::prelude::*;
use std::sync::Mutex;

struct Inner {
    /// No states of the program and the screen that all states must have, once there are any.
    kind: Option<States>,
    seen: dezorkify::Seen,
}

#[pyclass(frozen, module = "dezorkify")]
pub struct Seen(Mutex<Inner>);

impl Seen {
    fn count(&self, py: Python<'_>) -> PyResult<usize> {
        work_with(py, &self.0, |inner| inner.seen.len())
    }
}

#[pymethods]
impl Seen {
    #[new]
    #[pyo3(signature = (mask = None))]
    fn new(mask: Option<&Mask>) -> Self {
        let mask = mask.map_or(&*EVERYTHING, |mask| &mask.0);
        Seen(Mutex::new(Inner {
            kind: None,
            seen: dezorkify::Seen::new(mask.clone()),
        }))
    }

    fn __len__(&self, py: Python<'_>) -> PyResult<usize> {
        self.count(py)
    }

    fn __repr__(&self, py: Python<'_>) -> PyResult<String> {
        Ok(format!("<Seen {} states>", self.count(py)?))
    }

    /// Whether each state is new.
    fn add<'py>(&self, py: Python<'py>, states: &States) -> PyResult<Bound<'py, PyArray1<bool>>> {
        let new = work_with(py, &self.0, |Inner { kind, seen }| {
            kind.get_or_insert_with(|| states.with([].into()))
                .fits(states)?;
            Ok::<_, PyErr>(seen.add(&states.all))
        })??;
        Ok(PyArray1::from_vec(py, new))
    }
}
