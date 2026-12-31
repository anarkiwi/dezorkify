//! The commands `run`, `repeat` and `bench`.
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
        std::fs::write(dir.path().join("repeat"), play::compile("repeat", 5)).unwrap();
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
fn run_diffs_reconstruct_memory_at_each_stop() {
    let files = Files::new("hello\r\nhello\nc\nq\nq\nq\nc\n");
    let run = files.run("run", "repeat", &["--diff"]);
    assert!(run.status.success());
    let moves = lines(&run);
    let inputs = ["hello", "hello", "c", "q", "q", "q"];
    assert_eq!(moves.len(), inputs.len());
    assert_eq!(moves[1]["memory"], serde_json::json!([]));

    let program = play::program(std::fs::read(files.path("repeat")).unwrap());
    let mut machine = dezorkify::Machine::new(program, dezorkify::Config::default());
    machine.run(&mut (), play::BUDGET);
    let mut memory = machine.memory().to_vec();
    for (i, (row, input)) in moves.iter().zip(inputs).enumerate() {
        assert_eq!(row["move"], i + 1);
        assert_eq!(row["input"], input);
        let (stop, _) = play::turn(&mut machine, input);
        assert_eq!(
            row["stop"],
            if stop == dezorkify::Stop::Quit {
                "quit"
            } else {
                "line"
            }
        );
        let mut previous_end = None;
        for change in row["memory"].as_array().unwrap() {
            let start = change["address"].as_u64().unwrap() as usize;
            let after: Vec<u8> = serde_json::from_value(change["after"].clone()).unwrap();
            let end = start + after.len();
            assert!(previous_end.is_none_or(|last| last < start));
            assert_eq!(change["before"], serde_json::json!(memory[start..end]));
            assert!(
                !after.is_empty() && after.iter().zip(&memory[start..end]).all(|(a, b)| a != b)
            );
            memory[start..end].copy_from_slice(&after);
            previous_end = Some(end);
        }
        assert_eq!(memory, machine.memory());
    }
}

#[test]
fn run_diffs_track_random_calls_undo_and_keys() {
    let files = Files::new("d\ng\ns\nk\nA\nu\n");
    let run = files.run("run", "repeat", &["--json", "--diff"]);
    assert!(run.status.success());
    let rows = lines(&run);
    assert_eq!(rows.len(), 6);
    let random = &rows[0]["state"]["random"];
    assert_ne!(random["before"], random["after"]);
    for key in ["calls", "stack"] {
        let change = &rows[1]["state"][key];
        assert!(
            change["after"].as_array().unwrap().len() > change["before"].as_array().unwrap().len()
        );
    }
    assert_eq!(rows[3]["stop"], "key");
    assert_eq!(rows[4]["text"], "65\n>");
    assert_eq!(
        rows[3]["state"]["pc"]["after"],
        rows[4]["state"]["pc"]["before"]
    );
    let saved = &rows[2]["state"]["undo"];
    assert_ne!(saved["before"], saved["after"]);
    assert_eq!(saved["before"], rows[5]["state"]["undo"]["after"]);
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
        // The states before the three lines and what a search finds from them.
        (&2.into(), &10.into())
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
    let interpreted = ["--turns=10", "--threads=2", "--json", "--interpreted"];
    let run = Files::new("c\nr\nq\nc\n").run("bench", "play", &interpreted);
    assert_eq!(lines(&run)[0]["rates"].as_array().unwrap().len(), 3);
    // Without inputs the turn before the first is repeated.
    let run = Files::new("").run("bench", "play", &["--turns=3", "--threads=1", "--no-text"]);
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
    for (command, options) in [("run", &[][..]), ("repeat", &["--line=h"]), ("bench", &[])] {
        let run = files.run(command, "play", options);
        assert_eq!(run.status.code(), Some(1));
        let error = String::from_utf8(run.stderr).unwrap();
        assert!(
            error.contains("inputs: ") && error.lines().count() == 1,
            "{error}"
        );
    }
}

