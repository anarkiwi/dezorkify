//! Reference programs, and what `txd` lists, for comparison with the decoder.
#![allow(dead_code)]
use dezorkify::{Insn, Operand, Story, Target};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    process::Command,
};

pub const VERSIONS: std::ops::RangeInclusive<u8> = 3..=8;

/// Compile the fixture for a version into a directory of its own.
pub fn fixture(version: u8) -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(format!("all.z{version}"));
    let run = Command::new("inform6")
        .args(["-w", &format!("-v{version}"), "tests/fixtures/all.inf"])
        .arg(&path)
        .output()
        .expect("inform6 is required");
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stdout)
    );
    (dir, path)
}

pub fn open(path: &Path) -> Story {
    Story::new(std::fs::read(path).unwrap()).unwrap()
}

/// Run the command line and return its JSON.
pub fn json(command: &str, path: &Path, options: &[&str]) -> Value {
    let run = Command::new(env!("CARGO_BIN_EXE_dezorkify"))
        .arg(command)
        .arg(path)
        .arg("--json")
        .args(options)
        .output()
        .unwrap();
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    serde_json::from_slice(&run.stdout).unwrap()
}

/// The addresses of all listed instructions, by the basis of their routine.
pub fn addresses(report: &Value, basis: Option<&str>) -> BTreeSet<u32> {
    let routines = report["routines"].as_array().unwrap().iter();
    routines
        .filter(|r| basis.is_none_or(|b| r["basis"] == b))
        .flat_map(|r| r["code"].as_array().unwrap())
        .map(|i| i["pc"].as_u64().unwrap() as u32)
        .collect()
}

/// An instruction that `txd` lists.
#[derive(Debug)]
pub struct Listed {
    /// The length, unless it has inline text.
    pub size: Option<u32>,
    pub words: Vec<String>,
}

/// What `txd` lists, by address.
pub fn txd(path: &Path) -> BTreeMap<u32, Listed> {
    let run = Command::new("txd")
        .args(["-a", "-d", "-g", "-n", "-w", "0"])
        .arg(path)
        .output()
        .expect("txd is required");
    assert!(run.status.success());
    let text: String = run.stdout.iter().map(|&b| char::from(b)).collect();
    let mut found = BTreeMap::new();
    let mut open: Option<(u32, Option<u32>)> = None;
    for line in text.lines() {
        let mut rest = line;
        if let Some((head, tail)) = line.split_once(":  ")
            && let Ok(pc) = u32::from_str_radix(head.trim(), 16)
            && !tail.starts_with(' ')
        {
            let bytes = tail
                .split(' ')
                .take_while(|w| w.len() == 2 && u8::from_str_radix(w, 16).is_ok())
                .count();
            rest = tail.get(3 * bytes..).unwrap_or("").trim_start();
            let inline = rest.starts_with("...");
            rest = rest.trim_start_matches("...");
            open = Some((pc, (!inline).then_some(bytes as u32)));
        }
        if rest.trim().is_empty() {
            continue;
        }
        if let Some((pc, size)) = open.take() {
            let words = words(rest);
            found.insert(pc, Listed { size, words });
        }
    }
    found
}

/// Split at spaces outside quotes.
fn words(text: &str) -> Vec<String> {
    let mut quoted = false;
    text.trim()
        .split(|c: char| {
            quoted ^= c == '"';
            c == ' ' && !quoted
        })
        .filter(|w| !w.is_empty())
        .map(str::to_owned)
        .collect()
}

fn variable(n: u8) -> String {
    match n {
        0 => "sp".into(),
        1..=15 => format!("local{}", n - 1),
        _ => format!("g{:02x}", n - 16),
    }
}

