//! The module `dezorkify._core`.
mod arrays;
mod explored;
mod facts;
mod program;
mod seen;
mod states;
mod turns;
mod work;

use pyo3::prelude::*;
use std::ffi::OsString;

/// Batches allocate and free many small pages on all threads.
#[global_allocator]
static ALLOCATOR: mimalloc::MiMalloc = mimalloc::MiMalloc;

/// Run the command with its arguments, of which the first is its name. Returns whether all went
/// well.
#[pyfunction]
fn command(py: Python<'_>, arguments: Vec<OsString>) -> bool {
    py.detach(|| dezorkify::cli::main(arguments))
}

#[pymodule]
fn _core(module: &Bound<'_, PyModule>) -> PyResult<()> {
    module.add("__version__", env!("CARGO_PKG_VERSION"))?;
    module.add_class::<program::Program>()?;
    module.add_class::<program::Mask>()?;
    module.add_class::<program::Goal>()?;
    module.add_class::<program::Coverage>()?;
    module.add_class::<explored::Explored>()?;
    module.add_class::<facts::Facts>()?;
    module.add_class::<seen::Seen>()?;
    module.add_class::<states::States>()?;
    module.add_class::<states::Frame>()?;
    module.add_class::<turns::Turns>()?;
    module.add_class::<turns::Repeated>()?;
    module.add_function(wrap_pyfunction!(command, module)?)?;
    module.add_function(wrap_pyfunction!(states::repeat, module)?)
}