#[test]
fn repeat_prints_the_turns_that_differ_and_the_end() {
    // The first turn after the input changes the text buffer.
    let run = Files::new("c\n").run("repeat", "repeat", &["--line=h", "--json"]);
    assert!(run.status.success() && run.stderr.is_empty());
    let found = lines(&run);
    assert_eq!(found.len(), 3);
    assert_eq!(found[1]["changes"], serde_json::json!([]));
    assert_eq!(
        (&found[0]["turn"], &found[0]["stop"]),
        (&1.into(), &"line".into())
    );
    assert_eq!(found[0]["text"], "same\n>");
    let changes = found[0]["changes"].as_array().unwrap();
    assert!(!changes.is_empty() && changes.iter().all(|r| r[0].as_u64() < r[1].as_u64()));
    let end =
        serde_json::json!({"end": "repeats", "turns": 2, "tail": 1, "period": 1, "error": null});
    assert_eq!(found[2], end);

    let run = Files::new("h\n").run("repeat", "repeat", &["--line=h"]);
    let text = String::from_utf8(run.stdout).unwrap();
    let (first, rest) = text.split_once(" steps, ").unwrap();
    assert!(first.starts_with("turn 1: line, "), "{first}");
    assert!(rest.starts_with("0 draws, 0 restarts, "), "{rest}");
    assert!(rest.ends_with(" frames, changes\nsame\n>\nend after 1 turns: repeats every 1 turns after the first 0\n"), "{rest}");
}

#[test]
fn repeat_leaves_out_turns_like_the_one_before() {
    let run = Files::new("").run(
        "repeat",
        "repeat",
        &["--line=g", "--line=k", "--key=65", "--turns=9", "--json"],
    );
    let found = lines(&run);
    let keys = found.iter().filter(|t| t["text"] == "65\n>");
    assert!(keys.count() == 3 && found.last().unwrap()["end"] == "turns");
    let run = Files::new("h\n").run(
        "repeat",
        "repeat",
        &["--line=b", "--line=h", "--line=h", "--line=h", "--json"],
    );
    let found = lines(&run);
    let turns: Vec<_> = found.iter().map(|t| t["turn"].as_u64()).collect();
    // The second also changes the text buffer.
    assert_eq!(turns, [Some(1), Some(2), Some(3), None]);
    assert_eq!(found[3]["turns"], 4);
}

#[test]
fn repeat_ends_with_its_budget() {
    let steps = |budget: &str| {
        let run = Files::new("").run("repeat", "repeat", &["--line=h", budget, "--json"]);
        assert!(run.status.success());
        lines(&run)
    };
    let end = |turns: u64| serde_json::json!({"end": "budget", "turns": turns, "tail": null, "period": null, "error": null});
    assert_eq!(steps("--budget=5"), [end(0)]);
    // One instruction less than the first turn takes.
    let first = steps("--budget=1000000")[0]["steps"].as_u64().unwrap();
    let cut = steps(&format!("--budget={}", first - 1));
    assert_eq!(cut.last().unwrap()["end"], "budget");
}

#[test]
fn repeat_fails_with_a_fault_or_a_refused_line() {
    let long = format!("--line={}", "x".repeat(61));
    for (line, end, turns, cause) in [
        ("--line=f", "fault", 3, "division by zero"),
        (&long, "refused", 0, "than there is room for"),
    ] {
        let run = Files::new("").run("repeat", "repeat", &[line, "--json"]);
        assert_eq!(run.status.code(), Some(1));
        let last = lines(&run).pop().unwrap();
        assert_eq!((&last["end"], &last["turns"]), (&end.into(), &turns.into()));
        let error = last["error"].as_str().unwrap();
        assert!(error.ends_with(cause), "{error}");
        assert_eq!(
            String::from_utf8(run.stderr).unwrap(),
            format!("error: {error}\n")
        );
    }
    let run = Files::new("").run("repeat", "repeat", &[]);
    assert_eq!(run.status.code(), Some(1));
}

/// The story quits at the fourth `q`, and inputs after the end are left.
#[test]
fn repeat_goes_on_from_the_inputs() {
    for (inputs, turns) in [("", 4), ("q\n", 3), ("q\nq\nq\nq\nq\n", 0)] {
        let run = Files::new(inputs).run("repeat", "repeat", &["--line=q", "--json"]);
        assert!(run.status.success());
        let last = lines(&run).pop().unwrap();
        assert_eq!(
            (&last["end"], &last["turns"]),
            (&"quit".into(), &turns.into())
        );
    }
}

