//! Faults, inputs, snapshots, observers and batches, on a fixture for every version.
#[path = "common/play.rs"]
mod play;
use dezorkify::{
    Config, Coverage, FaultKind, Input, InputError, Job, Machine, Observer, Program, Snapshot,
    Stop, Story, run_batch,
};
use play::{BUDGET, compile, program, seeded, turn, turn_with};
use proptest::prelude::*;
use std::sync::{Arc, LazyLock};

static STORIES: LazyLock<Vec<Arc<Program>>> =
    LazyLock::new(|| (3..=8).map(|v| program(compile("play", v))).collect());

fn start(p: &Arc<Program>, seed: u32) -> Machine {
    let mut m = Machine::new(p.clone(), seeded(seed));
    assert!(matches!(m.run(&mut (), BUDGET), Stop::Line { .. }));
    assert_eq!(m.take_output().text, "ready\n>");
    m
}

fn version(p: &Program) -> u8 {
    p.story().layout().version
}

/// The text of a turn after the line that repeats the words.
fn answer(m: &mut Machine, line: &str) -> String {
    let (stop, text) = turn(m, line);
    assert!(matches!(stop, Stop::Line { .. }), "{stop:?}");
    let (_, rest) = text.split_once('\n').unwrap();
    rest.strip_suffix(">").unwrap().trim_end().to_owned()
}

#[test]
fn commands_of_the_fixture() {
    for p in STORIES.iter() {
        let mut m = start(p, 9);
        let (_, text) = turn(&mut m, "ball foo ball");
        let first = if version(p) < 5 { 1 } else { 2 };
        let expected = format!("3: {first} {} {}\nwhat\n>", first + 5, first + 9);
        assert_eq!(text, expected);
        for (line, expected) in [
            ("c", "1"),
            ("c", "2"),
            ("r", "117"),
            ("r", "174"),
            ("n", "1 2 3 4 5 1"),
            ("m", "ball"),
            ("f", "101"),
            ("z", "0"),
            ("t", "0"),
            ("s", "19999"),
        ] {
            assert_eq!(
                answer(&mut m, line),
                expected,
                "version {} {line}",
                version(p)
            );
        }
        assert_eq!(turn(&mut m, "q").0, Stop::Quit);
        assert!(m.give(&Input::Line("c".into())).is_err());
        assert_eq!(m.run(&mut (), BUDGET), Stop::Quit);
    }
}

#[test]
fn faults_name_the_instruction_and_keep_memory() {
    for p in STORIES.iter() {
        for (line, op) in [("d", "div"), ("w", "storew")] {
            let mut m = start(p, 1);
            let (stop, _) = turn(&mut m, line);
            let Stop::Fault(fault) = stop else {
                panic!("{stop:?}")
            };
            assert_eq!(p.story().decode(fault.pc).unwrap().op.name(), op);
            assert!(fault.to_string().contains(&format!("{:x}", fault.pc)));
            let before = m.snapshot();
            assert_eq!(m.run(&mut (), BUDGET), stop);
            assert!(before == m.snapshot());
        }
    }
    let mut m = start(&STORIES[0], 1);
    let Stop::Fault(fault) = turn(&mut m, "d").0 else {
        panic!()
    };
    assert_eq!(fault.kind, FaultKind::DivisionByZero);
}

#[test]
fn timers_run_while_a_line_is_pending() {
    for p in STORIES.iter() {
        let mut m = start(p, 1);
        if version(p) < 5 {
            assert!(m.give(&Input::Timeout).is_err());
            assert_eq!(answer(&mut m, "t"), "0");
            continue;
        }
        for _ in 0..2 {
            m.give(&Input::Timeout).unwrap();
            let Stop::Line {
                timer: Some(timer), ..
            } = m.run(&mut (), BUDGET)
            else {
                panic!()
            };
            assert_eq!(timer.tenths, 10);
            assert_eq!(m.take_output().text, "");
        }
        m.give(&Input::Timeout).unwrap();
        m.run(&mut (), BUDGET);
        assert_eq!(m.take_output().text, "0:\nwhat\n>");
        assert_eq!(answer(&mut m, "t"), "3");
    }
}

