//! Machine code against the interpreter: the same stops, steps, frames, memory and output at any
//! budget.
#[path = "common/make.rs"]
mod make;
#[path = "common/play.rs"]
mod play;
use dezorkify::{
    Config, FaultKind, Input, Job, Machine, Program, Snapshot, Stop, Story, run_batch,
};
use make::random_story;
use play::{cached, compile, seeded};
use proptest::prelude::*;
use rand::{Rng, SeedableRng, rngs::StdRng};
use std::sync::{Arc, LazyLock};

const LINES: [&str; 8] = ["ball foo ball", "c", "r", "n", "m", "f", "z", "look"];

fn story(bytes: &[u8]) -> Option<Story> {
    Story::new(bytes.to_vec()).ok()
}

/// Two machines that must agree.
struct Pair {
    program: Arc<Program>,
    /// Whether to wait for machine code before each run, and not to run while it is made.
    settled: bool,
    fast: Machine,
    slow: Machine,
}

impl Pair {
    fn new(bytes: &[u8], after: u16, seed: u32) -> Option<Pair> {
        let fast = Program::compiled(story(bytes)?, after);
        let slow = Program::interpreted(story(bytes)?);
        let machine = |p| Machine::new(p, seeded(seed));
        Some(Pair {
            fast: machine(fast.clone()),
            program: fast,
            settled: true,
            slow: machine(slow),
        })
    }

    #[track_caller]
    fn same(&mut self) -> Snapshot {
        let (a, b) = (&mut self.fast, &mut self.slow);
        assert_eq!((a.steps(), a.pc()), (b.steps(), b.pc()));
        assert_eq!(a.frames(), b.frames());
        let (at, other) = (a.memory(), b.memory());
        if at != other {
            let differs = (0..at.len()).filter(|&n| at[n] != other[n]);
            panic!("{:x?} differ at {:x}", differs.collect::<Vec<_>>(), a.pc());
        }
        assert_eq!(a.take_output(), b.take_output());
        let (a, b) = (a.snapshot(), b.snapshot());
        assert_eq!(a.hash(), b.hash());
        assert!(a == b);
        a
    }

    #[track_caller]
    fn run(&mut self, budget: u64) -> Stop {
        if self.settled {
            self.program.settle();
        }
        let stop = self.fast.run(&mut (), budget);
        assert_eq!(stop, self.slow.run(&mut (), budget));
        stop
    }

    /// Run about as many steps with random budgets, inputs, returns to old states and changes of
    /// memory.
    fn play(&mut self, rng: &mut StdRng, steps: u64) {
        let mut old = vec![self.same()];
        while self.slow.steps() < steps {
            let budget = match rng.random_range(0..4) {
                0 => rng.random_range(0..4),
                1 => rng.random_range(0..64),
                2 => rng.random_range(0..1000),
                _ => rng.random_range(0..20_000),
            };
            let stop = self.run(budget);
            let now = self.same();
            if rng.random_range(0..8) == 0 && old.len() < 32 {
                old.push(now);
            }
            let input = match stop {
                Stop::Line { room, .. } => {
                    let line = LINES[rng.random_range(0..LINES.len())];
                    Some(Input::Line(line.chars().take(room.into()).collect()))
                }
                Stop::Key { .. } => Some(Input::Key(rng.random_range(b' '..127))),
                Stop::Budget if rng.random_range(0..32) > 0 => None,
                _ => {
                    // The end, or for a change.
                    let from = &old[rng.random_range(0..old.len())];
                    let address = rng.random_range(0x40..from.memory().len() as u32);
                    let value = [rng.random_range(0..32)];
                    for m in [&mut self.fast, &mut self.slow] {
                        m.restore(from).unwrap();
                        m.poke(address, &value).unwrap();
                    }
                    // Even a state that ends at once makes some progress.
                    if self.run(1) != Stop::Budget && old.len() > 1 {
                        old.pop();
                    }
                    if old.len() == 1 && self.slow.steps() == 0 {
                        return;
                    }
                    None
                }
            };
            if let Some(input) = input {
                let given = self.fast.give(&input);
                assert_eq!(given, self.slow.give(&input));
            }
        }
    }
}

