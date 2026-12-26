//! What a search over many states needs: masks, chosen draws, changes, pokes and observers by job.
#[path = "common/play.rs"]
mod play;
use dezorkify::{
    Input, InputError, Job, Machine, Mask, Observer, Program, Snapshot, Stop, run_batch,
    run_batch_with,
};
use play::{BUDGET, cached, compile, program, seeded, turn};
use proptest::prelude::*;
use std::{
    ops::Range,
    sync::{Arc, LazyLock},
};

static STORIES: LazyLock<Vec<Arc<Program>>> =
    LazyLock::new(|| (3..=8).map(|v| program(compile("play", v))).collect());

fn start(p: &Arc<Program>) -> Machine {
    let mut m = Machine::new(p.clone(), seeded(9));
    assert!(matches!(m.run(&mut (), BUDGET), Stop::Line { .. }));
    m.take_output();
    m
}

fn after(p: &Arc<Program>, lines: &[&str]) -> Snapshot {
    let mut m = start(p);
    lines.iter().for_each(|line| drop(turn(&mut m, line)));
    m.snapshot()
}

/// Changes, found byte by byte.
fn differ(a: &Snapshot, b: &Snapshot) -> Vec<Range<u32>> {
    let mut found: Vec<Range<u32>> = Vec::new();
    for (at, (a, b)) in (0..).zip(a.memory().iter().zip(&b.memory())) {
        match found.last_mut() {
            _ if a == b => {}
            Some(last) if last.end == at => last.end += 1,
            _ => found.push(at..at + 1),
        }
    }
    found
}

#[test]
fn changes_are_what_differs() {
    for p in STORIES.iter() {
        let (a, b) = (after(p, &["c"]), after(p, &["s", "c", "m"]));
        assert_eq!(a.changes(&b), differ(&a, &b));
        assert!(!a.changes(&b).is_empty() && a.changes(&a).is_empty());
    }
}

#[test]
fn a_mask_leaves_out_what_it_names() {
    for p in STORIES.iter() {
        // The counter and the line differ, and the generator is the same.
        let (a, b) = (after(p, &["c"]), after(p, &["c", "c"]));
        let all = Mask::new(&a.changes(&b), false);
        assert!(a != b && a.same_without(&b, &all));
        assert_eq!(a.hash_without(&all), b.hash_without(&all));
        let nothing = Mask::new(&[], false);
        assert!(!a.same_without(&b, &nothing));
        assert!(a.hash_without(&nothing) != b.hash_without(&nothing));
        for n in 0..a.changes(&b).len() {
            let mut some = a.changes(&b);
            some.remove(n);
            let mask = Mask::new(&some, false);
            assert!(!a.same_without(&b, &mask));
            assert!(a.hash_without(&mask) != b.hash_without(&mask));
        }
        // Only the generator differs once memory is left out. `z` clears the number that `r` kept.
        let c = after(p, &["r", "z", "c"]);
        let memory = a.changes(&c);
        assert!(!a.same_without(&c, &Mask::new(&memory, false)));
        let mask = Mask::new(&memory, true);
        assert!(a.same_without(&c, &mask));
        assert_eq!(a.hash_without(&mask), c.hash_without(&mask));
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(300))]
    /// A mask gives what a comparison byte by byte gives.
    #[test]
    fn masks_of_any_shape(which in 0usize..6, pokes in prop::collection::vec((any::<prop::sample::Index>(), any::<u8>()), 0..4),
        ranges in prop::collection::vec((0u32..0x1_1000, 0u32..700), 0..5)) {
        let p = &STORIES[which];
        let a = start(p).snapshot();
        let mut m = start(p);
        let size = a.memory().len();
        for (at, value) in pokes {
            m.poke(at.index(size) as u32, &[value]).unwrap();
        }
        let b = m.snapshot();
        let ranges: Vec<_> = ranges.into_iter().map(|(at, n)| at..at + n).collect();
        let hidden = |at: u32| ranges.iter().any(|r| r.contains(&at));
        let same = a.changes(&b).into_iter().flatten().all(hidden);
        let mask = Mask::new(&ranges, false);
        prop_assert_eq!(a.changes(&b), differ(&a, &b));
        prop_assert_eq!(a.same_without(&b, &mask), same);
        prop_assert_eq!(a.hash_without(&mask) == b.hash_without(&mask), same);
    }
}

#[test]
fn draws_can_be_chosen() {
    let number = |text: String| text.lines().nth(1).unwrap().parse::<u32>().unwrap();
    for p in STORIES.iter() {
        let mut m = start(p);
        // `random 1000`, twice chosen and then from the generator, which has not moved.
        m.choose(&[5, 1000]);
        let from = m.snapshot();
        for expected in [5, 1000, 117, 174] {
            assert_eq!(number(turn(&mut m, "r").1), expected);
        }
        m.restore(&from).unwrap();
        assert_eq!(number(turn(&mut m, "r").1), 5);
        m.choose(&[1001, 0]);
        assert_eq!(number(turn(&mut m, "r").1), 1);
        assert_eq!(number(turn(&mut m, "r").1), 65535 % 1000 + 1);
        assert_eq!(number(turn(&mut m, "r").1), 117);
        let plain = start(p).snapshot();
        assert!(from != plain && from.same_without(&plain, &Mask::new(&[], true)));
        let choices: Vec<[u16; 1]> = (1..=50).map(|d| [d]).collect();
        let job = |draws| Job {
            input: Some(Input::Line("r".into())),
            draws,
            ..Job::new(&plain)
        };
        let jobs: Vec<Job> = choices.iter().map(|d| job(&d[..])).collect();
        let found = run_batch::<()>(p, &seeded(9), &jobs, BUDGET);
        for (n, outcome) in (1..).zip(found) {
            assert_eq!(number(outcome.unwrap().output.text), n);
        }
    }
}

