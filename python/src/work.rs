//! Work on all threads without the lock of the interpreter.
use pyo3::{exceptions::PyRuntimeError, prelude::*};
use rayon::{ThreadPool, ThreadPoolBuilder, prelude::*};
use std::{
    collections::HashMap,
    mem::take,
    ops::Deref,
    sync::{
        Arc, LazyLock, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering::Relaxed},
        mpsc::{RecvTimeoutError, sync_channel},
    },
    time::Duration,
};

/// The pools by process and use. A forked process has none of the threads.
type Pools = Mutex<HashMap<(u32, Use), Arc<ThreadPool>>>;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Use {
    /// Jobs, on a number of threads.
    Jobs(usize),
    /// Drops. They keep the lock of the interpreter, so they must not wait for jobs.
    Drops,
}

static POOLS: LazyLock<Pools> = LazyLock::new(Pools::default);

fn pool(of: Use) -> PyResult<Arc<ThreadPool>> {
    let mut pools = POOLS.lock().unwrap_or_else(PoisonError::into_inner);
    let key = (std::process::id(), of);
    if let Some(pool) = pools.get(&key) {
        return Ok(pool.clone());
    }
    let threads = match of {
        Use::Jobs(threads) => threads,
        Use::Drops => 0,
    };
    let pool = ThreadPoolBuilder::new().num_threads(threads).build();
    let pool = pool.map_err(|e| PyRuntimeError::new_err(e.to_string()))?;
    Ok(pools.entry(key).or_insert(Arc::new(pool)).clone())
}

/// Do work that ends on its own soon.
pub fn work<T: Send>(py: Python<'_>, work: impl FnOnce() -> T + Send) -> PyResult<T> {
    let pool = pool(Use::Jobs(0))?;
    Ok(py.detach(|| pool.install(work)))
}

/// Do work with what a lock guards. The lock is taken outside the pool, as a thread of the pool
/// that waits for others can begin more work, which would then wait for the same lock.
pub fn work_with<S: Send, T: Send>(
    py: Python<'_>,
    lock: &Mutex<S>,
    work: impl FnOnce(&mut S) -> T + Send,
) -> PyResult<T> {
    let pool = pool(Use::Jobs(0))?;
    Ok(py.detach(|| {
        let mut state = lock.lock().unwrap_or_else(PoisonError::into_inner);
        let state = &mut *state;
        pool.install(|| work(state))
    }))
}

/// Values that the threads of the pool drop. One thread would take longer for the states of a batch
/// than all threads take to run it.
#[derive(Default)]
pub struct Many<T: Send>(Vec<T>);

/// The values that a thread drops in the time that it takes to wake others.
const FEW: usize = 256;

impl<T: Send> From<Vec<T>> for Many<T> {
    fn from(values: Vec<T>) -> Self {
        Many(values)
    }
}

impl<T: Send> Deref for Many<T> {
    type Target = [T];
    fn deref(&self) -> &[T] {
        &self.0
    }
}

impl<T: Send> Drop for Many<T> {
    fn drop(&mut self) {
        if self.0.len() > FEW
            && let Ok(pool) = pool(Use::Drops)
        {
            let values = take(&mut self.0).into_par_iter();
            pool.install(|| values.with_min_len(FEW).for_each(drop));
        }
    }
}

/// How long a signal can go unnoticed.
const LOOK: Duration = Duration::from_millis(100);

/// Do work that ends soon after its flag is set, which a signal does.
pub fn cancellable<T: Send>(
    py: Python<'_>,
    threads: usize,
    work: impl FnOnce(&AtomicBool) -> T + Send,
) -> PyResult<T> {
    let pool = pool(Use::Jobs(threads))?;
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