fn agree(bytes: &[u8], after: u16, seed: u64, steps: u64) {
    for settled in [true, false] {
        if let Some(mut pair) = Pair::new(bytes, after, seed as u32) {
            pair.settled = settled;
            pair.play(&mut StdRng::seed_from_u64(seed), steps);
        }
    }
}

/// The fixtures by version.
static FIXTURES: LazyLock<Vec<Vec<u8>>> = LazyLock::new(|| {
    let play = (3..=8).map(|v| compile("play", v));
    play.chain([5, 6, 8].map(|v| compile("keys", v))).collect()
});

proptest! {
    #[test]
    fn random_stories(version in 3u8..=8, seed: u64, after in prop_oneof![0u16..4, 4u16..200]) {
        agree(&random_story(version, seed), after, seed, 30_000);
    }

    #[test]
    fn damaged_stories(which in 0usize..9, seed: u64, after in 0u16..4,
        edits in prop::collection::vec((any::<prop::sample::Index>(), any::<u8>()), 1..30)) {
        let mut bytes = FIXTURES[which].clone();
        for (at, value) in edits {
            let at = at.index(bytes.len());
            bytes[at] = value;
        }
        agree(&bytes, after, seed, 20_000);
    }
}

#[test]
fn fixtures() {
    for (seed, bytes) in (0..).zip(FIXTURES.iter()) {
        for after in [0, 1, 20] {
            let mut pair = Pair::new(bytes, after, seed as u32).unwrap();
            pair.play(&mut StdRng::seed_from_u64(seed), 200_000);
            assert!(pair.program.machine_code() > 1000);
        }
    }
}

/// A story of version 5 with a word of code for the start and a routine at `ROUTINE`.
fn small(first_global: u16, start: &[u8], routine: &[u8]) -> Vec<u8> {
    let mut story = vec![0; ROUTINE];
    story[0] = 5;
    for (at, value) in [(6, START as u16), (0x0c, 0x40), (0x0e, START as u16)] {
        story[at..at + 2].copy_from_slice(&value.to_be_bytes());
    }
    story[0x40..0x42].copy_from_slice(&first_global.to_be_bytes());
    story[START..START + start.len()].copy_from_slice(start);
    story.extend(routine);
    story.resize(story.len().next_multiple_of(4), 0);
    story
}

const START: usize = 0x400;
const ROUTINE: usize = 0x440;
const PACKED: [u8; 2] = ((ROUTINE / 4) as u16).to_be_bytes();

/// Run to the end in a few pieces.
fn to_the_end(bytes: &[u8]) -> Stop {
    let mut pair = Pair::new(bytes, 1, 1).unwrap();
    for budget in [1000, 65_536, 131_000, u64::MAX] {
        let stop = pair.run(budget);
        pair.same();
        if stop != Stop::Budget {
            return stop;
        }
    }
    unreachable!()
}

#[test]
fn a_stack_that_becomes_full() {
    let [high, low] = PACKED;
    // push 7, dec g00 and jz g00 in a loop, then calls that push their value.
    let call = [0x88, high, low, 0];
    let mut start = vec![0xe8, 0x7f, 7, 0x96, 0x10, 0xa0, 0x10, 0x3f, 0xf9];
    start.extend(call.repeat(3));
    start.extend([0x8c, 0xff, 0xf3]);
    for locals in [0, 1, 2, 15] {
        // add 1 2 -> sp; ret_popped
        let routine = [locals, 0x14, 1, 2, 0, 0xb8];
        for pushes in 65_510..=65_535 {
            let stop = to_the_end(&small(pushes, &start, &routine));
            assert!(matches!(stop, Stop::Fault(f) if f.kind == FaultKind::StackFull));
        }
    }
}

