//! The thread that makes machine code: its start, its end, and programs that do without it.
#[path = "common/play.rs"]
mod play;
use dezorkify::{Input, Machine, Program, Stop, Story};
use play::{compile, many_values, seeded};
use rand::{Rng, SeedableRng, rngs::StdRng};
use std::{
    os::unix::process::ExitStatusExt,
    process::Command,
    sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError},
    thread,
    time::{Duration, Instant},
};

static BYTES: LazyLock<Vec<u8>> = LazyLock::new(|| compile("play", 5));

fn story() -> Story {
    Story::new(BYTES.clone()).unwrap()
}

/// What a session comes to: the stop, the steps and the hash of the state after each line.
type Session = Vec<(Stop, u64, u64)>;

fn play(program: &Arc<Program>, lines: usize) -> Session {
    let mut m = Machine::new(program.clone(), seeded(1));
    let lines = ["", "ball foo ball", "c", "r", "n", "m", "look"]
        .iter()
        .cycle()
        .take(lines);
    let turn = |line: &&str| {
        if let Stop::Line { .. } = m.run(&mut (), 0) {
            m.give(&Input::Line((*line).into())).unwrap();
        }
        let stop = m.run(&mut (), 100_000);
        (stop, m.steps(), m.snapshot().hash())
    };
    lines.map(turn).collect()
}

/// The tests that count threads or need many run one after the other.
fn alone() -> MutexGuard<'static, ()> {
    static ALONE: Mutex<()> = Mutex::new(());
    ALONE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The threads of this process that make machine code.
fn translators() -> usize {
    let tasks = std::fs::read_dir("/proc/self/task").unwrap();
    let names =
        tasks.filter_map(|task| std::fs::read_to_string(task.ok()?.path().join("comm")).ok());
    names.filter(|name| name.trim() == "translator").count()
}

fn all_end() {
    let begin = Instant::now();
    while translators() > 0 {
        assert!(
            begin.elapsed() < Duration::from_secs(60),
            "a thread goes on"
        );
        thread::yield_now();
    }
}

#[test]
fn a_program_can_go_at_any_time() {
    let _alone = alone();
    let expected = play(&Program::interpreted(story()), 40);
    let mut rng = StdRng::seed_from_u64(1);
    for _ in 0..500 {
        let program = Program::compiled(story(), rng.random_range(0..20));
        let lines = rng.random_range(1..=expected.len());
        assert!(play(&program, lines) == expected[..lines]);
        // From no code to all.
        let begin = Instant::now();
        let pause = Duration::from_micros(rng.random_range(0..20_000));
        while begin.elapsed() < pause {
            thread::yield_now();
        }
        drop(program);
    }
    all_end();
}

#[test]
fn a_thread_ends_with_its_program() {
    if std::env::var_os(CHILD).is_none() {
        return again("a_thread_ends_with_its_program", ":");
    }
    let program = Program::compiled(story(), 1);
    assert_eq!(translators(), 0);
    let expected = play(&program, 10);
    program.settle();
    assert_eq!(translators(), 1);
    assert!(program.machine_code() > 0);
    // Machines keep the program.
    let mut m = Machine::new(program.clone(), seeded(1));
    drop(program);
    assert_eq!((m.run(&mut (), 100_000), translators()), (expected[0].0, 1));
    drop(m);
    all_end();
}

#[test]
fn many_programs_at_once() {
    let _alone = alone();
    let expected = play(&Program::interpreted(story()), 40);
    thread::scope(|scope| {
        for after in 0..64 {
            let expected = &expected;
            scope.spawn(move || {
                let program = Program::compiled(story(), after);
                assert!(play(&program, 40) == *expected);
                program.settle();
                assert!(program.machine_code() > 0);
                assert!(play(&program, 40) == *expected);
            });
        }
    });
    all_end();
}

/// Isolate process-wide thread counts and resource limits.
fn again(name: &str, limit: &str) {
    let test = std::env::current_exe().unwrap();
    let script = format!("{limit}; exec \"$0\" --exact {name} --test-threads=1");
    let run = Command::new("sh")
        .args(["-c", &script])
        .arg(test)
        .env(CHILD, "1")
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&run.stdout);
    let error = String::from_utf8_lossy(&run.stderr);
    assert!(
        run.status.success() && text.contains("1 passed"),
        "{text}{error}"
    );
}

const CHILD: &str = "DEZORKIFY_TEST_CHILD";

fn plays_without_code() {
    let program = Program::compiled(story(), 1);
    let expected = play(&Program::interpreted(story()), 40);
    assert!(play(&program, 40) == expected);
    program.settle();
    assert_eq!(program.machine_code(), 0);
    assert!(play(&program, 40) == expected);
}

