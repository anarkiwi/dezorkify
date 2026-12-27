//! P-code in step with the machine: the same calls, locals, stack and writes, in order.
#[path = "common/make.rs"]
mod make;
#[path = "common/play.rs"]
mod play;
#[path = "common/shadow.rs"]
mod shadow;
use dezorkify::{Input, Machine, Program, Stop, Story};
use make::{CALLED, EDGES, GLOBALS, SINGLE, TABLES, Way, called, forms, random_story, single};
use play::{cached, compile, seeded};
use rand::{Rng, SeedableRng, rngs::StdRng};
use rayon::prelude::*;
use shadow::{Lost, Module, Shadow, State};

const LINES: [&str; 8] = ["ball foo ball", "c", "r", "n", "m", "f", "z", "look"];

fn open(bytes: &[u8]) -> Story {
    Story::new(bytes.to_vec()).unwrap()
}

/// Run a story and its p-code with random budgets, inputs, returns to old states and changes of
/// memory. Returns how many instructions agreed.
fn agree(bytes: &[u8], seed: u64, steps: u64, lines: &[&str]) -> u64 {
    let story = open(bytes);
    let mut roots = Vec::new();
    loop {
        let module = Module::new(&story, &roots, false);
        match agree_with(&module, &story, seed, steps, lines) {
            Ok(agreed) => return agreed,
            // Only a value names this routine.
            Err(routine) => roots.push(routine),
        }
    }
}

fn agree_with(
    module: &Module,
    story: &Story,
    seed: u64,
    steps: u64,
    lines: &[&str],
) -> Result<u64, u32> {
    let mut rng = StdRng::seed_from_u64(seed);
    let program = Program::interpreted(open(story.bytes()));
    let mut machine = Machine::new(program, seeded(seed as u32));
    let mut shadow = Shadow::new(module, story, &machine);
    shadow.state.printed = None;
    let mut old: Vec<(_, State)> = vec![(machine.snapshot(), shadow.state.clone())];
    let mut returns = 0;
    while machine.steps() < steps && returns < 1000 {
        let stop = shadow.run(&mut machine, rng.random_range(1..400));
        let input = match (shadow.lost, stop) {
            (Some(Lost::Routine(address)), _) => return Err(address),
            (None, Stop::Line { timer: Some(_), .. } | Stop::Key { timer: Some(_) })
                if rng.random_range(0..2) == 0 =>
            {
                Input::Timeout
            }
            (None, Stop::Line { room, .. }) => {
                let line = lines[rng.random_range(0..lines.len())];
                Input::Line(line.chars().take(room.into()).collect())
            }
            (None, Stop::Key { .. }) => Input::Key(rng.random_range(b' '..127)),
            (None, Stop::Budget) if shadow.depth() < 200 && rng.random_range(0..32) > 0 => {
                if rng.random_range(0..8) == 0 && old.len() < 32 {
                    old.push((machine.snapshot(), shadow.state.clone()));
                }
                continue;
            }
            _ => {
                let (snapshot, state) = &old[rng.random_range(0..old.len())];
                machine.restore(snapshot).unwrap();
                (shadow.state, shadow.lost) = (state.clone(), None);
                let end = snapshot.memory().len();
                let (at, value) = (rng.random_range(0x40..end), rng.random_range(0..32));
                machine.poke(at as u32, &[value]).unwrap();
                shadow.state.memory[at] = value;
                returns += 1;
                continue;
            }
        };
        machine.give(&input).unwrap();
    }
    Ok(shadow.agreed)
}

/// Run a story of one instruction with operands in its globals. Returns how often the
/// instruction broke no rule.
fn try_single(module: &Module, story: &Story, at: usize, values: &[[u16; 4]]) -> usize {
    let mut machine = Machine::new(Program::interpreted(open(story.bytes())), seeded(1));
    let mut shadow = Shadow::new(module, story, &machine);
    let (start, state) = (machine.snapshot(), shadow.state.clone());
    let mut good = 0;
    for operands in values {
        machine.restore(&start).unwrap();
        machine.take_output();
        (shadow.state, shadow.lost) = (state.clone(), None);
        let bytes: Vec<u8> = operands.iter().flat_map(|v| v.to_be_bytes()).collect();
        machine.poke(GLOBALS as u32, &bytes).unwrap();
        shadow.state.memory[GLOBALS..GLOBALS + 8].copy_from_slice(&bytes);
        let mut late = 0;
        let stop = loop {
            let stop = shadow.run(&mut machine, 100);
            let input = match stop {
                Stop::Line { timer: Some(_), .. } | Stop::Key { timer: Some(_) } if late < 2 => {
                    late += 1;
                    Input::Timeout
                }
                Stop::Line { room, .. } => Input::Line("take".chars().take(room.into()).collect()),
                Stop::Key { .. } => Input::Key(b'x'),
                _ => break stop,
            };
            machine.give(&input).unwrap();
        };
        if let Some(printed) = &shadow.state.printed
            && stop == Stop::Quit
        {
            assert_eq!(
                *printed,
                machine.take_output().text,
                "{at:x}: {operands:x?}"
            );
        }
        good += usize::from(!matches!(stop, Stop::Fault(f) if f.pc as usize == at));
    }
    good
}

