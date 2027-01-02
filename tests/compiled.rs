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

/// Two machines that must agree. They show text if the seed is even.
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
        let config = Config {
            text: seed.is_multiple_of(2),
            ..seeded(seed)
        };
        let machine = |p| Machine::new(p, config.clone());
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
    fn random_stories(version in 1u8..=8, seed: u64, after in prop_oneof![0u16..4, 4u16..200]) {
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

/// A story of version 5 with the first global, the code of the start, and a routine at `ROUTINE` if
/// the start is short enough.
fn small(first_global: u16, start: &[u8], routine: &[u8]) -> Vec<u8> {
    let mut story = vec![0; ROUTINE.max(START + start.len())];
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

/// The record of a call tells whether the stack was full, which shows in a fault within the call.
#[test]
fn a_call_with_a_full_stack() {
    let [high, low] = PACKED;
    // push 7; call_1n
    let start = forever(vec![0xe8, 0x7f, 7, 0x8f, high, low]);
    // inc g02; jz g02 ?~rtrue; pull g03
    let routine = [0, 0x95, 18, 0xa0, 18, 0x41, 0xe9, 0x7f, 19];
    let mut bytes = small(0, &start, &routine);
    // The global is 0 in the call that comes when there are as many words as there can be.
    bytes[0x44..0x46].copy_from_slice(&1u16.to_be_bytes());
    let stop = to_the_end(&bytes);
    assert!(matches!(stop, Stop::Fault(f) if f.kind == FaultKind::StackEmpty));
}

/// Attributes that no object has, in what is known when the code is made and in what is not.
#[test]
fn attributes_out_of_range() {
    // set_attr 1 50; inc g02; set_attr 1 g02; test_attr 1 50 ?~next; inc g01; jump back
    let start = forever(vec![
        0x0b, 1, 50, 0x95, 18, 0x2b, 1, 18, 0x0a, 1, 50, 0x44, 0x95, 17,
    ]);
    in_steps(&small(0, &start, &[]), 500);
    let start = forever(vec![0x95, 18, 0x2b, 1, 18]);
    in_steps(&small(0, &start, &[]), 500);
}

/// Nobody hears the text, but a table of characters that goes on after the end of the story is a fault.
#[test]
fn characters_without_a_table() {
    // inc g02; print_char g02; jump back
    let start = forever(vec![0x95, 18, 0xe5, 0xbf, 18]);
    let mut bytes = small(0, &start, &[]);
    // The table is the last byte.
    let last = bytes.len() - 1;
    bytes[last] = 97;
    bytes[0x36..0x38].copy_from_slice(&0x300u16.to_be_bytes());
    bytes[0x300..0x302].copy_from_slice(&3u16.to_be_bytes());
    bytes[0x306..0x308].copy_from_slice(&(last as u16).to_be_bytes());
    let (stop, _) = in_steps(&bytes, 50);
    assert!(matches!(stop, Stop::Fault(_)), "{stop:?}");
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
    // call_1n of a routine that only returns, which is after this one.
    let short = [0x8f, high, low + 2];
    for routine in [
        [&[0][..], &call].concat(),
        [&[0][..], &short, &call, &[0, 0, 0xb0]].concat(),
        [&[1, 0x95, 16], &call[..]].concat(),
        // With a value on the stack of each.
        [&[0, 0xe8, 0x7f, 7], &call[..]].concat(),
    ] {
        let stop = to_the_end(&small(0, &call, &routine));
        assert!(matches!(stop, Stop::Fault(f) if f.kind == FaultKind::StackFull));
    }
}

/// A jump back over all that is before it.
fn forever(mut code: Vec<u8>) -> Vec<u8> {
    let offset = -(code.len() as i16) - 1;
    code.push(0x8c);
    code.extend(offset.to_be_bytes());
    code
}

/// Run a story one instruction at a time, so that code is made for each as soon as it is hot, and then
/// at once. Returns the last stop and the bytes of machine code.
fn in_steps(bytes: &[u8], steps: u64) -> (Stop, usize) {
    let mut pair = Pair::new(bytes, 1, 1).unwrap();
    for _ in 0..steps {
        let stop = pair.run(1);
        pair.same();
        if stop != Stop::Budget {
            return (stop, pair.program.machine_code());
        }
    }
    let stop = pair.run(1000);
    pair.same();
    (stop, pair.program.machine_code())
}

/// A routine that calls another one in all ways, in a loop. The other one does all that can end a call
/// or stop within it.
#[test]
fn calls_of_short_routines() {
    let place = ROUTINE + 0x40;
    let [high, low] = ((place / 4) as u16).to_be_bytes();
    let calls = [
        // A routine with three locals: call l1 5 -> sp; call l2 l1 -> l3; call -> g02; call sp 1
        &[3, 0xe0, 0x27, high, low, 1, 5, 0][..],
        &[0xe0, 0x2b, high, low, 2, 1, 3, 0x88, high, low, 18],
        &[0xf9, 0x27, high, low, 0, 1],
        // inc l1; add l3 l1 -> l2; jump to the first call
        &[0x95, 1, 0x74, 3, 1, 2, 0x8c, 0xff, 0xe1],
    ];
    let called: [&[u8]; 12] = [
        // jz l1 ?rtrue; ret l2
        &[2, 0xa0, 1, 0xc1, 0xab, 2],
        // inc_chk l1 3 ?rfalse; ret l1
        &[1, 0x05, 1, 3, 0xc0, 0xab, 1],
        // push l1; ret_popped
        &[2, 0xe8, 0xbf, 1, 0xb8],
        // check_arg_count 2 ?~rfalse; ret l2
        &[3, 0xff, 0x7f, 2, 0x40, 0xab, 2],
        // dec_chk l2 0 ?rtrue; inc l1; jump to the start
        &[2, 0x04, 2, 0, 0xc1, 0x95, 1, 0x8c, 0xff, 0xf9],
        // sub l1 20 -> l1; mod 100 l1 -> sp; ret_popped
        &[1, 0x55, 1, 20, 1, 0x38, 100, 1, 0, 0xb8],
        // jz l1 ?rtrue; dec l1; call itself l1; ret l1
        &[1, 0xa0, 1, 0xc1, 0x96, 1, 0xda, 0x2f, high, low, 1, 0xab, 1],
        // jg l1 9 ?~rtrue; pull g01; rtrue
        &[1, 0x43, 1, 9, 0x41, 0xe9, 0x7f, 17, 0xb0],
        // push l1; push 3; rtrue
        &[1, 0xe8, 0xbf, 1, 0xe8, 0x7f, 3, 0xb0],
        // store g02 l1; storew 0x40 l2 l1; inc g02; ret g02
        &[2, 0x2d, 18, 1, 0xe1, 0x6b, 0x40, 2, 1, 0x95, 18, 0xab, 18],
        // print "" and a new line, and return; print_char l1; new_line; print_num l1; ret l1
        &[
            1, 0xa0, 1, 0x45, 0xb3, 0x94, 0xa5, 0xe5, 0xbf, 1, 0xbb, 0xe6, 0xbf, 1, 0xab, 1,
        ],
        // print_obj l1; get_parent l1 -> sp; test_attr l1 3 ?rtrue; ret_popped
        &[1, 0xaa, 1, 0xa3, 1, 0, 0x4a, 1, 3, 0xc1, 0xb8],
    ];
    let [first, second] = PACKED;
    for (number, routine) in called.iter().enumerate() {
        let mut code = calls.concat();
        code.resize(place - ROUTINE, 0);
        code.extend(*routine);
        // call_1n
        let bytes = small(0, &[0x8f, first, second], &code);
        for seed in [1, 2] {
            let mut pair = Pair::new(&bytes, 1, seed).unwrap();
            for budget in (1..100).chain([3000]).cycle().take(300) {
                let stop = pair.run(budget);
                pair.same();
                if stop != Stop::Budget {
                    assert!(matches!(stop, Stop::Fault(_)), "routine {number}: {stop:?}");
                    break;
                }
            }
            assert!(pair.program.machine_code() > 0);
        }
    }
}

/// Whatever the ways between instructions are, the code for twice as many is about twice as long.
#[test]
fn code_is_as_long_as_the_story() {
    let shapes: [(&str, &[u8]); 6] = [
        ("jz g00 to the next", &[0xa0, 0x10, 0xc2]),
        ("get_child 0 -> g00 to the next", &[0x92, 0, 0x10, 0xc2]),
        ("jz g00 over an inc", &[0xa0, 0x10, 0xc4, 0x95, 0x11]),
        ("call_1n g00", &[0xaf, 0x10]),
        ("call_1s g00 -> g01", &[0xa8, 0x10, 0x11]),
        ("inc g01", &[0x95, 0x11]),
    ];
    for (name, shape) in shapes {
        let size = |n: usize| {
            let bytes = small(0, &forever(shape.repeat(n)), &[]);
            let (stop, size) = in_steps(&bytes, 4 * n as u64 + 10);
            assert_eq!(stop, Stop::Budget);
            size
        };
        let [a, b, c] = [4, 8, 16].map(size);
        assert!(c - b < 3 * (b - a), "{name}: {a}, {b}, {c}");
    }
}

/// Values that wait on the stack are not written again at each way out.
#[test]
fn code_for_many_values_is_as_long_as_the_story() {
    let size = |n: usize| {
        let (stop, size) = in_steps(&small(0, &play::many_values(n), &[]), 8 * n as u64);
        assert_eq!(stop, Stop::Budget);
        size
    };
    let [a, b, c] = [50, 100, 200].map(size);
    assert!(c - b < 3 * (b - a), "{a}, {b}, {c}");
}

/// Writes that begin in the header and go on beyond dynamic memory, wherever that ends.
#[test]
fn writes_at_the_end_of_dynamic_memory() {
    for end in [0x3e, 0x3f, 0x40, 0x41, 0x42, 0x80, 0xff, 0x100, 0x101] {
        // storew sp 0 0x55, storeb sp 0 0x55
        for write in [0xe1, 0xe2] {
            for first in [0, 1] {
                // push first; load sp -> sp; the write; inc sp; inc sp; jump to the load
                let body = [0x9e, 0, 0, write, 0x97, 0, 0, 0x55, 0x95, 0, 0x95, 0];
                let start = [vec![0xe8, 0x7f, first], forever(body.to_vec())].concat();
                let mut bytes = small(0, &start, &[]);
                bytes[0x0e..0x10].copy_from_slice(&(end as u16).to_be_bytes());
                let (stop, _) = in_steps(&bytes, 50);
                assert!(matches!(stop, Stop::Fault(f) if f.kind == FaultKind::Write));
            }
        }
    }
}

/// `not` takes operands from the stack that it does not use.
#[test]
fn operands_without_a_use() {
    // push 7; not 5 sp -> sp; jump back
    let start = forever(vec![0xe8, 0x7f, 7, 0xf8, 0x6f, 5, 0, 0]);
    assert_eq!(in_steps(&small(0, &start, &[]), 20).0, Stop::Budget);
    // not 5 sp -> g01; jump back
    let start = [
        [0xe8, 0x7f, 7].repeat(9),
        forever(vec![0xf8, 0x6f, 5, 0, 17]),
    ];
    let (stop, _) = in_steps(&small(0, &start.concat(), &[]), 100);
    assert!(matches!(stop, Stop::Fault(f) if f.kind == FaultKind::StackEmpty));
}

/// All memory is static, and the header is code that is hot.
#[test]
fn an_unknown_routine_and_code_at_address_0() {
    let mut bytes = vec![0; 0x200];
    let mut put = |at: usize, code: &[u8]| bytes[at..at + code.len()].copy_from_slice(code);
    // Version 3, which is also jg 1 0 ?0x100
    put(0, &[3, 1, 0, 0x80, 0xfd]);
    put(6, &[0, 0xf0]);
    // push 0; jump 0
    put(0xf0, &[0xe8, 0x7f, 0, 0x8c, 0xff, 0x0c]);
    // inc sp; load sp -> sp; and sp 0x40 -> sp; call sp -> sp; pop; jump 0
    put(0x100, &[0x95, 0, 0x9e, 0, 0, 0x49, 0, 0x40, 0]);
    put(0x109, &[0xe0, 0xbf, 0, 0, 0xb9, 0x8c, 0xfe, 0xf1]);
    // The routine with the packed address 0x40 would have 16 locals.
    put(0x80, &[16]);
    let (stop, _) = in_steps(&bytes, 50);
    assert!(matches!(stop, Stop::Fault(f) if f.kind == FaultKind::NoRoutine && f.pc == 0x109));
}

/// The default of property 0 would be before the table.
#[test]
fn property_0_of_a_table_at_the_start() {
    // inc g02; div g02 100 -> g01; get_prop g01 0 -> g00; jump back
    let start = forever(vec![0x95, 18, 0x57, 18, 100, 17, 0x51, 17, 0, 16]);
    for objects in 0..3 {
        let mut bytes = small(0, &start, &[]);
        bytes[0x0b] = objects;
        // Object 1 has a table without properties.
        let table = usize::from(objects) + 126 + 12;
        bytes[table..table + 2].copy_from_slice(&0x200u16.to_be_bytes());
        let read = matches!(in_steps(&bytes, 50).0, Stop::Fault(f) if f.kind == FaultKind::Read);
        assert_eq!(read, objects < 2);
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
        let kinds = [(1, true, 1), (100, true, 2), (1, false, 2), (100, false, 1)];
        for (after, settled, seed) in kinds {
            let mut pair = Pair::new(&bytes, after, seed).unwrap();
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
