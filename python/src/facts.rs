//! What the analysis of p-code found.
use crate::program::objects;
use numpy::PyArray1;
use pyo3::prelude::*;

#[pyclass(frozen, module = "dezorkify")]
pub struct Facts(pub dezorkify::Facts);

#[pymethods]
impl Facts {
    #[getter]
    fn about<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        objects(py, &self.0.about)
    }

    fn pcs<'py>(&self, py: Python<'py>) -> Bound<'py, PyArray1<u32>> {
        PyArray1::from_vec(py, self.0.pcs())
    }

    fn at<'py>(&self, py: Python<'py>, pc: u32) -> PyResult<Bound<'py, PyAny>> {
        objects(py, &self.0.at(pc).collect::<Vec<_>>())
    }
}