#[test]
fn wrong_input_changes_nothing() {
    for p in STORIES.iter() {
        let mut m = start(p, 1);
        let before = m.snapshot();
        assert!(m.give(&Input::Key(13)).is_err());
        assert!(before == m.snapshot());
        assert_eq!(answer(&mut m, "c"), "1");
    }
}

#[test]
fn runs_split_at_any_budget_are_the_same() {
    for p in STORIES.iter() {
        let mut whole = start(p, 3);
        let mut split = start(p, 3);
        for line in ["r", "f", "n", "c"] {
            let (stop, text) = turn(&mut whole, line);
            split.give(&Input::Line(line.into())).unwrap();
            let mut pieces = 0;
            while split.run(&mut (), 7) == Stop::Budget {
                pieces += 1;
            }
            assert!(pieces > 2);
            assert_eq!(split.run(&mut (), 7), stop);
            assert_eq!(split.take_output().text, text);
            assert_eq!(split.steps(), whole.steps());
            assert!(split.snapshot() == whole.snapshot());
        }
    }
}

#[test]
fn snapshots_restore_and_share_pages() {
    for p in STORIES.iter() {
        let mut m = start(p, 5);
        let first = m.snapshot();
        let one = answer(&mut m, "r");
        assert_eq!(answer(&mut m, "c"), "1");
        let second = m.snapshot();
        assert!(first != second && first.hash() != second.hash());
        assert!(first.memory_hash() != second.memory_hash());
        let pages = first.memory().len().div_ceil(256);
        let shared = first.shared_pages(&second);
        assert!(shared < pages && shared + 8 >= pages, "{shared} of {pages}");
        m.restore(&first).unwrap();
        assert!(m.snapshot() == first);
        assert_eq!(m.snapshot().shared_pages(&first), pages);
        assert_eq!(answer(&mut m, "r"), one);
        assert_eq!(answer(&mut m, "c"), "1");
        let again = m.snapshot();
        assert!(again == second && again.hash() == second.hash());
        let mut other = Machine::new(p.clone(), seeded(77));
        other.restore(&second).unwrap();
        assert_eq!(answer(&mut other, "c"), "2");
        m.restore(&second).unwrap();
        assert_eq!(answer(&mut m, "c"), "2");
    }
}

#[test]
fn snapshots_of_another_story_are_refused() {
    let other = start(&STORIES[1], 5).snapshot();
    let mut m = start(&STORIES[0], 5);
    let before = m.snapshot();
    assert_eq!(m.restore(&other), Err(InputError::Story));
    assert!(m.snapshot() == before);
    let job = Job::new(&other);
    let run = run_batch::<()>(&STORIES[0], &Config::default(), &[job], BUDGET);
    assert!(matches!(run[..], [Err(InputError::Story)]));
    let slow = Program::uncached(Story::new(compile("play", 3)).unwrap());
    assert!(m.restore(&start(&slow, 5).snapshot()).is_ok());
}

#[test]
fn a_seed_can_replace_the_first() {
    for p in STORIES.iter() {
        let mut m = start(p, 1);
        answer(&mut m, "r");
        let from = m.snapshot();
        m.reseed(9);
        assert_eq!(answer(&mut m, "r"), "117");
        assert_eq!(answer(&mut m, "r"), "174");
        let job = Job {
            input: Some(Input::Line("r".into())),
            seed: Some(9),
            ..Job::new(&from)
        };
        let run = run_batch::<()>(p, &Config::default(), &[job], BUDGET);
        let text = &run[0].as_ref().unwrap().output.text;
        assert!(text.contains("\n117\n"), "{text}");
    }
}

