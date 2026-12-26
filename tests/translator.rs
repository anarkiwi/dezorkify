//! The thread that makes machine code: its start, its end, and programs that do without it.
#[path = "common/play.rs"]
mod play;
use dezorkify::{Input, Machine, Program, Stop, Story};
use play::{compile, seeded};
use rand::{Rng, SeedableRng, rngs::StdRng};
use std::{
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
    let _alone = alone();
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

/// Run a test of this file again in a process of its own, on its first thread, through a shell that
/// sets a limit first.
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