/// How an instruction differs from what `txd` lists. A constant that `txd` replaces by a name, a
/// character or a string is not compared. Its bytes are, through the length.
pub fn difference(i: &Insn, listed: &Listed) -> Option<String> {
    let differ = |what: &str| Some(format!("{:x}: {what}: {i:?} is not {listed:?}", i.pc));
    if listed.size.is_some_and(|n| n != i.next - i.pc) {
        return differ("length");
    }
    let name = match i.op.name() {
        "aread" | "sread" => "read",
        name => name,
    };
    let theirs = match listed.words[0].as_str() {
        "aread" | "sread" => "read",
        name => name,
    };
    if name != theirs {
        return differ("name");
    }
    if i.text.is_some() != listed.size.is_none() {
        return differ("text");
    }
    if i.text.is_some() {
        return None;
    }
    let mut rest = &listed.words[1..];
    if let Some(b) = i.branch {
        let to = match b.to {
            Target::Return(true) => "rtrue".into(),
            Target::Return(false) => "rfalse".into(),
            Target::Address(a) => format!("{a:x}"),
        };
        let shown = format!("{}{to}", if b.when { "" } else { "~" });
        let (last, before) = rest.split_last()?;
        if *last != shown {
            return differ("branch");
        }
        rest = before;
    }
    let arrow = rest.iter().position(|w| w == "->");
    match (i.store, arrow) {
        (Some(v), Some(at)) if rest[at + 1..] == [variable(v)] => rest = &rest[..at],
        (None, None) => {}
        _ => return differ("store"),
    }
    for (operand, word) in i.operands().iter().zip(rest) {
        let word = word.trim_matches(['[', ']']);
        let same = match operand {
            Operand::Variable(v) => word == variable(*v),
            Operand::Small(n) if word.starts_with('#') => word == format!("#{n:02x}"),
            Operand::Large(n) if word.starts_with('#') => word == format!("#{n:04x}"),
            _ => true,
        };
        if !same {
            return differ("operand");
        }
    }
    None
}

/// The instructions of `txd` that no path leads to: they follow the end of a path or other such
/// instructions, or only such instructions lead to them.
fn unreachable(
    story: &Story,
    listed: &BTreeMap<u32, Listed>,
    ours: &BTreeSet<u32>,
) -> BTreeSet<u32> {
    let insn = |&pc: &u32| story.decode(pc).unwrap();
    let live: BTreeSet<u32> = ours
        .iter()
        .map(insn)
        .flat_map(|i| {
            i.successors()
                .chain(i.routine_address(story.layout()))
                .collect::<Vec<_>>()
        })
        .collect();
    let ends = ours
        .iter()
        .map(insn)
        .filter(|i| i.successors().all(|to| to != i.next));
    let mut paths: Vec<u32> = ends.map(|i| i.next).collect();
    let mut dead = BTreeSet::new();
    while let Some(pc) = paths.pop() {
        let absent = listed.contains_key(&pc) && !ours.contains(&pc) && !live.contains(&pc);
        if absent && dead.insert(pc) {
            let i = insn(&pc);
            paths.extend(i.successors().chain([i.next]));
        }
    }
    dead
}

/// Compare every instruction that `txd` lists, and return those that the disassembler lacks
/// although a path can lead to them.
pub fn compare(path: &Path) -> (usize, Vec<u32>) {
    let story = open(path);
    let report = json("disasm", path, &[]);
    let ours = addresses(&report, None);
    let theirs = txd(path);
    assert!(theirs.len() > 100, "txd listed {}", theirs.len());
    let wrong: Vec<String> = theirs
        .iter()
        .filter_map(|(&pc, listed)| match story.decode(pc) {
            Ok(i) => difference(&i, listed),
            Err(e) => Some(format!("{pc:x}: {e}")),
        })
        .collect();
    assert!(
        wrong.is_empty(),
        "{} of {} differ:\n{}",
        wrong.len(),
        theirs.len(),
        wrong[..wrong.len().min(20)].join("\n")
    );
    let dead = unreachable(&story, &theirs, &ours);
    let absent = theirs
        .keys()
        .filter(|pc| !ours.contains(pc) && !dead.contains(pc))
        .copied()
        .collect();
    (theirs.len(), absent)
}
