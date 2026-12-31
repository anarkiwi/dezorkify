//! Directed exploration of a room with no incoming exits.
#[path = "common/play.rs"]
mod play;

use dezorkify::{Op, Story, disassemble};
use serde_json::{Value, json};
use std::{fs, process::Command};

#[test]
fn computed_exit_requires_a_change_of_room() {
    let dir = tempfile::tempdir().unwrap();
    let story_path = dir.path().join("story");
    let ir_path = dir.path().join("ir.json");
    let story = Story::new(play::compile("references", 5)).unwrap();
    fs::write(&story_path, story.bytes()).unwrap();
    let code = disassemble(&story, &[], true);
    let pc = code
        .unresolved
        .iter()
        .find(|u| u.op == "call_vn")
        .unwrap()
        .pc;
    let reader = code
        .routines
        .iter()
        .flat_map(|r| &r.code)
        .find(|line| line.insn.op == Op::GetPropAddr)
        .unwrap()
        .insn
        .pc;
    let objects = story.objects().unwrap();
    let room = |name| objects.iter().find(|o| o.name == name).unwrap();
    let remote = room("remote");
    let prop = &remote.properties[0];
    let target = story
        .layout()
        .routine(u16::from_be_bytes(prop.data[..].try_into().unwrap()));
    let mut ir = json!({
        "story":{"sha256":story.sha256()},
        "routines":[{"instructions":[{"pc":pc,"call":{"targets":null}},
        {"pc":reader,"call":{"targets":[]}}]}],
        "exits":{"directions":[{"number":prop.id,"words":["north"]}],
        "exits":[{"reader":reader,"object":remote.id,"direction":prop.id,"routine":target}]}
    });
    let run = |ir: &Value, rounds: &str, json: bool| {
        fs::write(&ir_path, ir.to_string()).unwrap();
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_dezorkify"));
        cmd.arg("explore")
            .arg(&story_path)
            .arg("--references")
            .arg(&ir_path)
            .args(["--players", "1", "--turns", "1", "--rounds", rounds]);
        if json {
            cmd.arg("--json");
        }
        cmd.output().unwrap()
    };
    let report = |rounds| {
        let output = run(&ir, rounds, true);
        assert!(output.status.success(), "{:?}", output.stderr);
        serde_json::from_slice::<Value>(&output.stdout).unwrap()
    };
    assert_eq!(report("0")["covered"], 0);
    let found = report("1");
    assert_eq!(found["total"], 1);
    assert_eq!(found["covered"], 1);
    let way = &found["sites"][pc.to_string()][target.to_string()];
    assert_eq!(
        way["changes"][0]["old"],
        json!(room("origin").id.to_be_bytes())
    );
    assert_eq!(way["changes"][0]["new"], json!(remote.id.to_be_bytes()));
    assert_eq!(way["changes"][0]["address"], story.layout().globals);
    assert!(
        String::from_utf8(run(&ir, "1", false).stdout)
            .unwrap()
            .contains(&format!("{pc:#x} -> {target:#x}"))
    );
    ir["story"]["sha256"] = json!("other");
    assert!(!run(&ir, "1", false).status.success());
}