/// Each instruction of each version with operands from all places and all places for its result.
#[test]
fn single_instructions_agree() {
    let all: Vec<_> = (3..=8)
        .flat_map(|v| forms(v).into_iter().map(move |f| (v, f)))
        .collect();
    all.into_par_iter().for_each(|(version, form)| {
        let mut rng = StdRng::seed_from_u64(version.into());
        let mut edges = EDGES.to_vec();
        // A routine, an object, a property and a table.
        edges.extend([called(version), 5, 24, TABLES as u16, TABLES as u16 + 1, 10]);
        let mut choose = || edges[rng.random_range(0..edges.len())];
        let others = if *form.counts().end() > 1 {
            &EDGES[..]
        } else {
            &[0]
        };
        let pairs = EDGES
            .iter()
            .flat_map(|&a| others.iter().map(move |&b| [a, b]));
        let mut values: Vec<[u16; 4]> = pairs.map(|[a, b]| [a, b, choose(), choose()]).collect();
        values.extend((0..64).map(|_| [(); 4].map(|()| choose())));
        let mut good = 0;
        let mut attempt = |way, turn: usize, values: &[[u16; 4]]| {
            let count = form.counts().cycle().nth(turn % 8).unwrap();
            let store = [20, 0, 5][turn % 3];
            let (bytes, at) = single(version, form, count, way, store, turn.is_multiple_of(2));
            let story = open(&bytes);
            let module = Module::new(&story, &[SINGLE as u32, CALLED as u32], false);
            good += try_single(&module, &story, at, values);
        };
        for turn in 0..3 {
            attempt(Way::Locals, turn, &values);
            attempt(Way::Stack, turn + 3, &values);
        }
        for (turn, &constants) in values.iter().step_by(3).enumerate() {
            attempt(Way::Constants(constants), turn, &[[0; 4]]);
        }
        assert!(good > 0, "{} of version {version} always faults", form.name);
    });
}

/// A path with nothing on the stack leads to an instruction that names its top.
#[test]
fn a_named_top_has_a_place() {
    let form = forms(5)[0];
    let (mut bytes, _) = single(5, form, 2, Way::Locals, 0, true);
    // jz l1 ?load; push 17; load sp -> g05; rtrue
    let code = [0xa0, 1, 0xc5, 0xe8, 0x7f, 17, 0x9e, 0, 21, 0xb0];
    let start = SINGLE + 1;
    bytes[start..start + code.len()].copy_from_slice(&code);
    let story = open(&bytes);
    let module = Module::new(&story, &[SINGLE as u32], false);
    assert_eq!(try_single(&module, &story, start + 6, &[[1; 4]]), 1);
}

#[test]
fn random_stories_agree() {
    let cases = (0..600u64).into_par_iter();
    let agreed: u64 = cases
        .map(|seed| {
            let version = 3 + (seed % 6) as u8;
            agree(&random_story(version, seed), seed, 20_000, &LINES)
        })
        .sum();
    assert!(agreed > 1_000_000, "{agreed}");
}

#[test]
fn fixtures_agree() {
    let play = (3..=8).map(|v| compile("play", v));
    let keys = [5, 6, 8].map(|v| compile("keys", v));
    for (seed, bytes) in (0..).zip(play.chain(keys)) {
        assert!(agree(&bytes, seed, 200_000, &LINES) > 100_000);
    }
}

#[test]
#[ignore = "needs fixturecache fetch tests/stories.toml"]
fn published_stories_agree() {
    let manifest = std::fs::read_to_string("tests/stories.toml").unwrap();
    let ids = manifest.lines();
    let ids = ids.filter_map(|l| l.strip_prefix("[fixtures.")?.strip_suffix(']'));
    let words = [
        "look",
        "inventory",
        "take all",
        "north",
        "yes",
        "wait",
        "open door",
        "all",
        "undo",
    ];
    ids.collect::<Vec<_>>().into_par_iter().for_each(|id| {
        let story = open(&std::fs::read(cached(id)).unwrap());
        let module = Module::new(&story, &[], true);
        let agreed = agree_with(&module, &story, 1, 1_500_000, &words).unwrap();
        println!("{id}: {:?} routines, {agreed} instructions", module.count());
        assert!(agreed > 5_000, "{id}: {agreed}");
    });
}