/// Restores in any order give what a fresh machine gives.
#[test]
fn snapshots_in_any_order() {
    let lines = ["c", "r", "m", "n", "f", "ball foo"];
    let mut runner = proptest::test_runner::TestRunner::new(ProptestConfig::with_cases(40));
    let moves = prop::collection::vec((0usize..6, any::<prop::sample::Index>()), 1..30);
    let plan = (0usize..6, moves);
    let check = |(which, moves): (usize, Vec<(usize, prop::sample::Index)>)| {
        let p = &STORIES[which];
        let mut m = start(p, 2);
        let mut saved: Vec<(Vec<&str>, Snapshot)> = vec![(vec![], m.snapshot())];
        for (line, from) in moves {
            let (path, from) = saved[from.index(saved.len())].clone();
            m.restore(&from).unwrap();
            turn(&mut m, lines[line]);
            saved.push(([path, vec![lines[line]]].concat(), m.snapshot()));
        }
        let (path, last) = saved.last().unwrap();
        let mut fresh = start(p, 2);
        for line in path {
            turn(&mut fresh, line);
        }
        let fresh = fresh.snapshot();
        prop_assert!(fresh == *last);
        prop_assert_eq!(fresh.hash(), last.hash());
        prop_assert_eq!(fresh.memory(), last.memory());
        Ok(())
    };
    runner.run(&plan, check).unwrap();
}

#[derive(Default)]
struct Log {
    steps: Vec<u32>,
    writes: Vec<(u32, u32, u8, u16, u16)>,
    reads: Vec<(u32, u8, u16)>,
    calls: Vec<Vec<u16>>,
    leaves: Vec<Option<u16>>,
    randoms: Vec<(i16, u16)>,
}

impl Observer for Log {
    const STEPS: bool = true;
    const MEMORY: bool = true;
    const FLOW: bool = true;
    fn step(&mut self, m: &Machine, pc: u32) -> bool {
        assert_eq!(m.pc(), pc);
        self.steps.push(pc);
        true
    }
    fn write(&mut self, pc: u32, address: u32, size: u8, old: u16, new: u16) {
        self.writes.push((pc, address, size, old, new));
    }
    fn read(&mut self, _: u32, address: u32, size: u8, value: u16) {
        self.reads.push((address, size, value));
    }
    fn call(&mut self, _: u32, _: u32, arguments: &[u16]) {
        self.calls.push(arguments.to_vec());
    }
    fn leave(&mut self, _: u32, _: u32, value: Option<u16>) {
        self.leaves.push(value);
    }
    fn random(&mut self, _: u32, range: i16, value: u16) {
        self.randoms.push((range, value));
    }
}

#[test]
fn observers_see_everything_and_change_nothing() {
    for p in STORIES.iter() {
        let (mut plain, mut seen) = (start(p, 9), start(p, 9));
        for line in ["c", "r", "f", "m"] {
            let mut before = seen.memory().to_vec();
            let steps = seen.steps();
            let mut both = (Log::default(), Coverage::default());
            let a = turn(&mut plain, line);
            let b = turn_with(&mut seen, line, &mut both);
            assert_eq!(a, b);
            let (log, coverage) = both;
            assert!(plain.snapshot() == seen.snapshot());
            assert_eq!(log.steps.len() as u64, seen.steps() - steps);
            let mut executed = log.steps.clone();
            executed.sort_unstable();
            executed.dedup();
            assert_eq!(coverage.executed().collect::<Vec<_>>(), executed);
            assert!(coverage.calls().iter().all(|(pc, _)| executed.contains(pc)));
            for &(_, address, size, old, new) in &log.writes {
                let at = address as usize;
                let word = u16::from_be_bytes([before[at], before[at + 1]]);
                let stored = if size == 2 { word } else { word >> 8 };
                assert_eq!(stored, old, "version {} {line} {address:x}", version(p));
                match size {
                    2 => before[at..at + 2].copy_from_slice(&new.to_be_bytes()),
                    _ => before[at] = new as u8,
                }
            }
            let dynamic = p.story().layout().static_base as usize;
            assert!(
                before[..dynamic] == seen.memory()[..dynamic],
                "a write is missing"
            );
            match line {
                "f" => {
                    let down: Vec<_> = (0..=100).rev().map(|n| vec![n]).collect();
                    let up: Vec<_> = (1..=101).map(Some).collect();
                    assert!(log.calls.windows(101).any(|c| c == down));
                    assert!(log.leaves.windows(101).any(|l| l == up));
                }
                "r" => assert_eq!(log.randoms, [(1000, 117)]),
                "c" => {
                    let mut counts = log.writes.iter().filter(|w| (w.2, w.3, w.4) == (2, 0, 1));
                    let read = |address, value| log.reads.contains(&(address, 2, value));
                    assert!(counts.any(|w| read(w.1, 0) && read(w.1, 1)));
                }
                _ => {}
            }
        }
    }
}

