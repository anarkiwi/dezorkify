//! The plugin with the dialect, and the verifier on the p-code of stories, also with slots promoted.
//!
//! `mlir/build.sh` makes the plugin, whose path is in `Z_PLUGIN`. `mlir-opt` and `FileCheck` of the same
//! LLVM have to be on the path.
#[path = "common/make.rs"]
mod make;
#[path = "common/play.rs"]
mod play;
use dezorkify::{Story, disassemble, lift};
use indicatif::ProgressIterator;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::Write,
    path::Path,
    process::{Command, Output, Stdio},
};

const PROMOTE: &str = "--pass-pipeline=builtin.module(func.func(mem2reg))";

fn mlir_opt() -> Command {
    let plugin = std::env::var("Z_PLUGIN").expect("Z_PLUGIN is the path of the plugin");
    let mut command = Command::new("mlir-opt");
    command.arg(format!("--load-dialect-plugin={plugin}"));
    command
}

/// The output of a command that has to succeed.
fn output(command: &mut Command) -> Vec<u8> {
    let Output {
        status,
        stdout,
        stderr,
    } = command.output().expect("mlir-opt is required");
    // The note after an error repeats the whole module.
    let error = String::from_utf8_lossy(&stderr);
    let error: String = error
        .lines()
        .take(3)
        .flat_map(|l| l.chars().take(300))
        .collect();
    assert!(status.success(), "{error}");
    stdout
}

/// Give the output of `mlir-opt` to `FileCheck` with the comments of the file.
fn check(file: &str, options: &[&str]) {
    let found = output(mlir_opt().arg(file).args(options));
    let mut check = Command::new("FileCheck")
        .arg(file)
        .stdin(Stdio::piped())
        .spawn()
        .expect("FileCheck is required");
    check.stdin.take().unwrap().write_all(&found).unwrap();
    assert!(check.wait().unwrap().success(), "{file}");
}

#[test]
fn dialect_refuses_what_has_no_meaning() {
    let options = ["--split-input-file", "--verify-diagnostics"];
    output(mlir_opt().arg("mlir/tests/invalid.mlir").args(options));
}

#[test]
fn dialect_has_effects_and_ranges() {
    check("mlir/tests/effects.mlir", &["--cse"]);
    check("mlir/tests/ranges.mlir", &["--int-range-optimizations"]);
}

/// Each operation with the resources that it reads and those that it writes, by their first letters.
/// An access by an address can be one to globals `G`, attributes `A`, links `L` and properties `P`.
const EFFECTS: [(&str, &str, &str); 44] = [
    ("%r = z.div %a, %a", "", ""),
    ("%r = z.rem %a, %a", "", ""),
    ("%r = z.lsh %a, %a", "", ""),
    ("%r = z.ash %a, %a", "", ""),
    ("%r = z.loadb %a[%a]", "AGLMP", ""),
    ("%r = z.loadw %a[%a]", "AGLMP", ""),
    ("z.storeb %a, %a[%a]", "", "AGLMP"),
    ("z.storew %a, %a[%a]", "", "AGLMP"),
    ("%r = z.scan %a, %a, %a, %a", "AGLMP", ""),
    ("z.copy %a, %a, %a", "AGLMP", "AGLMP"),
    ("%r = z.get 16", "G", ""),
    ("z.set 16, %a", "", "G"),
    ("z.push %a", "F", "F"),
    ("%r = z.pop", "F", "F"),
    ("%r = z.getvar %a", "FG", ""),
    ("z.setvar %a, %a", "", "FG"),
    ("%r = z.attr %a[%a]", "A", ""),
    ("z.setattr %a[%a], true", "A", "A"),
    ("%r = z.parent %a", "L", ""),
    ("%r = z.sibling %a", "L", ""),
    ("%r = z.child %a", "L", ""),
    ("z.insert %a, %a", "L", "L"),
    ("z.remove %a", "L", "L"),
    ("%r = z.prop %a[%a]", "P", ""),
    ("%r = z.propaddr %a[%a]", "P", ""),
    ("%r = z.propnext %a[%a]", "P", ""),
    ("%r = z.proplen %a", "AGLMP", ""),
    ("z.setprop %a[%a], %a", "P", "P"),
    ("%r = z.dispatch %a(%a) []", "AGILMOPR", "AGILMOPR"),
    ("%r = z.arguments", "F", ""),
    ("%r = z.catch", "F", ""),
    ("%r, %l = z.line %a, %a, %a, %s", "AGILMP", "AGILMOP"),
    ("%r, %l = z.key %a, %s", "I", "IO"),
    ("%r = z.random %a", "R", "R"),
    ("z.print char(%a)", "AGLMP", "AGLMOP"),
    ("z.sys \"erase_window\"(%a)", "O", "O"),
    ("z.sys \"show_status\"() reads", "AGLMOP", "O"),
    ("%r = z.sys \"get_cursor\"(%a) writes -> i16", "O", "AGLMOP"),
    (
        "%r = z.sys \"save\"() reads writes -> i16",
        "AGLMOP",
        "AGLMOP",
    ),
    ("z.throw %a, %a", "", ""),
    ("z.jump 100[%a]", "", ""),
    ("z.stop quit", "", ""),
    ("z.stop restart", "", ""),
    ("z.stop fault", "", ""),
];

