//! Published stories of `tests/stories.toml`, which pyfixturecache keeps, against `txd`.
mod common;
use dezorkify::{
    Config, Ground, Input, Machine, Observer, Program, Stop, Story, audit, disassemble,
};
use std::{collections::BTreeSet, path::PathBuf, process::Command};

const MANIFEST: &str = "tests/stories.toml";

fn cached(id: &str) -> PathBuf {
    let run = Command::new("fixturecache")
        .args(["path", MANIFEST, id])
        .output()
        .expect("fixturecache is required");
    let path = String::from_utf8(run.stdout).unwrap();
    assert!(run.status.success(), "run fixturecache fetch {MANIFEST}");
    path.trim().into()
}

fn ids() -> Vec<String> {
    let manifest = std::fs::read_to_string(MANIFEST).unwrap();
    let id = |l: &str| Some(l.strip_prefix("[fixtures.")?.strip_suffix(']')?.to_owned());
    manifest.lines().filter_map(id).collect()
}

#[test]
#[ignore = "needs fixturecache fetch tests/stories.toml"]
fn stories_agree_with_txd() {
    let mut failed = Vec::new();
    for id in ids() {
        let (count, absent) = common::compare(&cached(&id));
        println!("{id}: {count} agree, {} not listed", absent.len());
        if !absent.is_empty() {
            let some = &absent[..absent.len().min(20)];
            failed.push(format!("{id}: {} of {count}: {some:x?}", absent.len()));
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

/// The routines that a run calls.
#[derive(Default)]
struct Calls(BTreeSet<u32>);

impl Observer for Calls {
    const FLOW: bool = true;
    fn call(&mut self, _: u32, routine: u32, _: &[u16]) {
        self.0.insert(routine);
    }
}

#[test]
#[ignore = "needs fixturecache fetch tests/stories.toml"]
fn routines_that_run_are_listed() {
    for id in ids() {
        let open = || common::open(&cached(&id));
        let found = disassemble(&open(), &[], true);
        let listed: BTreeSet<u32> = found.routines.iter().filter_map(|r| r.address).collect();
        let mut machine = Machine::new(Program::new(open()), Config::default());
        let mut calls = Calls::default();
        for line in ["look", "wait", "inventory", "take all", "north", "yes"].repeat(4) {
            let input = match machine.run(&mut calls, 1 << 26) {
                Stop::Line { .. } => Input::Line(line.into()),
                Stop::Key { .. } => Input::Key(13),
                _ => break,
            };
            machine.give(&input).unwrap();
        }
        assert!(!calls.0.is_empty(), "{id}");
        let absent: Vec<_> = calls.0.difference(&listed).collect();
        assert!(absent.is_empty(), "{id}: {absent:x?}");
    }
}

#[test]
#[ignore = "needs fixturecache fetch tests/stories.toml"]
fn reached_code_of_stories_has_no_conflict() {
    for id in ids() {
        let story: Story = common::open(&cached(&id));
        let found = audit(&story);
        assert_eq!(found.bytes.values().sum::<u32>(), story.layout().length);
        let mut reached = found
            .conflicts
            .iter()
            .filter(|c| c.ground == Ground::Reached);
        assert_eq!(reached.next(), None, "{id}");
    }
}
