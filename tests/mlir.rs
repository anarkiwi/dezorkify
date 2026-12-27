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