#[test]
fn without_a_thread() {
    match std::env::var_os(CHILD) {
        Some(_) => plays_without_code(),
        // No thread can have such a stack.
        None => again("without_a_thread", "export RUST_MIN_STACK=70368744177664"),
    }
}

#[test]
fn without_memory_for_code() {
    match std::env::var_os(CHILD) {
        Some(_) => plays_without_code(),
        // Less than the thread reserves.
        None => again("without_memory_for_code", "ulimit -v 120000"),
    }
}

/// A stack of our own: bytes that nothing may change, a page that nobody may touch, and the stack.
mod stack {
    use super::*;
    use std::{ffi::c_void, ptr::null_mut};

    const BELOW: usize = 1 << 16;
    const GUARD: usize = 1 << 12;
    const SIZE: usize = 1 << 18;
    const MARK: u8 = 0xaa;

    struct Task {
        machine: Machine,
        end: usize,
    }

    /// Go down until the stack ends soon, and run.
    #[inline(never)]
    fn down(task: &mut Task) {
        let here = std::hint::black_box([0u8; 64]);
        match here.as_ptr() as usize > task.end {
            true => down(task),
            false => assert_eq!(task.machine.run(&mut (), 20_000), Stop::Budget),
        }
        std::hint::black_box(here);
    }

    extern "C" fn begin(task: *mut c_void) -> *mut c_void {
        // SAFETY: `untouched` gives a task that lives until this thread has been joined.
        down(unsafe { &mut *task.cast::<Task>() });
        null_mut()
    }

    /// Run a machine with so many bytes of stack left. Whether nothing beyond the page has changed.
    pub fn untouched(machine: Machine, left: usize) -> bool {
        // SAFETY: the mapping is as large as all that is used of it and stays until the process ends.
        unsafe {
            let (all, access) = (BELOW + GUARD + SIZE, libc::PROT_READ | libc::PROT_WRITE);
            let kind = libc::MAP_PRIVATE | libc::MAP_ANONYMOUS;
            let first = libc::mmap(null_mut(), all, access, kind, -1, 0).cast::<u8>();
            assert_ne!(first.cast(), libc::MAP_FAILED);
            first.write_bytes(MARK, BELOW);
            let guard = first.add(BELOW);
            assert_eq!(libc::mprotect(guard.cast(), GUARD, libc::PROT_NONE), 0);
            let bottom = guard.add(GUARD);
            let mut task = Task {
                machine,
                end: bottom as usize + left,
            };
            let mut attributes = std::mem::zeroed();
            assert_eq!(libc::pthread_attr_init(&mut attributes), 0);
            let set = libc::pthread_attr_setstack(&mut attributes, bottom.cast(), SIZE);
            assert_eq!(set, 0);
            let mut thread = std::mem::zeroed();
            let given = (&raw mut task).cast();
            assert_eq!(
                libc::pthread_create(&mut thread, &attributes, begin, given),
                0
            );
            assert_eq!(libc::pthread_join(thread, null_mut()), 0);
            let below = std::slice::from_raw_parts(first, BELOW);
            below.iter().all(|&byte| byte == MARK)
        }
    }
}

/// Where a stack ends within machine code, the process ends and nothing else is written.
#[test]
fn a_stack_that_ends() {
    if let Some(left) = std::env::var_os("LEFT") {
        let mut bytes = vec![0; 0x400];
        bytes[0] = 5;
        for at in [0x06, 0x0e] {
            bytes[at] = 4;
        }
        bytes[0x0d] = 0x40;
        bytes.extend(many_values(400));
        bytes.resize(bytes.len().next_multiple_of(4), 0);
        let program = Program::compiled(Story::new(bytes).unwrap(), 1);
        let mut machine = Machine::new(program.clone(), seeded(1));
        for _ in 0..4 {
            machine.run(&mut (), 20_000);
            program.settle();
        }
        assert!(program.machine_code() > 0);
        let left = left.to_str().unwrap().parse().unwrap();
        assert!(
            stack::untouched(machine, left),
            "bytes beyond the stack changed"
        );
        return;
    }
    for left in [2_500, 5_000, 8_000, 12_000, 20_000, 100_000] {
        // Without a file of its memory when it ends.
        let script = "ulimit -c 0; exec \"$0\" --exact a_stack_that_ends --test-threads=1";
        let run = Command::new("sh")
            .args(["-c", script])
            .arg(std::env::current_exe().unwrap())
            .env("LEFT", left.to_string())
            .output()
            .unwrap();
        let ended = left < 100_000 && run.status.signal() == Some(libc::SIGSEGV);
        let text = String::from_utf8_lossy(&run.stdout);
        assert!(ended || run.status.success(), "{left}: {text}");
    }
}
