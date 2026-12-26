//! The commands `run` and `bench`.
#[path = "common/play.rs"]
mod play;
use serde_json::Value;
use std::{
    io::Write,
    path::PathBuf,
    process::{Command, Output, Stdio},
};
use tempfile::TempDir;

struct Files(TempDir);

impl Files {
    fn new(inputs: &str) -> Files {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("play"), play::compile("play", 5)).unwrap();
        std::fs::write(dir.path().join("keys"), play::compile("keys", 5)).unwrap();
        std::fs::write(dir.path().join("inputs"), inputs).unwrap();
        Files(dir)
    }

    fn path(&self, name: &str) -> PathBuf {
        self.0.path().join(name)
    }

    fn run(&self, command: &str, story: &str, options: &[&str]) -> Output {
        let inputs = format!("--inputs={}", self.path("inputs").display());
        Command::new(env!("CARGO_BIN_EXE_dezorkify"))
            .arg(command)
            .arg(self.path(story))
            .arg(inputs)
            .args(options)
            .output()
            .unwrap()
    }
}

fn lines(run: &Output) -> Vec<Value> {
    let text = std::str::from_utf8(&run.stdout).unwrap();
    text.lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

#[test]
fn run_prints_the_text_and_the_inputs() {
    let run = Files::new("c\nr\n").run("run", "play", &["--seed=9"]);
    assert!(run.status.success() && run.stderr.is_empty());
    let text = "ready\n>c\n1: 2\n1\n>r\n1: 2\n117\n>";
    assert_eq!(String::from_utf8(run.stdout).unwrap(), text);
}

#[test]
fn run_reads_standard_input() {
    let files = Files::new("");
    let mut child = Command::new(env!("CARGO_BIN_EXE_dezorkify"))
        .args(["run", "--json"])
        .arg(files.path("play"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(b"q\r\n").unwrap();
    let run = child.wait_with_output().unwrap();
    assert!(run.status.success());
    let stops = lines(&run);
    assert_eq!(stops.len(), 2);
    assert_eq!(
        (&stops[1]["stop"], &stops[1]["text"]),
        (&"quit".into(), &"1: 2\nbye\n".into())
    );
}

#[test]
fn run_prints_each_stop_as_json() {
    let run = Files::new("c\nd\nc\n").run("run", "play", &["--json"]);
    assert_eq!(run.status.code(), Some(1));
    let stops = lines(&run);
    let names: Vec<_> = stops.iter().map(|s| s["stop"].as_str().unwrap()).collect();
    assert_eq!(names, ["line", "line", "fault"]);
    assert_eq!(stops[0]["text"], "ready\n>");
    assert_eq!(stops[0]["timer"]["tenths"], 10);
    let room = |n: usize| (stops[n]["room"].as_u64(), stops[n]["typed"].as_u64());
    assert_eq!((room(0), room(2)), ((Some(60), Some(0)), (None, None)));
    assert_eq!(stops[0]["windows"], Value::Array(vec![]));
    assert!(stops[0]["error"].is_null() && stops[0]["upper"] == Value::Array(vec![]));
    assert!(stops[0]["steps"].as_u64() < stops[1]["steps"].as_u64());
    let error = stops[2]["error"].as_str().unwrap();
    assert_eq!(
        error,
        format!(
            "address {:x}: division by zero",
            stops[2]["pc"].as_u64().unwrap()
        )
    );
    assert_eq!(
        String::from_utf8(run.stderr).unwrap(),
        format!("error: {error}\n")
    );
}

#[test]
fn run_takes_keys_and_a_budget() {
    let files = Files::new("i\nT\n\nw\n\u{2603}\nq\n");
    let run = files.run("run", "keys", &["--json"]);
    assert!(run.status.success());
    let stops = lines(&run);
    let texts: Vec<_> = stops
        .iter()
        .skip(1)
        .map(|s| s["text"].as_str().unwrap())
        .collect();
    // An empty line is the return key, and a key that ZSCII lacks does nothing here.
    assert_eq!(texts, ["1\n", "", "13 0\n", "2 7\n", "", ""]);
    assert_eq!(stops[2]["timer"]["tenths"], 3);
    assert_eq!(stops[4]["upper"][1], "    Hi");
    let run = files.run("run", "keys", &["--json", "--budget=5"]);
    let stops = lines(&run);
    assert_eq!(
        (stops.len(), &stops[0]["stop"], &stops[0]["steps"]),
        (1, &"budget".into(), &5.into())
    );
}

#[test]
fn run_refuses_a_line_that_is_too_long() {
    let run = Files::new(&"x".repeat(61)).run("run", "play", &[]);
    assert_eq!(run.status.code(), Some(1));
    let error = String::from_utf8(run.stderr).unwrap();
    assert_eq!(
        error,
        "error: the line has more letters than there is room for\n"
    );
}

#[test]
fn run_prints_the_windows_of_version_6() {
    let files = Files::new("w\nq\n");
    std::fs::write(files.path("keys"), play::compile("keys", 6)).unwrap();
    let stops = lines(&files.run("run", "keys", &["--json"]));
    let windows = serde_json::json!([[1, "Hi"], [0, "2 7\n"]]);
    assert_eq!(stops[1]["windows"], windows);
}

#[test]
fn bench_reports_rates() {
    let run =
        Files::new("c\nr\nq\nc\n").run("bench", "play", &["--turns=10", "--threads=2", "--json"]);
    assert!(run.status.success());
    let report = &lines(&run)[0];
    assert_eq!(
        (&report["threads"], &report["different_turns"]),
        (&2.into(), &3.into())
    );
    let rates = report["rates"].as_array().unwrap();
    let names: Vec<_> = rates.iter().map(|r| r["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["plain", "coverage", "restore"]);
    for rate in rates {
        assert_eq!(rate["turns"], 10);
        assert!(rate["turns_per_second"].as_f64().unwrap() > 0.0);
        let steps = rate["instructions_per_second"].as_f64().unwrap();
        assert_eq!(steps > 0.0, rate["name"] != "restore");
    }
    // Without inputs the turn before the first is repeated.
    let run = Files::new("").run("bench", "play", &["--turns=3", "--threads=1"]);
    let text = String::from_utf8(run.stdout).unwrap();
    assert!(
        text.starts_with("1 threads, 1 different turns\nplain "),
        "{text}"
    );
    assert_eq!(text.lines().count(), 4);
}

#[test]
fn inputs_that_cannot_be_read() {
    let files = Files::new("");
    std::fs::remove_file(files.path("inputs")).unwrap();
    for command in ["run", "bench"] {
        let run = files.run(command, "play", &[]);
        assert_eq!(run.status.code(), Some(1));
        let error = String::from_utf8(run.stderr).unwrap();
        assert!(
            error.contains("inputs: ") && error.lines().count() == 1,
            "{error}"
        );
    }
}