struct StopAt(u32, usize);
impl Observer for StopAt {
    const STEPS: bool = true;
    fn step(&mut self, _: &Machine, pc: u32) -> bool {
        self.1 += 1;
        pc != self.0
    }
}

#[test]
fn observers_stop_a_run_that_goes_on() {
    for p in STORIES.iter() {
        let (mut m, mut plain) = (start(p, 9), start(p, 9));
        let mut log = Log::default();
        turn_with(&mut start(p, 9), "f", &mut log);
        let target = log.steps[log.steps.len() / 2];
        let expected = log.steps.iter().filter(|&&pc| pc == target).count();
        m.give(&Input::Line("f".into())).unwrap();
        let mut at = StopAt(target, 0);
        let mut hits = 0;
        while m.run(&mut at, BUDGET) == Stop::Observer {
            assert_eq!(m.pc(), target);
            hits += 1;
        }
        assert_eq!(hits, expected);
        assert_eq!(at.1, log.steps.len());
        turn(&mut plain, "f");
        assert!(m.snapshot() == plain.snapshot());
        assert_eq!(
            m.take_output().text,
            "1: 2\n101\n>".replace('2', if version(p) < 5 { "1" } else { "2" })
        );
    }
}

#[test]
fn frames_show_the_call_stack() {
    for p in STORIES.iter() {
        let mut m = start(p, 1);
        m.give(&Input::Line("f".into())).unwrap();
        let mut deepest = Vec::new();
        while m.run(&mut (), 1) == Stop::Budget {
            let frames = m.frames();
            if frames.len() > deepest.len() {
                deepest = frames;
            }
        }
        assert!(deepest.len() > 101);
        let last = deepest.last().unwrap();
        assert_eq!((last.locals.as_slice(), last.arguments), (&[0][..], 1));
        assert_eq!(deepest[deepest.len() - 3].locals, [2]);
        assert_eq!(last.routine, deepest[deepest.len() - 2].routine);
    }
}

#[test]
fn a_decoded_program_agrees_with_an_uncached_one() {
    for (p, v) in STORIES.iter().zip(3..) {
        let slow = Program::uncached(Story::new(compile("play", v)).unwrap());
        let (mut a, mut b) = (start(p, 4), start(&slow, 4));
        for line in ["ball foo ball", "c", "r", "n", "m", "f", "z"] {
            let (mut x, mut y) = (Log::default(), Log::default());
            assert_eq!(
                turn_with(&mut a, line, &mut x),
                turn_with(&mut b, line, &mut y)
            );
            assert_eq!((x.steps, x.writes), (y.steps, y.writes));
            assert!(a.snapshot() == b.snapshot());
        }
    }
}

/// Waits for other work of the pool at each step, and meanwhile the thread can begin another job.
#[derive(Default)]
struct Waits;

impl Observer for Waits {
    const STEPS: bool = true;
    fn step(&mut self, _: &Machine, _: u32) -> bool {
        rayon::join(rayon::yield_now, rayon::yield_now);
        true
    }
}