#[test]
fn explore_prints_sides_and_faults() {
    let files = Files::new("look\n");
    let story = play::compile("explore", 5);
    std::fs::write(files.path("explore"), story).unwrap();
    let options = ["--players=4", "--turns=12"];
    let run = files.run("explore", "explore", &options);
    assert!(run.status.success() && run.stderr.is_empty());
    let text = String::from_utf8(run.stdout).unwrap();
    let lines: Vec<&str> = text.lines().collect();
    assert!(lines[0].contains(" by play, ") && lines[0].ends_with(" left"));
    assert!(lines[1].starts_with("left  "));
    let fault = lines.last().unwrap();
    assert!(fault.ends_with("division by zero, with 1 change of memory"));
    let run = files.run("explore", "explore", &[&options[..], &["--json"]].concat());
    let [found] = &self::lines(&run)[..] else {
        panic!("one line")
    };
    let first = &found["sides"][0]["way"];
    assert_eq!(first["seed"], 1);
    assert!(found["faults"][0]["way"]["changes"][0]["step"].is_u64());
}

#[test]
fn pcode_prints_a_module() {
    let files = Files::new("");
    let pcode = |options: &[&str]| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_dezorkify"));
        let run = command.arg("pcode").arg(files.path("play")).args(options);
        let run = run.output().unwrap();
        assert!(run.status.success() && run.stderr.is_empty());
        String::from_utf8(run.stdout).unwrap()
    };
    let reached = pcode(&["--no-sweep"]);
    assert!(reached.starts_with("module attributes {z.version = 5 : i32, "));
    // The library of Inform names the routine that the story starts with.
    let (_, entry) = reached.split_once("z.entry = @r").unwrap();
    let entry = entry.split(',').next().unwrap();
    assert!(reached.contains(&format!("\nfunc.func @r{entry}() -> i16 ")));
    assert!(reached.ends_with("\n}\n"));
    let functions = |text: &str| text.matches("\nfunc.func @").count();
    assert!(functions(&reached) > 5);
    assert!(functions(&pcode(&[])) >= functions(&reached));
}

#[test]
fn run_replays_typed_inputs_without_losing_timeouts_or_terminators() {
    let files = Files::new(
        "{\"key\":84}\n\"timeout\"\n\"timeout\"\n{\"key\":76}\n{\"ended\":[\"ab\",129]}\n",
    );
    let run = files.run("run", "keys", &["--diff", "--inputs-json"]);
    assert!(run.status.success(), "{:?}", run.stderr);
    let rows = lines(&run);
    assert_eq!(rows.len(), 5);
    assert_eq!(rows[0]["input"]["key"], 84);
    assert_eq!(rows[1]["input"], "timeout");
    assert_eq!(rows[2]["text"], "0 2\n");
    assert_eq!(rows[4]["text"], "129 2\n");
    let files = Files::new("{\"line\":\"k\"}\n{\"key\":132}\n");
    let run = files.run("run", "repeat", &["--diff", "--inputs-json"]);
    assert!(run.status.success());
    assert_eq!(lines(&run)[1]["text"], "132\n>");
    for invalid in ["\"timeout\"", "{\"key\":256}", "{\"line\":\"abc\"}"] {
        assert!(
            !Files::new(invalid)
                .run("run", "keys", &["--inputs-json"])
                .status
                .success()
        );
    }
}

