//! External builds run through the archive replay and regression checks.
#[path = "common/make.rs"]
mod make;
#[path = "common/world.rs"]
mod world;
use serde_json::Value;
use std::{fs, process::Command};

fn story(version: u8, action: &str) -> Vec<u8> {
    world::World {
        version,
        code: format!("go(0)\n{action}\nquit"),
        texts: vec![],
        objects: vec![(0, vec![])],
        words: vec![("test", vec![0; 3])],
    }
    .story()
}

#[test]
fn compare_external() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    fs::create_dir_all(dir.join("games/test/scripts")).unwrap();
    fs::write(dir.join("games/common.txt"), "").unwrap();
    fs::write(dir.join("games/test/scripts/local.txt"), "").unwrap();
    let original = story(5, "nop");
    fs::write(dir.join("games/test/input.z5"), &original).unwrap();
    fs::create_dir(dir.join("compiled")).unwrap();
    let file = dir.join("compiled/build-test.z5");
    fs::write(&file, &original).unwrap();
    let run = |name: &str, args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_dezorkify"))
            .current_dir(dir)
            .env("PATH", "")
            .args([
                "roundtrip",
                "games",
                name,
                "--compiled",
                "compiled",
                "--compiled-prefix",
                "build-",
                "--seeds",
                "1,2",
            ])
            .args(args)
            .output()
            .unwrap()
    };
    let report = |name: &str| -> Value {
        serde_json::from_slice(&fs::read(dir.join(name).join("report.json")).unwrap()).unwrap()
    };
    let first = run("first", &[]);
    assert!(first.status.success(), "{first:?}");
    let good = report("first");
    assert_eq!(good["benchmark"]["total"]["exact"], 1);
    assert_eq!(good["summary"]["recovered"]["object_state_passed"], 4);
    assert_eq!(good["games"]["test"]["recovered"]["byte_identical"], true);
    assert!(dir.join("first/test/recovered/local:2.jsonl").is_file());

    fs::write(&file, story(5, "set_attr 1 2")).unwrap();
    assert!(
        !run("state", &["--baseline", "first/report.json"])
            .status
            .success()
    );
    let bad = report("state");
    assert_eq!(bad["summary"]["recovered"]["passed"], 4);
    assert_eq!(bad["summary"]["recovered"]["object_state_passed"], 0);
    assert_eq!(bad["benchmark"]["total"]["exact"], 0);
    assert_eq!(
        bad["games"]["test"]["recovered"]["runs"]["common:1"]["objects"]["first"]["object"],
        1
    );

    fs::write(&file, story(5, "print_num 1")).unwrap();
    assert!(run("output", &["--stories-only"]).status.success());
    let output = report("output");
    assert_eq!(output["summary"]["archive"]["valid"], 4);
    assert_eq!(output["summary"]["recovered"]["passed"], 0);
    assert_eq!(output["benchmark"]["first_divergence"]["output"], 4);

    fs::write(&file, story(3, "nop")).unwrap();
    assert!(run("wrong", &[]).status.success());
    assert_eq!(
        report("wrong")["games"]["test"]["recovered"]["built"],
        false
    );
    fs::remove_file(&file).unwrap();
    assert!(
        !run("missing", &["--baseline", "first/report.json"])
            .status
            .success()
    );
    assert_eq!(report("missing")["summary"]["recovered"]["total"], 4);
    assert!(!run("again", &["--seeds", "1,1"]).status.success());
    assert!(!dir.join("again").exists());
}
