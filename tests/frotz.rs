//! Random commands of words that each story knows, played here and by `dfrotz`.
#[path = "common/play.rs"]
mod play;
use dezorkify::{Input, Machine, Observer, Operand, Stop, Story};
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

fn commands(story: &Story, rng: &mut StdRng) -> impl FnMut() -> String + use<> {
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

/// The value of an operand of the next instruction.
fn value(m: &Machine, operand: Operand) -> u16 {
    let frame = m.frames().pop().unwrap();
    match operand {
        Operand::Variable(0) => *frame.stack.last().unwrap(),
        Operand::Variable(v @ 1..16) => frame.locals[usize::from(v) - 1],
        Operand::Variable(v) => m.global(v),
        constant => constant.constant().unwrap(),
    }
}

/// Stops before each change of the text style.
struct Styles<'a>(&'a Story);
impl Observer for Styles<'_> {
    const STEPS: bool = true;
    fn step(&mut self, _: &Machine, pc: u32) -> bool {
        let insn = self.0.decode(pc);
        !insn.is_ok_and(|i| i.op.name() == "set_text_style")
    }
}

/// Run to the next stop. `dfrotz` does not print bold and italic text, so it is left out.
fn plain(m: &mut Machine, story: &Story, style: &mut u16) -> (Stop, String) {
    let mut text = String::new();
    loop {
        let stop = m.run(&mut Styles(story), BUDGET);
        let more = m.take_output().text;
        if *style & 6 == 0 {
            text += &more;
        }
        if stop != Stop::Observer {
            return (stop, text);
        }
        text.push('\n');
        let insn = story.decode(m.pc()).unwrap();
        *style = match value(m, insn.operands()[0]) {
            0 => 0,
            more => *style | more,
        };
    }
}

/// The letters that the story takes. `dfrotz` writes more than fit in the buffer.
fn room(m: &Machine, story: &Story) -> usize {
    let insn = story.decode(m.pc()).unwrap();
    let buffer = value(m, insn.operands()[0]);
    usize::from(m.memory()[usize::from(buffer)]) - 1
}

/// Play and return the inputs and the text, which is a list of what each run printed.
fn session(path: &Path, seed: u32) -> (Vec<String>, Vec<String>, Stop) {
    let bytes = std::fs::read(path).unwrap();
    let story = Story::new(bytes.clone()).unwrap();
    let mut command = commands(&story, &mut StdRng::seed_from_u64(seed.into()));
    let mut m = Machine::new(program(bytes), seeded(seed));
    let (mut inputs, mut texts, mut style) = (Vec::new(), Vec::new(), 0);
    loop {
        let (stop, text) = plain(&mut m, &story, &mut style);
        texts.push(text);
        let input = match stop {
            _ if inputs.len() == TURNS => return (inputs, texts, stop),
            Stop::Line { .. } => {
                let mut line = command();
                line.truncate(room(&m, &story));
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