#[test]
fn operations_have_the_effects_of_their_instructions() {
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let path = dir.path().join("effects.mlir");
    let functions = EFFECTS.map(|(text, ..)| {
        let ends = ["z.throw", "z.jump", "z.stop"].map(|end| text.starts_with(end));
        let end = if ends.contains(&true) { "" } else { "return" };
        move |n: usize| format!("func.func @f{n}(%a: i16, %s: i1) {{ {text}\n{end} }}\n")
    });
    let functions = functions.iter().zip(0..).map(|(function, n)| function(n));
    std::fs::write(&path, functions.collect::<String>()).unwrap();
    let mut command = mlir_opt();
    command.args(["--test-side-effects", "-o", "/dev/null"]);
    let found = command.arg(&path).output().unwrap();
    let remarks = String::from_utf8(found.stderr).unwrap();
    assert!(found.status.success(), "{remarks}");
    let mut effects: BTreeMap<(usize, &str), BTreeSet<&str>> = BTreeMap::new();
    for remark in remarks.lines() {
        let Some((place, what)) = remark.split_once(": remark: found an instance of '") else {
            continue;
        };
        let line = place.rsplit(':').nth(1).unwrap().parse().unwrap();
        let (kind, resource) = what.split_once("' on resource '").unwrap();
        effects
            .entry((line, kind))
            .or_default()
            .insert(&resource[..1]);
    }
    for (n, (text, reads, writes)) in EFFECTS.iter().enumerate() {
        let mut of = |kind| effects.remove(&(2 * n + 1, kind)).unwrap_or_default();
        let found = ["read", "write"].map(|kind| of(kind).into_iter().collect::<String>());
        assert_eq!(found, [*reads, *writes], "{text}");
    }
    assert!(effects.is_empty(), "{effects:?}");

    let table = std::fs::read_to_string("mlir/Z.td").unwrap();
    let definitions = table.split("\ndef ").skip(1);
    let definitions = definitions.filter(|d| !d.contains("I32EnumAttr<"));
    let names = definitions.filter_map(|d| {
        let (_, class) = d.split_once(':')?;
        let (class, rest) = class.split_once('<')?;
        let name = rest.trim_start().strip_prefix('"')?.split('"').next()?;
        (class.trim() != "Resource").then_some(name)
    });
    let names: BTreeSet<&str> = names.collect();
    let tested = EFFECTS.map(|(text, ..)| {
        let (_, name) = text.split_once("z.").unwrap();
        name.split([' ', '(']).next().unwrap()
    });
    assert_eq!(names, tested.into(), "an operation has no row");
}

/// Lift a story, and verify it as it is, as it is printed again, and without slots.
fn verify(name: &str, story: &Story, sweep: bool) {
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let path = |name: &str| dir.path().join(name);
    let (lifted, printed) = (path("lifted.mlir"), path("printed.mlir"));
    let found = disassemble(story, &[], sweep);
    lift(story, &found, &mut File::create(&lifted).unwrap()).unwrap();
    let again = |from: &Path| output(mlir_opt().arg(from));
    let text = again(&lifted);
    std::fs::write(&printed, &text).unwrap();
    assert!(
        again(&printed) == text,
        "{name} is not read as it is printed"
    );
    let promoted = output(mlir_opt().arg(PROMOTE).arg(&lifted));
    let slots = promoted.windows(7).any(|w| w == b"memref.");
    assert!(!slots, "{name} still has slots");
}

#[test]
fn fixtures_and_random_stories_pass() {
    for version in 3..=8 {
        for name in ["all", "play", "text"] {
            let story = Story::new(play::compile(name, version)).unwrap();
            verify(&format!("{name} {version}"), &story, true);
        }
        for seed in 0..4 {
            let story = Story::new(make::random_story(version, seed)).unwrap();
            verify(&format!("{seed} {version}"), &story, true);
        }
    }
}

#[test]
#[ignore = "needs fixturecache fetch tests/stories.toml"]
fn published_stories_pass() {
    let manifest = std::fs::read_to_string("tests/stories.toml").unwrap();
    let ids = manifest.lines();
    let ids = ids.filter_map(|l| l.strip_prefix("[fixtures.")?.strip_suffix(']'));
    for id in ids.collect::<Vec<_>>().into_iter().progress() {
        let bytes = std::fs::read(play::cached(id)).unwrap();
        verify(id, &Story::new(bytes).unwrap(), true);
    }
}
