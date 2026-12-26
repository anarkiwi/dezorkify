//! Batches with goals, coverage and cancelling, and what can be read of snapshots.
#[path = "common/play.rs"]
mod play;
use dezorkify::*;
use play::*;
use std::{
    sync::{
        Arc, LazyLock,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    time::Duration,
};

static STORIES: LazyLock<Vec<Arc<Program>>> =
    LazyLock::new(|| (3..=8).map(|v| program(compile("play", v))).collect());

const LINES: [&str; 8] = ["c", "r", "m", "f", "n", "d", "q", "ball foo"];

fn machine(p: &Arc<Program>) -> Machine {
    Machine::new(p.clone(), Config::default())
}

fn first(p: &Arc<Program>) -> Snapshot {
    let mut m = machine(p);
    m.run(&mut (), BUDGET);
    m.snapshot()
}

fn line<'a>(from: &'a Snapshot, text: &str) -> Job<'a> {
    Job {
        input: Some(Input::Line(text.into())),
        ..Job::new(from)
    }
}

fn turns(
    p: &Arc<Program>,
    jobs: &[Job],
    goal: Option<&Goal>,
    known: Option<&Pcs>,
    budget: u64,
) -> Turns {
    let plan = Plan {
        config: &Config::default(),
        budget,
        goal,
        known,
        cancel: &AtomicBool::new(false),
    };
    run_turns(p, &plan, jobs.len(), |n| jobs[n].clone()).unwrap()
}

fn one(p: &Arc<Program>, job: Job, goal: Option<&Goal>, budget: u64) -> Row {
    turns(p, &[job], goal, None, budget).rows.remove(0)
}

/// The stop, address, number of steps and state when a goal is checked from outside after each
/// instruction.
fn by_steps(p: &Arc<Program>, job: &Job, budget: u64, goal: &Goal) -> (Stop, u32, u64, Snapshot) {
    let mut m = machine(p);
    m.restore(job.from).unwrap();
    m.give(job.input.as_ref().unwrap()).unwrap();
    let (steps, before) = (m.steps(), m.memory().to_vec());
    let is = |memory: &[u8], address: u32, value: u16| {
        memory[address as usize..][..2] == value.to_be_bytes()
    };
    let mut old = before.clone();
    // The input instruction ends without a step.
    let mut stop = m.run(&mut (), 0);
    let stop = loop {
        if stop != Stop::Budget {
            break stop;
        }
        let met = match goal {
            Goal::Word { address, value } => {
                is(m.memory(), *address, *value) && !is(&old, *address, *value)
            }
            Goal::Changed(ranges) => ranges.iter().any(|r| {
                let r = r.start as usize..r.end as usize;
                m.memory()[r.clone()] != before[r]
            }),
            Goal::At(pc) => m.pc() == *pc,
        };
        if met {
            break Stop::Observer;
        }
        if m.steps() - steps == budget {
            break Stop::Budget;
        }
        old = m.memory().to_vec();
        stop = m.run(&mut (), 1);
    };
    (stop, m.pc(), m.steps() - steps, m.snapshot())
}

#[test]
fn goals_stop_after_the_instruction_that_meets_them() {
    let mut met = 0;
    for p in STORIES.iter() {
        let from = first(p);
        let changes = |text| {
            let after = one(p, line(&from, text), None, BUDGET).snapshot;
            after.changes(&from)
        };
        // The counter of the fixture is the last word that changes.
        let address = changes("c").last().unwrap().end - 2;
        let mut m = machine(p);
        m.restore(&from).unwrap();
        let mut seen = Coverage::default();
        turn_with(&mut m, "f", &mut seen);
        let mut goals = vec![
            Goal::Word { address, value: 1 },
            Goal::Word { address, value: 2 },
            Goal::Changed(changes("m")),
            Goal::Changed(vec![]),
        ];
        goals.extend(seen.executed().step_by(7).map(Goal::At));
        for goal in &goals {
            for (text, budget) in LINES.iter().flat_map(|t| [(t, 3), (t, 60), (t, 5000)]) {
                let job = line(&from, text);
                let (stop, pc, steps, state) = by_steps(p, &job, budget, goal);
                let row = one(p, job, Some(goal), budget);
                let found = (row.stop.unwrap(), row.pc, row.steps);
                assert_eq!(found, (stop, pc, steps), "{goal:?} {text} {budget}");
                assert!(row.snapshot == state);
                met += usize::from(stop == Stop::Observer);
            }
        }
    }
    assert!(met > 100);
}

