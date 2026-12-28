//! A word vector that also matches the byte-string layout convention.
use super::{play, zap};
use dezorkify::Story;
use serde_json::Value;
use std::{fs, process::Command};

#[test]
fn word_roles_survive_the_roundtrip() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let game = dir.join("corpus/pointers");
    fs::create_dir_all(&game).unwrap();
    let story = Story::new(play::compile("addresses", 5)).unwrap();
    fs::write(game.join("input.z5"), story.bytes()).unwrap();
    fs::write(dir.join("corpus/start.txt"), "").unwrap();
    let exe = env!("CARGO_BIN_EXE_dezorkify");
    let result = Command::new("bash")
        .arg("tools/recover-facts.sh")
        .args([dir.join("corpus"), dir.join("facts")])
        .env("DEZORKIFY", exe)
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");
    let facts = format!("facts/{}.json", story.sha256());
    let run = |args: &[&str]| {
        Command::new(exe)
            .current_dir(dir)
            .args(args)
            .output()
            .unwrap()
    };
    let old = run(&["zil", "corpus/pointers/input.z5"]);
    let shadow = run(&[
        "zil",
        "corpus/pointers/input.z5",
        "--facts",
        &facts,
        "--metrics",
        "shadow.json",
    ]);
    assert!(
        old.status.success() && shadow.status.success(),
        "{shadow:?}"
    );
    assert_eq!(old.stdout, shadow.stdout);
    let read =
        |path: &str| serde_json::from_slice::<Value>(&fs::read(dir.join(path)).unwrap()).unwrap();
    assert_eq!(read("shadow.json")["roles"]["counts"]["disagreements"], 3);
    let mut conditional = read(&facts);
    conditional["options"]["open"] =
        serde_json::json!([conditional["roles"][0]["sources"][0]["pc"]]);
    fs::write(dir.join("open.json"), conditional.to_string()).unwrap();
    let fallback = run(&[
        "zil",
        "corpus/pointers/input.z5",
        "--facts",
        "open.json",
        "--apply-facts",
    ]);
    assert!(fallback.status.success(), "{fallback:?}");
    assert_eq!(fallback.stdout, old.stdout);
    conditional["dezorkify"] = serde_json::json!("incompatible");
    fs::write(dir.join("other.json"), conditional.to_string()).unwrap();
    assert!(
        !run(&["zil", "corpus/pointers/input.z5", "--facts", "other.json"])
            .status
            .success()
    );
    let trial = run(&[
        "roundtrip",
        "corpus",
        "trial",
        "--stories-only",
        "--facts-dir",
        "facts",
        "--apply-facts",
    ]);
    assert!(trial.status.success(), "{trial:?}");
    let report = read("trial/report.json");
    let arm = &report["games"]["pointers"]["facts_recovered"];
    assert_eq!(arm["roles"]["changed"], 3);
    assert_eq!(arm["roles"]["indirect_signatures"], 1);
    let changed =
        fs::read_to_string(dir.join("trial/pointers/facts_recovered/recovered.zil")).unwrap();
    let details = read("trial/pointers/facts_recovered/metrics.json");
    let (header, slots) = details["roles"]["arity"]
        .as_object()
        .unwrap()
        .iter()
        .next()
        .unwrap();
    assert_eq!(slots, 2);
    let signature = format!(
        "<ROUTINE R{:X} (\"OPT\" L1 L2)",
        header.parse::<u32>().unwrap()
    );
    assert!(changed.contains(&signature));
    assert!(!String::from_utf8(old.stdout).unwrap().contains(&signature));
    assert_eq!(report["facts_benchmark"]["total"]["exact"], 1);
    let path = dir.join("trial/pointers/facts_recovered/recovered.z5");
    assert_eq!(zap::play(&fs::read(path).unwrap(), ""), "42 42 42 0");
}
