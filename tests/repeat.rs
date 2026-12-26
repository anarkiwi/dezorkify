//! Repeated input, and what it proves about later turns.
#[path = "common/play.rs"]
mod play;
use dezorkify::{
    End, FaultKind, Input, InputError, Machine, Program, Repeated, Snapshot, Stop, repeat,
};
use play::{BUDGET, cached, compile, program, seeded, turn};
use std::{
    ops::RangeInclusive,
    sync::{Arc, LazyLock},
};

static STORIES: LazyLock<Vec<Arc<Program>>> =
    LazyLock::new(|| (3..=8).map(|v| program(compile("repeat", v))).collect());

fn stories(versions: RangeInclusive<usize>) -> &'static [Arc<Program>] {
    &STORIES[versions.start() - 3..=versions.end() - 3]
}

fn after(p: &Arc<Program>, lines: &[&str]) -> Snapshot {
    let mut m = Machine::new(p.clone(), seeded(9));
    assert!(matches!(m.run(&mut (), BUDGET), Stop::Line { .. }));
    lines.iter().for_each(|line| drop(turn(&mut m, line)));
    m.snapshot()
}

const KEY: u8 = b'x';

/// Repeat, and play the same inputs turn by turn on a machine. If a state came again, go on for as
/// many turns again and two periods more, and compare with what the result predicts.
fn checked(p: &Arc<Program>, from: &Snapshot, lines: &[&str], turns: usize) -> Repeated {
    let found = repeat(p, &seeded(9), from, lines, KEY, turns, BUDGET);
    let count = found.turns.len();
    assert!(count <= turns);
    let (tail, more) = match found.end {
        End::Repeats { tail, period } => {
            assert!(period > 0 && tail + period == count);
            (tail, tail + 2 * period)
        }
        _ => (count, 0),
    };
    let mut m = Machine::new(p.clone(), seeded(9));
    m.restore(from).unwrap();
    let mut stop = m.run(&mut (), 0);
    let mut lines = lines.iter().cycle();
    let mut before = from.clone();
    for n in 0..count + more {
        let expected = match n < count {
            true => &found.turns[n],
            false => &found.turns[tail + (n - tail) % (count - tail)],
        };
        m.give(&match stop {
            Stop::Line { .. } => Input::Line(lines.next().unwrap().to_string()),
            _ => Input::Key(KEY),
        })
        .unwrap();
        let steps = m.steps();
        stop = m.run(&mut (), BUDGET);
        let state = m.snapshot();
        assert_eq!(m.take_output().text, expected.text, "turn {n}");
        assert_eq!(before.changes(&state), expected.changes, "turn {n}");
        let rest = (stop, m.steps() - steps, m.frames().len() as u32);
        assert_eq!(rest, (expected.stop, expected.steps, expected.frames));
        before = state;
        if n + 1 == count {
            assert!(before == found.last);
        }
    }
    found
}

/// The end of a repetition for all versions in a range.
fn ends(versions: RangeInclusive<usize>, first: &[&str], lines: &[&str], end: End) {
    for p in stories(versions) {
        assert_eq!(checked(p, &after(p, first), lines, 50).end, end);
    }
}

#[test]
fn a_state_comes_again() {
    // The first line fills the text buffer.
    let repeats = |tail, period| End::Repeats { tail, period };
    ends(3..=8, &[], &["h"], repeats(1, 1));
    ends(3..=8, &["h"], &["h"], repeats(0, 1));
    ends(3..=8, &[], &["c"], repeats(5, 3));
    // `random` counts to 4, and its place is part of the state.
    ends(3..=8, &[], &["n"], repeats(1, 4));
}

#[test]
fn the_place_in_the_list_is_part_of_the_state() {
    let end = |tail, period| End::Repeats { tail, period };
    ends(3..=8, &["h"], &["h", "h"], end(0, 2));
    ends(3..=8, &["h"], &["h", "h", "h"], end(0, 3));
    // The counter goes round in 3 and the list in 2.
    ends(3..=8, &["c"; 5], &["c", "c"], end(0, 6));
}