#[test]
fn a_run_goes_on_after_a_goal() {
    let p = &STORIES[2];
    let from = first(p);
    let whole = one(p, line(&from, "f"), None, BUDGET);
    // The routine that calls itself passes the same place again and again.
    let mut m = machine(p);
    m.restore(&from).unwrap();
    m.give(&Input::Line("f".into())).unwrap();
    while m.frames().len() < 5 {
        m.run(&mut (), 1);
    }
    let goal = Goal::At(m.pc());
    let mut row = one(p, line(&from, "f"), Some(&goal), BUDGET);
    let (mut text, mut steps, mut times) = (row.output.text.clone(), row.steps, 0);
    while row.stop == Ok(Stop::Observer) {
        times += 1;
        assert_eq!(row.snapshot.prompt(), Prompt::None);
        row = one(p, Job::new(&row.snapshot), Some(&goal), BUDGET);
        text += &row.output.text;
        steps += row.steps;
    }
    assert!(times >= 100);
    assert_eq!((&text, steps), (&whole.output.text, whole.steps));
    assert!(row.snapshot == whole.snapshot);
}

#[test]
fn fresh_instructions_are_those_that_were_not_known() {
    for p in STORIES.iter() {
        let from = first(p);
        let jobs: Vec<Job> = LINES.iter().map(|text| line(&from, text)).collect();
        let seen = run_batch::<Coverage>(p, &Config::default(), &jobs, BUDGET);
        let seen: Vec<Vec<u32>> = seen
            .into_iter()
            .map(|o| o.unwrap().observer.executed().collect())
            .collect();
        let mut known = Pcs::default();
        seen[0].iter().for_each(|&pc| known.insert(pc));
        for goal in [None, Some(&Goal::At(1))] {
            let batch = turns(p, &jobs, goal, Some(&known), BUDGET);
            for (row, seen) in batch.rows.iter().zip(&seen) {
                let new = seen.iter().filter(|pc| !known.contains(**pc)).count();
                assert_eq!(row.fresh as usize, new);
            }
            assert_eq!(batch.rows[0].fresh, 0);
            assert!(batch.fresh.iter().all(|pc| !known.contains(pc)));
            let mut all = known.clone();
            all.merge(&batch.fresh);
            let mut expected = seen.concat();
            expected.sort_unstable();
            expected.dedup();
            assert!(all.iter().eq(expected.iter().copied()));
            assert_eq!(all.len(), expected.len());
            assert!(!all.is_empty() && !all.contains(u32::MAX));
        }
    }
}

#[test]
fn jobs_that_do_not_fit_are_refused() {
    let p = &STORIES[0];
    let from = first(p);
    let after = |text| one(p, line(&from, text), None, BUDGET).snapshot;
    let (quit, fault) = (after("q"), after("d"));
    assert_eq!(from.prompt(), Prompt::Line);
    assert_eq!(quit.prompt(), Prompt::Quit);
    assert_eq!(fault.prompt(), Prompt::Fault);
    let key = Job {
        input: Some(Input::Key(13)),
        ..Job::new(&from)
    };
    let refused = [line(&quit, "c"), line(&fault, "c"), Job::new(&from), key];
    let jobs = [&refused[..], &[line(&from, "c")]].concat();
    let rows = turns(p, &jobs, None, None, BUDGET).rows;
    for (row, job) in rows.iter().zip(&refused) {
        assert_eq!(row.stop, Err(InputError::Unexpected));
        assert!(row.snapshot == *job.from);
        assert_eq!((row.pc, row.steps), (job.from.pc(), 0));
    }
    assert!(matches!(rows[4].stop, Ok(Stop::Line { .. })));
    assert_eq!(rows[4].output.text, "1: 1\n1\n>");
}

/// A story whose first instruction jumps to itself.
fn endless() -> Arc<Program> {
    let mut bytes = compile("play", 5);
    let start = usize::from(u16::from_be_bytes([bytes[6], bytes[7]]));
    bytes[start..start + 3].copy_from_slice(&[0x8c, 0xff, 0xff]);
    program(bytes)
}

