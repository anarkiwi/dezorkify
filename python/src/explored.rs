//! What an exploration found.
use crate::{program::objects, states::States};
use dezorkify::Explored as Found;
use pyo3::prelude::*;

#[pyclass(frozen, get_all, module = "dezorkify")]
pub struct Explored {
    states: Py<States>,
    sides: Py<PyAny>,
    left: Py<PyAny>,
    faults: Py<PyAny>,
}

impl Explored {
    /// The states are those of the sides, in order.
    pub fn new(py: Python<'_>, states: States, found: &Found) -> PyResult<Self> {
        Ok(Explored {
            states: Py::new(py, states)?,
            sides: objects(py, &found.sides)?.unbind(),
            left: objects(py, &found.left)?.unbind(),
            faults: objects(py, &found.faults)?.unbind(),
        })
    }
}
