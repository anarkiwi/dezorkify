//! Work on all threads without the lock of the interpreter.
use pyo3::{exceptions::PyRuntimeError, prelude::*};
use rayon::{ThreadPool, ThreadPoolBuilder};
use std::{
    collections::HashMap,
    sync::{
        Arc, LazyLock, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering::Relaxed},
        mpsc::{RecvTimeoutError, sync_channel},
    },
    time::Duration,
};

/// The pools by process and number of threads. A forked process has none of the threads.
type Pools = Mutex<HashMap<(u32, usize), Arc<ThreadPool>>>;

static POOLS: LazyLock<Pools> = LazyLock::new(Pools::default);

fn pool(threads: usize) -> PyResult<Arc<ThreadPool>> {
    let mut pools = POOLS.lock().unwrap_or_else(PoisonError::into_inner);
    let key = (std::process::id(), threads);
    if let Some(pool) = pools.get(&key) {
        return Ok(pool.clone());
    }
    let pool = ThreadPoolBuilder::new().num_threads(threads).build();
    let pool = pool.map_err(|e| PyRuntimeError::new_err(e.to_string()))?;
    Ok(pools.entry(key).or_insert(Arc::new(pool)).clone())
}

/// Do work that ends on its own soon.
pub fn work<T: Send>(py: Python<'_>, work: impl FnOnce() -> T + Send) -> PyResult<T> {
    let pool = pool(0)?;
    Ok(py.detach(|| pool.install(work)))
}

/// Do work with what a lock guards. The lock is taken outside the pool, as a thread of the pool
/// that waits for others can begin more work, which would then wait for the same lock.
pub fn work_with<S: Send, T: Send>(
    py: Python<'_>,
    lock: &Mutex<S>,
    work: impl FnOnce(&mut S) -> T + Send,
) -> PyResult<T> {
    let pool = pool(0)?;
    Ok(py.detach(|| {
        let mut state = lock.lock().unwrap_or_else(PoisonError::into_inner);
        let state = &mut *state;
        pool.install(|| work(state))
    }))
}

/// How long a signal can go unnoticed.
const LOOK: Duration = Duration::from_millis(100);

/// Do work that ends soon after its flag is set, which a signal does.
pub fn cancellable<T: Send>(
    py: Python<'_>,
    threads: usize,
    work: impl FnOnce(&AtomicBool) -> T + Send,
) -> PyResult<T> {
    let pool = pool(threads)?;
    let cancel = &AtomicBool::new(false);
    py.detach(|| {
        let (send, receive) = sync_channel(1);
        pool.in_place_scope(|scope| {
            scope.spawn(move |_| drop(send.send(work(cancel))));
            loop {
                match receive.recv_timeout(LOOK) {
                    Ok(done) => return Ok(done),
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => {
                        return Err(PyRuntimeError::new_err("the batch did not end"));
                    }
                }
                if let Err(error) = Python::attach(|py| py.check_signals()) {
                    cancel.store(true, Relaxed);
                    return Err(error);
                }
            }
        })
    })
}
