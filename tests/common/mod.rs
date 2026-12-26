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
    /// The bytes, unless it has inline text.
    pub bytes: Option<Vec<u8>>,
    pub words: Vec<String>,
}

/// What `txd` lists, by address. Every line with an address in a section of code has to be an
/// instruction.
pub fn txd(path: &Path) -> BTreeMap<u32, Listed> {
    let run = Command::new("txd")
        .args(["-a", "-d", "-g", "-n", "-w", "0"])
        .arg(path)
        .output()
        .expect("txd is required");
    assert!(run.status.success());
    let text: String = run.stdout.iter().map(|&b| char::from(b)).collect();
    let mut found = BTreeMap::new();
    let mut open: Option<(u32, Option<Vec<u8>>)> = None;
    let mut code = false;
    let strings: BTreeMap<String, &str> = text
        .lines()
        .filter_map(|line| {
            let (name, text) = line.split_once(": S")?.1.split_once(' ')?;
            Some((format!("s{name}"), text))
        })
        .collect();
    for line in text.lines() {
        if line.starts_with("[Start of") {
            code = line.starts_with("[Start of code");
        } else if line.starts_with("[End of") {
            code = line.starts_with("[End of data");
        }
        if !code {
            continue;
        }
        let mut rest = line;
        let address = line.split_once(": ").and_then(|(head, tail)| {
            let pc = u32::from_str_radix(head.trim(), 16).ok()?;
            Some((pc, tail.trim_start()))
        });
        if let Some((pc, tail)) = address {
            assert!(open.is_none(), "no instruction before {line:?}");
            let bytes: Vec<u8> = tail
                .split(' ')
                .map_while(|w| (w.len() == 2).then(|| u8::from_str_radix(w, 16).ok())?)
                .collect();
            assert!(!bytes.is_empty(), "no bytes in {line:?}");
            rest = tail.get(3 * bytes.len()..).unwrap_or("").trim_start();
            let inline = rest.starts_with("...");
            rest = rest.trim_start_matches("...");
            open = Some((pc, (!inline).then_some(bytes)));
        }
        if rest.trim().is_empty() {
            continue;
        }
        if let Some((pc, bytes)) = open.take() {
            let mut words = words(rest);
            if words[0] == "print_paddr"
                && let Some(text) = strings.get(&words[1])
            {
                words[1] = (*text).to_owned();
            }
            found.insert(pc, Listed { bytes, words });
        }
    }
    assert!(open.is_none(), "the last instruction has no name");
    found
}

/// Split at spaces outside quotes. A number that names a string or something else, `a or b`, is one
/// operand.
fn words(text: &str) -> Vec<String> {
    let text = match text.contains('"') {
        true => text.trim().to_owned(),
        false => text.trim().replace("' '", "'\u{a0}'"),
    };
    let mut quoted = false;
    let split = text.split(|c: char| {
        quoted ^= c == '"';
        c == ' ' && !quoted
    });
    let mut words: Vec<String> = Vec::new();
    let mut joined = false;
    for word in split.filter(|w| !w.is_empty()) {
        match word {
            "or" if !words.is_empty() => joined = true,
            _ if std::mem::take(&mut joined) => words.last_mut().unwrap().push_str(word),
            _ => words.push(word.to_owned()),
        }
    }
    words
}

fn variable(n: u8) -> String {
    match n {
        0 => "sp".into(),
        1..=15 => format!("local{}", n - 1),
        _ => format!("g{:02x}", n - 16),
    }
}

/// How `txd` shows a text: with marks for new lines and quotes, and é as its ZSCII code.
fn plain(text: &str) -> String {
    text.replace('\n', "^")
        .replace('"', "~")
        .replace('é', "\u{aa}")
}

/// How an instruction differs from what `txd` lists. A constant that `txd` replaces by a character,
/// a dictionary word or the name of an object is not compared, but its bytes are.
pub fn difference(story: &Story, i: &Insn, listed: &Listed) -> Option<String> {
    let differ = |what: &str| Some(format!("{:x}: {what}: {i:?} is not {listed:?}", i.pc));
    let layout = story.layout();
    let text = i.text.or(i.string_address(layout));
    let text = text.map(|at| plain(&story.text(at).unwrap().0));
    let name = |name: &str| match name {
        "aread" | "sread" => "read".to_owned(),
        name => name.to_owned(),
    };
    if name(i.op.name()) != name(&listed.words[0]) {
        return differ("name");
    }
    let mut rest = &listed.words[1..];
    let Some(bytes) = &listed.bytes else {
        let shown = [format!("\"{}\"", text.unwrap_or_default())];
        return if i.text.is_none() || rest != shown {
            differ("text")
        } else {
            None
        };
    };
    if i.text.is_some() || story.bytes()[i.pc as usize..i.next as usize] != **bytes {
        return differ("bytes");
    }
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
    if i.operands().len() != rest.len() {
        return differ("operand count");
    }
    let jump = i.successors().next().filter(|_| i.op.name() == "jump");
    let called =
        i.op.name()
            .starts_with("call")
            .then(|| i.routine_address(layout));
    let address = jump.or(called.flatten()).map(|a| format!("{a:x}"));
    for (place, (operand, word)) in i.operands().iter().zip(rest).enumerate() {
        let word = word.trim_matches(['[', ']']);
        let same = match (operand, &address, &text) {
            (Operand::Variable(v), ..) => word == variable(*v),
            (_, Some(address), _) if place == 0 => word == address,
            (Operand::Small(n), ..) if word.starts_with('#') => word == format!("#{n:02x}"),
            (Operand::Large(n), ..) if word.starts_with('#') => word == format!("#{n:04x}"),
            (_, _, Some(text)) => word == format!("\"{text}\""),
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
            Ok(i) => difference(&story, &i, listed),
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
