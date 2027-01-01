//! Check an independent input transcript against a saved exploration report.
use dezorkify::{Config, Input, Machine, Observer, Program, Stop, Story};
use indicatif::ProgressIterator;
use serde::Deserialize;
use std::{collections::BTreeSet, error::Error, fmt::Debug, fs};

#[derive(Default, Deserialize)]
struct Trace {
    pcs: BTreeSet<u32>,
    branches: BTreeSet<(u32, bool)>,
    edges: BTreeSet<(u32, u32)>,
}
impl Observer for Trace {
    const STEPS: bool = true;
    const FLOW: bool = true;
    fn step(&mut self, _: &Machine, pc: u32) -> bool {
        self.pcs.insert(pc);
        true
    }
    fn branch(&mut self, pc: u32, taken: bool) {
        self.branches.insert((pc, taken));
    }
    fn call(&mut self, pc: u32, target: u32, _: &[u16]) {
        self.edges.insert((pc, target));
    }
}
#[derive(Deserialize)]
struct Report {
    sha256: String,
    seed: u32,
    open_sites: BTreeSet<u32>,
    #[serde(flatten)]
    trace: Trace,
}
fn check<T: Ord + Debug>(name: &str, required: &BTreeSet<T>, found: &BTreeSet<T>) -> bool {
    let missing: Vec<_> = required.difference(found).collect();
    println!(
        "{name} {}/{} missing {missing:x?}",
        required.len() - missing.len(),
        required.len()
    );
    missing.is_empty()
}
fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let [story, report, inputs] = args.as_slice() else {
        return Err("expected STORY REPORT INPUTS".into());
    };
    let story = Story::new(fs::read(story)?)?;
    let report: Report = serde_json::from_slice(&fs::read(report)?)?;
    if report.sha256 != story.sha256() {
        return Err("story hash mismatch".into());
    }
    let mut m = Machine::new(
        Program::new(story),
        Config {
            seed: report.seed,
            text: false,
            ..Config::default()
        },
    );
    let mut required = Trace::default();
    let commands: Vec<Input> = fs::read_to_string(inputs)?
        .lines()
        .map(serde_json::from_str)
        .collect::<Result<_, _>>()?;
    if commands.is_empty() {
        return Err("empty input transcript".into());
    }
    let mut stop = m.run(&mut required, 1_000_000);
    for input in commands.iter().progress() {
        m.give(input)?;
        stop = m.run(&mut required, 1_000_000);
    }
    println!(
        "{} inputs, score {:?}, stop {stop:?}",
        commands.len(),
        m.score()
    );
    if matches!(stop, Stop::Budget | Stop::Fault(_)) {
        return Err("incomplete replay".into());
    }
    let found = &report.trace;
    let routines = |t: &Trace| t.edges.iter().map(|&(_, target)| target).collect();
    let indirect = |t: &Trace| {
        t.edges
            .iter()
            .copied()
            .filter(|(pc, _)| report.open_sites.contains(pc))
            .collect()
    };
    let complete = check("instructions", &required.pcs, &found.pcs)
        & check("branch outcomes", &required.branches, &found.branches)
        & check("call edges", &required.edges, &found.edges)
        & check("callees", &routines(&required), &routines(found))
        & check(
            "initially unresolved edges",
            &indirect(&required),
            &indirect(found),
        );
    if !complete {
        return Err("uncovered events".into());
    }
    Ok(())
}