#[test]
fn a_key_is_a_turn() {
    // The story keeps the key in a local variable.
    let end = End::Repeats { tail: 2, period: 2 };
    ends(4..=8, &[], &["k"], end);
    // The key takes no line.
    let end = End::Repeats { tail: 2, period: 3 };
    ends(4..=8, &["h"], &["k", "h"], end);
    for p in stories(4..=8) {
        let found = checked(p, &after(p, &[]), &["k"], 50);
        let stops = found.turns.iter().map(|t| t.stop);
        let keys: Vec<bool> = stops.map(|s| matches!(s, Stop::Key { .. })).collect();
        assert_eq!(keys, [true, false, true, false]);
        assert_eq!(found.turns[1].text, "120\n>");
        // Without lines only a key prompt has an answer.
        let mut m = Machine::new(p.clone(), seeded(9));
        m.run(&mut (), BUDGET);
        turn(&mut m, "k");
        let found = repeat(p, &seeded(9), &m.snapshot(), &[], KEY, 50, BUDGET);
        assert_eq!(found.end, End::Refused(InputError::Unexpected));
        assert_eq!(found.turns.len(), 1);
    }
}

#[test]
fn stories_end() {
    for p in &*STORIES {
        let found = checked(p, &after(p, &[]), &["q"], 50);
        assert_eq!((found.end, found.turns.len()), (End::Quit, 4));
        assert_eq!(found.turns[3].stop, Stop::Quit);
        let again = repeat(p, &seeded(9), &found.last, &["q"], KEY, 50, BUDGET);
        assert_eq!((again.end, again.turns.len()), (End::Quit, 0));

        let found = checked(p, &after(p, &[]), &["f"], 50);
        let last = found.turns.last().unwrap();
        assert_eq!((found.turns.len(), last.text.as_str()), (3, "3\n"));
        match (found.end, last.stop) {
            (End::Fault(end), Stop::Fault(stop)) => {
                assert_eq!((end, end.kind), (stop, FaultKind::DivisionByZero));
            }
            other => panic!("{other:?}"),
        }

        let found = repeat(p, &seeded(9), &after(p, &[]), &["h", "l"], KEY, 50, 1000);
        assert_eq!((found.end, found.turns.len()), (End::Budget, 2));
        assert_eq!(
            (found.turns[1].stop, found.turns[1].steps),
            (Stop::Budget, 1000)
        );
    }
}

#[test]
fn restarts_are_counted() {
    ends(3..=8, &[], &["b"], End::Repeats { tail: 0, period: 1 });
    for p in &*STORIES {
        let found = checked(p, &after(p, &[]), &["h", "b"], 50);
        assert_eq!(found.end, End::Repeats { tail: 0, period: 2 });
        let restarts: Vec<_> = found.turns.iter().map(|t| t.restarts).collect();
        assert_eq!(restarts, [0, 1]);
        // The generator goes on after a restart.
        let found = checked(p, &after(p, &[]), &["r"], 20);
        assert_eq!((found.end, found.turns.len()), (End::Turns, 20));
        assert!(found.turns.iter().all(|t| (t.restarts, t.draws) == (1, 1)));
    }
}

#[test]
fn a_stack_that_grows() {
    for p in &*STORIES {
        let from = after(p, &[]);
        let found = checked(p, &from, &["g"], 40);
        assert_eq!(found.end, End::Turns);
        let mut m = Machine::new(p.clone(), seeded(9));
        m.restore(&from).unwrap();
        let first = m.frames().len() as u32;
        let frames = found.turns.iter().map(|t| t.frames);
        assert!(frames.eq(first + 1..=first + 40));
        m.restore(&found.last).unwrap();
        assert_eq!(m.frames().len() as u32, first + 40);
    }
}

