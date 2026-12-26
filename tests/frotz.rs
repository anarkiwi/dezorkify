//! Random commands of words that each story knows, played here and by `dfrotz`.
#[path = "common/play.rs"]
mod play;
use dezorkify::{Input, Machine, Stop, Story};
use play::{BUDGET, cached, dfrotz, program, seeded, squeeze};
use rand::{Rng, SeedableRng, rngs::StdRng, seq::IndexedRandom};
use rayon::prelude::*;
use std::path::Path;

const TURNS: usize = 150;
/// Words after which `dfrotz` asks for a file name or stops.
const REFUSED: [&str; 11] = [
    "save", "restor", "script", "unscri", "quit", "q", "record", "unreco", "comman", "restar",
    "transc",
];

fn commands(story: &Story, rng: &mut StdRng) -> impl FnMut() -> String {
    let words: Vec<String> = story
        .dictionary()
        .unwrap()
        .into_iter()
        .map(|w| w.text)
        .collect();
    let words: Vec<String> = words
        .into_iter()
        .filter(|w| w.len() > 1 && w.bytes().all(|b| b.is_ascii_lowercase()))
        .filter(|w| !REFUSED.iter().any(|r| w.starts_with(r)))
        .collect();
    let usual = [
        "look",
        "inventory",
        "wait",
        "n",
        "s",
        "e",
        "w",
        "ne",
        "sw",
        "u",
        "d",
        "take all",
    ];
    let mut rng = StdRng::from_rng(rng);
    move || {
        if rng.random_bool(0.4) {
            return (*usual.choose(&mut rng).unwrap()).into();
        }
        let n = rng.random_range(1..=4);
        let chosen: Vec<_> = (0..n)
            .map(|_| words.choose(&mut rng).unwrap().as_str())
            .collect();
        chosen.join(" ")
    }
}

/// Play and return the inputs and the text, which is a list of what each run printed.
fn session(path: &Path, seed: u32) -> (Vec<String>, Vec<String>, Stop) {
    let bytes = std::fs::read(path).unwrap();
    let story = Story::new(bytes.clone()).unwrap();
    let mut command = commands(&story, &mut StdRng::seed_from_u64(seed.into()));
    let mut m = Machine::new(program(bytes), seeded(seed));
    let (mut inputs, mut texts) = (Vec::new(), Vec::new());
    loop {
        let stop = m.run(&mut (), BUDGET);
        texts.push(m.take_output().text);
        let input = match stop {
            _ if inputs.len() == TURNS => return (inputs, texts, stop),
            Stop::Line { .. } => {
                let line = command();
                inputs.push(line.clone());
                Input::Line(line)
            }
            Stop::Key { .. } => {
                inputs.push(String::new());
                Input::Key(13)
            }
            _ => return (inputs, texts, stop),
        };
        m.give(&input).unwrap();
    }
}

/// Everything printed here has to appear there, in the same order. In version 3 nothing else may.
#[test]
#[ignore = "needs fixturecache fetch tests/stories.toml"]
fn stories_play_as_in_dfrotz() {
    let stories = ["zork2", "trinity", "beyondzork", "sherlock"].map(|id| (id, cached(id)));
    let jobs: Vec<_> = stories
        .iter()
        .flat_map(|s| (1..=12).map(move |seed| (s, seed)))
        .collect();
    let wrong: Vec<String> = jobs
        .par_iter()
        .filter_map(|((id, path), seed)| {
            let (inputs, texts, stop) = session(path, *seed);
            if matches!(stop, Stop::Fault(_) | Stop::Budget) {
                return Some(format!("{id} seed {seed}: {stop:?} after {inputs:?}"));
            }
            let theirs = squeeze(&dfrotz(path, &inputs, *seed));
            let mut at = 0;
            for (n, text) in texts.iter().enumerate() {
                for line in text.lines().map(squeeze).filter(|l| !l.is_empty()) {
                    let rest = &theirs[at..];
                    let found = if *id == "zork2" {
                        rest.starts_with(&line).then_some(0)
                    } else {
                        rest.find(&line)
                    };
                    let Some(found) = found else {
                        let shown: String = rest.chars().take(120).collect();
                        let input = n.checked_sub(1).map(|n| &inputs[n]);
                        return Some(format!(
                            "{id} seed {seed} turn {n} {input:?}: {line:?} is not in {shown:?}"
                        ));
                    };
                    at += found + line.len();
                }
            }
            None
        })
        .collect();
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// `dfrotz` shows version 6 in another way, so only faults are looked for.
#[test]
#[ignore = "needs fixturecache fetch tests/stories.toml"]
fn version_6_runs_without_faults() {
    for id in ["arthur", "journey"] {
        for seed in 1..=4 {
            let (inputs, texts, stop) = session(&cached(id), seed);
            assert!(
                !matches!(stop, Stop::Fault(_) | Stop::Budget),
                "{id}: {stop:?}"
            );
            assert!(
                inputs.len() > 5 && texts.iter().any(|t| t.len() > 20),
                "{id}"
            );
        }
    }
}
