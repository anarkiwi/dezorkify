//! Helpers for tests that run stories.
#![allow(dead_code)]
use dezorkify::{Config, Input, Machine, Observer, Program, Stop, Story};
use std::{
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::Arc,
};

pub const BUDGET: u64 = 20_000_000;

/// The path that pyfixturecache gives for a story of the manifest.
pub fn cached(id: &str) -> PathBuf {
    cached_from("tests/stories.toml", id)
}

pub fn cached_from(manifest: &str, id: &str) -> PathBuf {
    let run = Command::new("fixturecache")
        .args(["path", manifest, id])
        .output()
        .expect("fixturecache is required");
    assert!(run.status.success(), "run fixturecache fetch");
    String::from_utf8(run.stdout).unwrap().trim().into()
}

/// Compile a program of `tests/fixtures`.
pub fn compile(name: &str, version: u8) -> Vec<u8> {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("story");
    let run = Command::new("inform6")
        .args(["-w", "-~S", &format!("-v{version}")])
        .arg(format!("tests/fixtures/{name}.inf"))
        .arg(&path)
        .output()
        .expect("inform6 is required");
    let log = String::from_utf8_lossy(&run.stdout);
    assert!(run.status.success(), "{log}");
    std::fs::read(path).unwrap()
}

pub fn program(bytes: Vec<u8>) -> Arc<Program> {
    Program::new(Story::new(bytes).unwrap())
}

pub fn seeded(seed: u32) -> Config {
    Config {
        seed,
        // As dfrotz has it.
        interpreter: 1,
        ..Config::default()
    }
}

/// Give a line and run to the next stop. Returns the stop and the text.
pub fn turn(m: &mut Machine, line: &str) -> (Stop, String) {
    turn_with(m, line, &mut ())
}

pub fn turn_with<O: Observer>(m: &mut Machine, line: &str, o: &mut O) -> (Stop, String) {
    m.give(&Input::Line(line.into())).unwrap();
    let stop = m.run(o, BUDGET);
    (stop, m.take_output().text)
}

/// What `dfrotz` prints for the inputs, one for each prompt.
pub fn dfrotz(story: &Path, inputs: &[String], seed: u32) -> String {
    let program = ["/usr/games/dfrotz", "dfrotz"]
        .into_iter()
        .find(|p| Command::new(p).arg("-v").output().is_ok())
        .expect("dfrotz is required");
    // Some versions show the status line, which is the top line of the screen in version 3.
    let status_line = std::fs::read(story).unwrap()[0] == 3;
    let mut child = Command::new(program)
        .args(["-q", "-m", "-p", "-Z0", "-w", "80", "-h", "24"])
        .args(["-s", &seed.to_string()])
        .args(status_line.then_some(["-r", "ch1"]).into_iter().flatten())
        .arg(story)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let text: String = inputs.iter().map(|line| format!("{line}\n")).collect();
    let writer = std::thread::spawn(move || {
        let _ = stdin.write_all(text.as_bytes());
    });
    let output = child.wait_with_output().unwrap();
    writer.join().unwrap();
    let text: String = output.stdout.iter().map(|&b| char::from(b)).collect();
    // It confirms the setting on a line of its own, and can count a warning after a prompt.
    let game = |line: &str| match line.split_once(" (occurrence ") {
        _ if line.starts_with("Compression mode") => String::new(),
        Some((before, _)) => before.to_owned(),
        None => line.to_owned(),
    };
    text.split_inclusive('\n').map(game).collect()
}

/// Text without white space, which depends on the width of the screen.
pub fn squeeze(text: &str) -> String {
    text.split_whitespace().collect()
}

/// Code that loads values to the stack before it adds them all, again and again.
pub fn many_values(count: usize) -> Vec<u8> {
    // loadw 0x100 gN -> sp; add sp sp -> sp; pull gea; jump back
    let load = |n| [0xcf, 0x2f, 1, 0, 0x10 + (n % 200) as u8, 0];
    let mut code: Vec<u8> = (0..count).flat_map(load).collect();
    code.extend([0x74, 0, 0, 0].repeat(count - 1));
    code.extend([0xe9, 0x7f, 0xfa]);
    let back = -(code.len() as i16) - 1;
    code.push(0x8c);
    code.extend(back.to_be_bytes());
    code
}
