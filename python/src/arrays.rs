//! Numbers from and to NumPy.
use numpy::{Element, PyArray1, PyArray2, PyArrayMethods, PyReadonlyArrayDyn};
use pyo3::{
    exceptions::{PyTypeError, PyValueError},
    prelude::*,
    types::PyDict,
};
use std::{fmt::Display, ops::Range};

/// Numbers in the order of rows, and the shape that they had.
pub struct Numbers<T> {
    pub values: Vec<T>,
    pub shape: Vec<usize>,
}

/// Read whole numbers of any type that all fit in `T`.
pub fn numbers<T: TryFrom<i64>>(value: &Bound<'_, PyAny>, name: &str) -> PyResult<Numbers<T>> {
    let numpy = value.py().import("numpy")?;
    let array = numpy.call_method1("asarray", (value,))?;
    let kind: String = array.getattr("dtype")?.getattr("kind")?.extract()?;
    let empty = array.getattr("size")?.extract::<usize>()? == 0;
    if !empty && kind != "i" && kind != "u" {
        let found = array.getattr("dtype")?;
        let text = format!("{name} takes whole numbers, not {found}");
        return Err(PyTypeError::new_err(text));
    }
    let shape = array.getattr("shape")?.extract()?;
    let options = PyDict::new(value.py());
    options.set_item("dtype", "int64")?;
    let array = numpy.call_method("ascontiguousarray", (array,), Some(&options))?;
    let array: PyReadonlyArrayDyn<i64> = array.extract()?;
    let fit = |&n: &i64| T::try_from(n).map_err(|_| wrong(name, format!("no place for {n}")));
    let values = array.as_slice()?.iter().map(fit).collect::<PyResult<_>>()?;
    Ok(Numbers { values, shape })
}

pub fn wrong(name: &str, what: impl Display) -> PyErr {
    PyValueError::new_err(format!("{name}: {what}"))
}

impl<T> Numbers<T> {
    /// The values of an array of one dimension, with a length if one is given.
    pub fn row(self, name: &str, length: Option<usize>) -> PyResult<Vec<T>> {
        match (&self.shape[..], length) {
            (&[found], Some(length)) if found != length => {
                Err(wrong(name, format!("{found} values for {length}")))
            }
            ([_], _) => Ok(self.values),
            _ => Err(wrong(name, "not one dimension")),
        }
    }
}

pub fn row<T: TryFrom<i64>>(value: &Bound<'_, PyAny>, name: &str) -> PyResult<Vec<T>> {
    numbers(value, name)?.row(name, None)
}

/// Pairs of the start and the end of a range of addresses.
pub fn ranges(value: &Bound<'_, PyAny>) -> PyResult<Vec<Range<u32>>> {
    let Numbers { values, shape } = numbers::<u32>(value, "ranges")?;
    if !values.is_empty() && !matches!(shape[..], [_, 2]) {
        return Err(wrong("ranges", "not pairs of start and end"));
    }
    let pairs = values.as_chunks::<2>().0.iter();
    let ranges = pairs.map(|&[start, end]| match start <= end {
        true => Ok(start..end),
        false => Err(wrong("ranges", format!("{start} is after {end}"))),
    });
    ranges.collect()
}

/// An array that has the values and cannot be written.
pub fn column<T: Element>(py: Python<'_>, values: Vec<T>) -> Py<PyArray1<T>> {
    let array = PyArray1::from_vec(py, values);
    array.readwrite().make_nonwriteable();
    array.unbind()
}

/// An array with rows of `width` values.
pub fn table<T: Element>(
    py: Python<'_>,
    values: Vec<T>,
    height: usize,
    width: usize,
) -> PyResult<Bound<'_, PyArray2<T>>> {
    PyArray1::from_vec(py, values).reshape([height, width])
}

/// The place that an index stands for, from the end if it is negative.
pub fn place(index: i64, length: usize) -> Option<usize> {
    let index = match index < 0 {
        true => index.checked_add_unsigned(length as u64)?,
        false => index,
    };
    usize::try_from(index).ok().filter(|&n| n < length)
}