#[test]
fn an_observer_can_wait_for_other_work() {
    let p = &STORIES[0];
    let first = start(p, 6).snapshot();
    let job = || Job {
        input: Some(Input::Line("c".into())),
        ..Job::new(&first)
    };
    let jobs: Vec<Job> = (0..64).map(|_| job()).collect();
    let pool = rayon::ThreadPoolBuilder::new().num_threads(4);
    let run = || run_batch::<Waits>(p, &Config::default(), &jobs, BUDGET);
    let all = pool.build().unwrap().install(run);
    let hash = |o: &Result<dezorkify::Outcome<Waits>, _>| o.as_ref().unwrap().snapshot.hash();
    let alone = run_batch::<()>(p, &Config::default(), &jobs[..1], BUDGET);
    let expected = alone[0].as_ref().unwrap().snapshot.hash();
    assert!(all.iter().all(|o| hash(o) == expected));
}

#[test]
fn batches_are_the_same_on_any_number_of_threads() {
    let lines = ["c", "r", "m", "f", "n", "d", "q", "ball foo"];
    for p in STORIES.iter() {
        let first = start(p, 6).snapshot();
        let mut second = start(p, 6);
        turn(&mut second, "c");
        let second = second.snapshot();
        let jobs: Vec<Job> = (0..200)
            .map(|i| Job {
                input: Some(if i == 50 {
                    Input::Key(1)
                } else {
                    Input::Line(lines[i % lines.len()].into())
                }),
                ..Job::new(if i % 3 == 0 { &second } else { &first })
            })
            .collect();
        let run = |threads| {
            let pool = rayon::ThreadPoolBuilder::new().num_threads(threads);
            let pool = pool.build().unwrap();
            pool.install(|| run_batch::<Coverage>(p, &Config::default(), &jobs, BUDGET))
        };
        let (one, four) = (run(1), run(4));
        assert_eq!(one.len(), jobs.len());
        for (i, (a, b)) in one.iter().zip(&four).enumerate() {
            let (Ok(a), Ok(b)) = (a, b) else {
                assert!(i == 50 && a.is_err() && b.is_err());
                continue;
            };
            assert_eq!(
                (a.stop, a.steps, &a.output.text),
                (b.stop, b.steps, &b.output.text)
            );
            assert!(a.snapshot == b.snapshot);
            assert!(a.observer.executed().eq(b.observer.executed()));
            let mut m = Machine::new(p.clone(), Config::default());
            m.restore(jobs[i].from).unwrap();
            assert_eq!(
                turn(&mut m, lines[i % lines.len()]),
                (a.stop, a.output.text.clone())
            );
        }
    }
}

#[test]
fn text_can_be_dropped() {
    let config = Config {
        text: false,
        ..seeded(9)
    };
    for p in STORIES.iter() {
        let mut quiet = Machine::new(p.clone(), config.clone());
        quiet.run(&mut (), BUDGET);
        let mut m = start(p, 9);
        for line in ["c", "r", "m", "f"] {
            assert_eq!(turn(&mut quiet, line).1, "");
            turn(&mut m, line);
            assert!(quiet.snapshot() == m.snapshot());
        }
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(200))]
    /// A damaged story stops in some way.
    #[test]
    fn damaged_stories_never_panic(which in 0usize..6,
        edits in prop::collection::vec((any::<prop::sample::Index>(), any::<u8>()), 1..30)) {
        let mut bytes = STORIES[which].story().bytes().to_vec();
        for (at, value) in edits {
            let at = at.index(bytes.len());
            bytes[at] = value;
        }
        if let Ok(story) = Story::new(bytes) {
            let mut m = Machine::new(Program::new(story), Config::default());
            for line in ["ball foo", "c", "f", "r", "m", "n"] {
                match m.run(&mut (), 50_000) {
                    Stop::Line { room, .. } => {
                        let fits = line.chars().take(room.into()).collect();
                        m.give(&Input::Line(fits)).unwrap()
                    }
                    Stop::Key { .. } => m.give(&Input::Key(13)).unwrap(),
                    _ => break,
                }
            }
            let s = m.snapshot();
            m.restore(&s).unwrap();
        }
    }
}