/// Memory can be changed for a job, and the snapshot that it starts from stays as it is.
#[test]
fn memory_can_be_changed() {
    for p in STORIES.iter() {
        let (none, one) = (after(p, &["c"]), after(p, &["c", "c"]));
        // The counter is the word that went from 1 to 2.
        let (a, b) = (none.memory(), one.memory());
        let low = (1..a.len()).find(|&n| (a[n], b[n], b[n - 1]) == (1, 2, 0));
        let counter = low.unwrap() as u32 - 1;
        let job = Job {
            input: Some(Input::Line("c".into())),
            pokes: &[(counter, &[1, 0])],
            ..Job::new(&none)
        };
        let outcome = run_batch::<()>(p, &seeded(9), &[job], BUDGET).remove(0);
        assert!(outcome.unwrap().output.text.contains("\n257\n"));
        assert_eq!(none.memory(), a);
        let mut m = start(p);
        let before = m.snapshot();
        let end = a.len() as u32;
        for (at, bytes) in [(end - 1, &[1, 1][..]), (end, &[1]), (u32::MAX, &[1])] {
            assert_eq!(m.poke(at, bytes), Err(InputError::Address));
        }
        assert!(m.snapshot() == before);
        assert_eq!(m.poke(end - 2, &[7, 7]), Ok(()));
        assert_eq!(
            before.changes(&m.snapshot()),
            differ(&before, &m.snapshot())
        );
        assert!(m.snapshot() != before);
    }
}

#[test]
fn a_line_has_to_fit() {
    for (p, version) in STORIES.iter().zip(3..) {
        let mut m = Machine::new(p.clone(), seeded(1));
        let Stop::Line { room, typed, .. } = m.run(&mut (), BUDGET) else {
            panic!()
        };
        assert_eq!((room, typed), (if version < 5 { 59 } else { 60 }, 0));
        let before = m.snapshot();
        let long = "x".repeat(usize::from(room) + 1);
        assert_eq!(m.give(&Input::Line(long.clone())), Err(InputError::Long));
        assert!(m.snapshot() == before);
        m.give(&Input::Line(long[1..].into())).unwrap();
        assert!(matches!(m.run(&mut (), BUDGET), Stop::Line { .. }));
    }
}

/// Stops when a word of memory has a value.
struct Goal(u32, u16);
impl Observer for Goal {
    const MEMORY: bool = true;
    const STEPS: bool = true;
    fn step(&mut self, m: &Machine, _: u32) -> bool {
        let at = self.0 as usize;
        u16::from_be_bytes([m.memory()[at], m.memory()[at + 1]]) != self.1
    }
}

#[test]
fn each_job_has_its_own_goal() {
    for p in STORIES.iter() {
        let from = start(p).snapshot();
        // `s` counts to 19999 in one word.
        let end = after(p, &["s"]).memory();
        let word = |n: &usize| end[*n..n + 2] == 19999u16.to_be_bytes();
        let counter = (0..end.len() - 1).find(word).unwrap() as u32;
        let job = Job {
            input: Some(Input::Line("s".into())),
            ..Job::new(&from)
        };
        let jobs = vec![job; 20];
        let goal = |n: usize| Goal(counter, n as u16 * 100 + 1);
        let found = run_batch_with(p, &seeded(9), &jobs, BUDGET, goal);
        let mut last = 0;
        for (n, outcome) in found.into_iter().enumerate() {
            let outcome = outcome.unwrap();
            assert_eq!(outcome.stop, Stop::Observer);
            assert_eq!(outcome.observer.1, n as u16 * 100 + 1);
            assert!(outcome.steps > last);
            last = outcome.steps;
        }
    }
}

/// The menu of Journey is not in window 0.
#[test]
#[ignore = "needs fixturecache fetch tests/stories.toml"]
fn text_of_all_windows() {
    let mut m = Machine::new(
        program(std::fs::read(cached("journey")).unwrap()),
        seeded(1),
    );
    let mut windows = Vec::new();
    let mut lower = String::new();
    for key in [b'n', 13, 13, 13, 13] {
        let stop = m.run(&mut (), BUDGET);
        let output = m.take_output();
        assert!(output.windows.windows(2).all(|w| w[0].0 != w[1].0));
        windows.extend(output.windows);
        lower += &output.text;
        assert!(matches!(stop, Stop::Key { .. }), "{stop:?}");
        m.give(&Input::Key(key)).unwrap();
    }
    let of = |n: Option<u8>| -> String {
        let chosen = windows.iter().filter(|w| n.is_none_or(|n| n == w.0));
        chosen.map(|w| w.1.as_str()).collect()
    };
    assert_eq!(of(Some(0)), lower);
    assert!(of(None).len() > lower.len() + 100);
}