#[test]
fn a_batch_can_be_cancelled() {
    let p = endless();
    let from = machine(&p).snapshot();
    let config = Config::default();
    let plan = |cancel, budget| Plan {
        config: &config,
        budget,
        goal: None,
        known: None,
        cancel,
    };
    let cancel = AtomicBool::new(false);
    let pool = rayon::ThreadPoolBuilder::new().num_threads(2);
    let pool = pool.build().unwrap();
    std::thread::scope(|s| {
        let batch = s.spawn(|| {
            let plan = plan(&cancel, u64::MAX);
            pool.install(|| run_turns(&p, &plan, 100, |_| Job::new(&from)).is_none())
        });
        std::thread::sleep(Duration::from_millis(50));
        assert!(!batch.is_finished());
        cancel.store(true, Relaxed);
        assert!(batch.join().unwrap());
    });
    let batch = run_turns(&p, &plan(&AtomicBool::new(false), 10_000_000), 1, |_| {
        Job::new(&from)
    });
    let row = &batch.unwrap().rows[0];
    assert_eq!((row.stop, row.steps), (Ok(Stop::Budget), 10_000_000));
}

#[test]
fn snapshots_read_as_machines_do() {
    for p in STORIES.iter() {
        let mut m = machine(p);
        m.run(&mut (), BUDGET);
        for text in ["c", "m", "c", "f"] {
            turn(&mut m, text);
            let s = m.snapshot();
            assert_eq!(s.pc(), m.pc());
            assert_eq!(s.score(p), m.score());
            for variable in 16..=255 {
                assert_eq!(s.global(p, variable), m.global(variable));
            }
            let (memory, story) = (m.memory(), p.story().bytes());
            let end = p.story().layout().length.min(1 << 16);
            for at in 0..end + 300 {
                let fixed = story.get(at as usize).filter(|_| at < end);
                let expected = memory.get(at as usize).or(fixed);
                assert_eq!(s.byte(p, at).as_ref(), expected, "{at}");
            }
            for at in (0..memory.len() - 1).step_by(101).chain([255, 511]) {
                let word = u16::from_be_bytes([memory[at], memory[at + 1]]);
                assert_eq!(s.word(p, at as u32), Some(word));
            }
            assert_eq!(s.word(p, u32::MAX), None);
        }
    }
}

#[test]
fn unique_keeps_the_first_of_each() {
    let p = &STORIES[0];
    let from = first(p);
    let mut all = vec![from.clone()];
    for _ in 0..3 {
        let next = |s| ["c", "r", "m"].map(|text| line(s, text));
        let jobs: Vec<Job> = all.iter().flat_map(next).collect();
        let rows = turns(p, &jobs, None, None, BUDGET).rows;
        all.extend(rows.into_iter().map(|r| r.snapshot));
        for mask in [
            Mask::new(&[], false),
            Mask::new(&[], true),
            Mask::new(std::slice::from_ref(&(0..u32::MAX)), true),
        ] {
            let mut kept: Vec<usize> = Vec::new();
            for (n, s) in all.iter().enumerate() {
                if !kept.iter().any(|&k| all[k].same_without(s, &mask)) {
                    kept.push(n);
                }
            }
            assert_eq!(unique(&all, &mask), kept);
        }
    }
    assert!(unique(&all, &Mask::new(&[], false)).len() < all.len());
}

#[test]
fn pokes_change_each_snapshot() {
    let p = &STORIES[2];
    let all = [
        first(p),
        one(p, line(&first(p), "c"), None, BUDGET).snapshot,
    ];
    let end = all[0].memory().len() as u32;
    let (addresses, values) = ([end - 1, 64, 700], [[1, 2, 3], [4, 5, 6]]);
    let poke = |addresses: &[u32]| {
        let values = |n: usize| &values[n][..];
        poke_all(p, &Config::default(), &all, addresses, values)
    };
    for ((old, new), values) in all.iter().zip(poke(&addresses).unwrap()).zip(&values) {
        let mut memory = old.memory();
        for (&at, &value) in addresses.iter().zip(values) {
            memory[at as usize] = value;
        }
        assert!(new.memory() == memory);
        assert_eq!((new.prompt(), new.pc()), (Prompt::Line, old.pc()));
    }
    let outside = poke(&[64, end]);
    assert!(matches!(outside, Err(InputError::Address)));
}

#[test]
fn repeats_can_be_cancelled() {
    let p = &STORIES[2];
    let (from, config) = (first(p), Config::default());
    let repeat = |cancel| {
        let cancel = AtomicBool::new(cancel);
        repeat_until(p, &config, &from, &["c"], 13, 5, BUDGET, &cancel)
    };
    let (all, none) = (repeat(false), repeat(true));
    assert_eq!((all.end, all.turns.len()), (End::Turns, 5));
    assert_eq!((none.end, none.turns.len()), (End::Cancelled, 0));
}