#[test]
fn draws_are_counted() {
    for p in &*STORIES {
        let found = checked(p, &after(p, &[]), &["d", "h"], 9);
        assert_eq!(found.end, End::Turns);
        let draws: Vec<_> = found.turns.iter().map(|t| t.draws).collect();
        assert_eq!(draws, [1, 0, 1, 0, 1, 0, 1, 0, 1]);
        // A result that is chosen is a draw, and setting the generator is none.
        let mut m = Machine::new(p.clone(), seeded(9));
        m.run(&mut (), BUDGET);
        m.choose(&[3]);
        let found = checked(p, &m.snapshot(), &["d"], 1);
        assert_eq!(
            (found.turns[0].text.as_str(), found.turns[0].draws),
            ("3\n>", 1)
        );
        let found = checked(p, &after(p, &[]), &["n"], 1);
        assert_eq!(found.turns[0].draws, 1);
    }
}

/// Equal snapshots can have other levels of undo, which run out here.
#[test]
fn undo_levels_are_part_of_the_state() {
    for p in stories(5..=8) {
        let found = checked(p, &after(p, &["s", "s", "s"]), &["u"], 50);
        assert_eq!((found.end, found.turns.len()), (End::Quit, 4));
        assert!(after(p, &["s", "s", "s"]) != after(p, &["s", "s", "s", "u"]));
        assert!(after(p, &["s", "s", "s", "u"]) == after(p, &["s", "s", "s", "u", "u"]));
        let texts: Vec<_> = found.turns.iter().map(|t| t.text.as_str()).collect();
        assert_eq!(texts, ["2\n>", "2\n>", "2\n>", "none\n"]);
        // Two turns that save and take a level go round.
        let found = checked(p, &after(p, &[]), &["s", "u"], 50);
        assert!(matches!(found.end, End::Repeats { period: 2, .. }));
        // Levels that nothing takes make no difference.
        let found = checked(p, &after(p, &["s"]), &["s"], 50);
        assert!(matches!(found.end, End::Repeats { period: 1, .. }));
        assert!(found.turns.len() < 4);
    }
}

#[test]
fn inputs_that_are_refused() {
    let (p, q) = (&STORIES[0], &STORIES[1]);
    let refused = |from: &Snapshot, lines: &[&str]| {
        let found = repeat(p, &seeded(9), from, lines, KEY, 50, BUDGET);
        let End::Refused(error) = found.end else {
            panic!("{:?}", found.end)
        };
        (error, found.turns.len(), found.last == *from)
    };
    let from = after(p, &[]);
    let long = "h".repeat(60);
    assert_eq!(refused(&from, &["h", &long]), (InputError::Long, 1, false));
    assert_eq!(refused(&from, &[]), (InputError::Unexpected, 0, true));
    let start = Machine::new(p.clone(), seeded(9)).snapshot();
    assert_eq!(refused(&start, &["h"]), (InputError::Unexpected, 0, true));
    assert_eq!(
        refused(&after(q, &[]), &["h"]),
        (InputError::Story, 0, true)
    );
    let none = repeat(p, &seeded(9), &from, &["h"], KEY, 0, BUDGET);
    assert!(none.end == End::Turns && none.turns.is_empty() && none.last == from);
}

/// Global 17 has the score, unless a flag of the header says that it has the time.
#[test]
fn the_score_of_version_3() {
    let score = |mut story: Vec<u8>, time: bool| {
        story[1] |= u8::from(time) << 1;
        let mut m = Machine::new(program(story), seeded(1));
        m.run(&mut (), BUDGET);
        m.score()
    };
    assert_eq!(score(compile("repeat", 3), false), Some(-7));
    assert_eq!(score(compile("repeat", 3), true), None);
    for version in 4..=8 {
        assert_eq!(score(compile("repeat", version), false), None);
    }
}

#[test]
#[ignore = "needs fixturecache fetch tests/stories.toml"]
fn waiting_in_real_stories() {
    for name in ["zork2", "trinity"] {
        let p = program(std::fs::read(cached(name)).unwrap());
        let mut m = Machine::new(p.clone(), seeded(9));
        // Trinity wants keys before its first line.
        while let Stop::Key { .. } = m.run(&mut (), BUDGET) {
            m.give(&Input::Key(13)).unwrap();
        }
        let found = checked(&p, &m.snapshot(), &["wait"], 20_000);
        assert!(
            matches!(found.end, End::Repeats { .. }),
            "{name}: {:?}",
            found.end
        );
    }
}
