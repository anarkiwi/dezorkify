//! Exploration of a fixture, and each way that it gives played by a machine of its own.
#[path = "common/play.rs"]
mod play;
use dezorkify::{
    Config, Exploration, Explored, Machine, Observer, Program, Side, Snapshot, Stop, Way, explore,
};
use play::{cached, compile, program};
use std::{
    collections::BTreeSet,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed},
    },
};

const TURNS: usize = 12;
/// Some changes make a story loop.
const BUDGET: u64 = 200_000;

fn run(program: &Arc<Program>, players: usize, rounds: usize, inputs: &[&str]) -> Explored {
    let inputs: Vec<String> = inputs.iter().map(|&line| line.into()).collect();
    let (config, cancel) = (Config::default(), AtomicBool::new(false));
    let plan = Exploration {
        config: &config,
        budget: BUDGET,
        players,
        turns: TURNS,
        rounds,
        inputs: &inputs,
        cancel: &cancel,
    };
    explore(program, &plan, |_, _, _| ()).unwrap()
}

#[derive(Default)]
struct Taken(BTreeSet<Side>);

impl Observer for Taken {
    const FLOW: bool = true;
    fn branch(&mut self, pc: u32, taken: bool) {
        self.0.insert(Side { pc, taken });
    }
}

/// Go a way from the start. Returns the last stop, the state, the text of all turns and what the last
/// turn took.
fn go(program: &Arc<Program>, way: &Way) -> (Stop, Snapshot, String, Taken) {
    let seed = way.seed;
    let mut m = Machine::new(
        program.clone(),
        Config {
            seed,
            ..Config::default()
        },
    );
    let (mut text, mut last, mut inputs) = (String::new(), None, way.inputs.iter());
    for turn in 0..=way.inputs.len() {
        if turn > 0 {
            m.give(inputs.next().unwrap()).unwrap();
        }
        let (mut taken, start) = (Taken::default(), m.steps());
        for change in way.changes.iter().filter(|c| c.turn == turn) {
            let ran = m.steps() - start;
            assert_eq!(m.run(&mut taken, change.step - ran), Stop::Budget);
            let at = change.address as usize;
            assert_eq!(m.memory()[at..at + change.old.len()], change.old[..]);
            m.poke(change.address, &change.new).unwrap();
        }
        let stop = m.run(&mut taken, BUDGET);
        text += &m.take_output().text;
        last = Some((stop, taken));
    }
    let (stop, taken) = last.unwrap();
    (stop, m.snapshot(), text, taken)
}

#[test]
fn each_way_leads_to_its_side_and_state() {
    for version in [3, 5, 8] {
        let program = program(compile("explore", version));
        let found = run(&program, 4, 4, &["look"]);
        assert!(found.sides.iter().any(|s| !s.way.changes.is_empty()));
        for reached in &found.sides {
            let (_, state, _, taken) = go(&program, &reached.way);
            assert!(taken.0.contains(&reached.side), "{reached:?}");
            assert!(state == reached.state, "{reached:?}");
        }
        for broken in &found.faults {
            assert_eq!(go(&program, &broken.way).0, Stop::Fault(broken.fault));
        }
    }
}

#[test]
fn changes_open_what_play_cannot() {
    let program = program(compile("explore", 5));
    let texts = |found: &Explored| -> String {
        let ways = found.sides.iter().map(|side| go(&program, &side.way).2);
        ways.collect()
    };
    let hidden = ["Secret.", "Deep.", "Many.", "Open."];
    let played = run(&program, 4, 0, &[]);
    let text = texts(&played);
    assert!(hidden.iter().all(|word| !text.contains(word)));
    assert!(played.faults.is_empty() && !played.left.is_empty());
    let found = run(&program, 4, 4, &[]);
    let text = texts(&found);
    for word in hidden {
        assert!(text.contains(word), "{word}");
    }
    // Nothing writes this global, so its branch stays shut.
    assert!(!text.contains("Never."));
    assert_eq!(found.faults.len(), 1);
    assert!(!found.faults[0].way.changes.is_empty());
}

#[test]
fn sides_and_what_is_left_share_no_side() {
    let program = program(compile("explore", 3));
    let found = run(&program, 4, 1, &[]);
    let sides: Vec<Side> = found.sides.iter().map(|s| s.side).collect();
    assert!(sides.is_sorted_by(|a, b| a < b));
    for side in &found.left {
        let other = Side {
            taken: !side.taken,
            ..*side
        };
        assert!(sides.contains(&other) && !sides.contains(side));
    }
}

#[test]
fn threads_change_nothing() {
    let program = program(compile("explore", 5));
    let with = |threads| {
        let pool = rayon::ThreadPoolBuilder::new().num_threads(threads);
        let found = pool.build().unwrap().install(|| run(&program, 9, 3, &[]));
        serde_json::to_string(&found).unwrap()
    };
    assert_eq!(with(1), with(7));
}

#[test]
fn inputs_come_first_and_players_differ() {
    let program = program(compile("explore", 5));
    let found = run(
        &program,
        3,
        0,
        &["reset", "a line that has too many letters for the buffer"],
    );
    let first = |s: &&dezorkify::Reached| s.way.inputs.len() > 2;
    let ways: Vec<&Way> = found.sides.iter().filter(first).map(|s| &s.way).collect();
    for way in ways {
        assert_eq!(way.inputs[0], dezorkify::Input::Line("reset".into()));
    }
    assert!(found.sides.iter().all(|s| (1..=3).contains(&s.way.seed)));
}

#[test]
fn it_can_be_cancelled_and_tells_how_far_it_is() {
    let program = program(compile("explore", 5));
    let (config, cancel) = (Config::default(), AtomicBool::new(false));
    let plan = Exploration {
        config: &config,
        budget: BUDGET,
        players: 5,
        turns: 2,
        rounds: 3,
        inputs: &[],
        cancel: &cancel,
    };
    let steps = AtomicUsize::new(0);
    let step = |round, done, count| {
        assert!(done <= count && (round > 0 || count == 5));
        steps.fetch_add(1, Relaxed);
        cancel.store(round == 1, Relaxed);
    };
    assert!(explore(&program, &plan, step).is_none());
    assert!(steps.load(Relaxed) > 5);
}

#[test]
#[ignore = "needs fixturecache fetch tests/stories.toml"]
fn ways_of_published_stories() {
    // Threads that count the same lines for coverage hold each other up.
    let pool = rayon::ThreadPoolBuilder::new().num_threads(2);
    let pool = pool.build().unwrap();
    for id in ["zork2", "sherlock", "journey"] {
        let program = program(std::fs::read(cached(id)).unwrap());
        let found = pool.install(|| run(&program, 4, 2, &[]));
        println!(
            "{id}: {} sides, {} left",
            found.sides.len(),
            found.left.len()
        );
        for reached in found.sides.iter().step_by(7) {
            let (_, state, _, taken) = go(&program, &reached.way);
            assert!(taken.0.contains(&reached.side), "{id} {:?}", reached.side);
            assert!(state == reached.state, "{id} {:?}", reached.side);
        }
        for broken in &found.faults {
            assert_eq!(go(&program, &broken.way).0, Stop::Fault(broken.fault));
        }
    }
}