#[test]
fn baseline_preserves_story_and_live_memory() {
    let files = Files::new("c\n");
    let run = files.run("run", "play", &["--diff", "--baseline"]);
    assert!(run.status.success(), "{:?}", run.stderr);
    let rows = lines(&run);
    assert_eq!(rows.len(), 2);
    let start = &rows[0];
    assert_eq!(start["move"], 0);
    assert_eq!(start["text"], "ready\n>");
    assert!(start["input"].is_null() && start.get("execution").is_none());
    let initial = &start["baseline"];
    let bytes = std::fs::read(files.path("play")).unwrap();
    assert_eq!(initial["story"], serde_json::json!(bytes));
    let program = play::program(bytes);
    let mut machine = dezorkify::Machine::new(program, dezorkify::Config::default());
    machine.run(&mut (), play::BUDGET);
    assert_eq!(
        initial["dynamic"],
        serde_json::json!(machine.snapshot().memory())
    );
    assert_eq!(initial["globals"][0], machine.global(16));
    assert_eq!(initial["info"]["version"], 5);
    assert!(
        initial["objects"]
            .as_array()
            .unwrap()
            .iter()
            .any(|o| o["name"] == "ball"
                && o["properties"].as_array().is_some_and(|p| !p.is_empty()))
    );
    assert_eq!(start["state"]["pc"], machine.pc());
    assert_eq!(rows[1], lines(&files.run("run", "play", &["--diff"]))[0]);
}

#[test]
fn trace_preserves_transient_writes_and_reports_first_visits() {
    let files = Files::new("hello\nhello\nd\nb\n");
    let run = files.run("run", "repeat", &["--diff", "--trace"]);
    assert!(run.status.success(), "{:?}", run.stderr);
    let rows = lines(&run);
    let plain = lines(&files.run("run", "repeat", &["--diff"]));
    assert_eq!(rows.len(), 5);
    let mut seen = std::collections::BTreeSet::new();
    let mut steps = 0;
    for (index, row) in rows.iter().enumerate() {
        let execution = &row["execution"];
        let events = execution["events"].as_array().unwrap();
        let mut covered = Vec::new();
        for event in events {
            if let Some(pc) = event["step"].as_u64() {
                steps += 1;
                if seen.insert(pc) {
                    covered.push(pc);
                }
            }
        }
        assert_eq!(row["steps"], steps);
        assert_eq!(execution["covered"], serde_json::json!(covered));
        if index > 0 {
            let mut actual = row.clone();
            actual.as_object_mut().unwrap().remove("execution");
            assert_eq!(actual, plain[index - 1]);
        }
    }
    let events = |n: usize| rows[n]["execution"]["events"].as_array().unwrap();
    assert_eq!(rows[2]["memory"], serde_json::json!([]));
    let globals = rows[0]["baseline"]["info"]["map"]["globals"]
        .as_u64()
        .unwrap();
    let writes: Vec<_> = events(2)
        .iter()
        .map(|e| &e["write"])
        .filter(|w| w[1] == globals + 6)
        .map(|w| (&w[3], &w[4]))
        .collect();
    assert_eq!(
        serde_json::json!(writes),
        serde_json::json!([[0, 13], [13, 0]])
    );
    let text = &rows[0]["state"]["pending"]["line"][0];
    assert_eq!(
        events(2)[0],
        serde_json::json!({"read": [rows[1]["pc"], text, 1, 60]})
    );
    for kind in ["call", "leave", "branch"] {
        assert!(events(2).iter().any(|e| e.get(kind).is_some()), "{kind}");
    }
    assert!(events(3).iter().any(|e| e["random"][1] == 6));
    assert!(events(4).iter().any(|e| e.get("reset").is_some()));
}

#[test]
fn path_report_with_and_without_trace() {
    let files = Files::new("k\nA\n");
    let path = files.path("paths.json");
    let option = format!("--coverage={}", path.display());
    let run = files.run("run", "repeat", &[&option, "--diff", "--trace"]);
    assert!(run.status.success(), "{:?}", run.stderr);
    let read = || serde_json::from_slice::<Value>(&std::fs::read(&path).unwrap()).unwrap();
    let report = read();
    let mut covered: Vec<_> = lines(&run)
        .iter()
        .flat_map(|r| r["execution"]["covered"].as_array().unwrap().clone())
        .collect();
    covered.sort_by_key(|p| p.as_u64());
    assert_eq!(report["executed"], serde_json::json!(covered));
    assert!(report["instructions"]["hit"].as_u64().unwrap() > 0);
    assert!(report["branch_outcomes"]["hit"].as_u64().unwrap() > 0);
    assert!(!files.run("run", "repeat", &[&option]).status.success());
    std::fs::remove_file(&path).unwrap();
    assert!(files.run("run", "repeat", &[&option]).status.success());
    assert_eq!(report, read());
}