/// Globals can be written by address, lie across pages, or be in the header.
#[test]
fn globals_in_odd_places() {
    for at in [0x40u16, 0xff, 0x10, 0x3f] {
        let [high, low] = at.to_be_bytes();
        // inc g00; storew at 0 g01; add g00 g00 -> g01; inc g01; jump back
        let mixed = [
            0x95, 16, 0xe1, 0x1b, high, low, 0, 17, 0x74, 16, 16, 17, 0x95, 17, 0x8c, 0xff, 0xf1,
        ];
        // inc g00; jump back
        for start in [&mixed[..], &[0x95, 16, 0x8c, 0xff, 0xfd]] {
            let mut bytes = small(0, start, &[]);
            bytes[0x0c..0x0e].copy_from_slice(&[high, low]);
            let mut pair = Pair::new(&bytes, 1, 1).unwrap();
            for budget in 100..200 {
                assert_eq!(pair.run(budget), Stop::Budget);
                pair.same();
            }
            assert!(pair.program.machine_code() > 0);
        }
    }
}

#[test]
fn calls_as_deep_as_they_go() {
    let [high, low] = PACKED;
    // call_1n
    let call = [0x8f, high, low];
    for routine in [
        [&[0][..], &call].concat(),
        [&[1, 0x95, 16], &call[..]].concat(),
        // With a value on the stack of each.
        [&[0, 0xe8, 0x7f, 7], &call[..]].concat(),
    ] {
        let stop = to_the_end(&small(0, &call, &routine));
        assert!(matches!(stop, Stop::Fault(f) if f.kind == FaultKind::StackFull));
    }
}

/// Machines on all threads make the code of a program while others run it.
#[test]
fn threads_that_compile_at_once() {
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(8)
        .build()
        .unwrap();
    for (seed, bytes) in (0..).zip(FIXTURES.iter().take(6)) {
        let slow = Program::interpreted(story(bytes).unwrap());
        let mut machine = Machine::new(slow.clone(), seeded(seed));
        machine.run(&mut (), 1_000_000);
        let start = machine.snapshot();
        let jobs: Vec<Job> = (0..256)
            .map(|n| Job {
                input: Some(Input::Line(LINES[n % LINES.len()].into())),
                seed: Some(n as u32 / 16),
                ..Job::new(&start)
            })
            .collect();
        let run = |p: &Arc<Program>| {
            let done = pool.install(|| run_batch::<()>(p, &Config::default(), &jobs, 1_000_000));
            let done = done.into_iter().map(|o| o.unwrap());
            let rows = done.map(|o| (o.stop, o.steps, o.output, o.snapshot.hash()));
            rows.collect::<Vec<_>>()
        };
        let expected = run(&slow);
        for after in [0, 1, 5, 50, 500].repeat(3) {
            let fast = Program::compiled(story(bytes).unwrap(), after);
            assert!(run(&fast) == expected);
            fast.settle();
            assert!(fast.machine_code() > 0);
            assert!(run(&fast) == expected);
        }
    }
}

#[test]
#[ignore = "needs fixturecache fetch tests/stories.toml"]
fn published_stories() {
    let manifest = std::fs::read_to_string("tests/stories.toml").unwrap();
    let ids = manifest
        .lines()
        .filter_map(|l| l.strip_prefix("[fixtures.")?.strip_suffix(']'));
    let words = [
        "look",
        "inventory",
        "take all",
        "north",
        "yes",
        "wait",
        "open door",
        "all",
    ];
    for id in ids {
        let bytes = std::fs::read(cached(id)).unwrap();
        for (after, settled) in [(1, true), (100, true), (1, false), (100, false)] {
            let mut pair = Pair::new(&bytes, after, 1).unwrap();
            pair.settled = settled;
            let mut rng = StdRng::seed_from_u64(after.into());
            let mut line = words.iter().cycle();
            for _ in 0..120 {
                let mut stop;
                loop {
                    let most = [10, 1000, 100_000][rng.random_range(0..3)];
                    stop = pair.run(rng.random_range(0..most));
                    if stop != Stop::Budget {
                        break;
                    }
                }
                pair.same();
                let input = match stop {
                    Stop::Line { .. } => Input::Line((*line.next().unwrap()).into()),
                    Stop::Key { .. } => Input::Key(13),
                    _ => break,
                };
                for m in [&mut pair.fast, &mut pair.slow] {
                    m.give(&input).unwrap();
                }
            }
        }
    }
}
