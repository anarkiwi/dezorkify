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
    let zil = || {
        let mut command = Command::new(exe);
        command.arg("zil").arg(game.join("input.z5"));
        command
    };
    fs::write(dir.join("bad.so"), b"not an MLIR plugin").unwrap();
    for (file, diagnostic) in [
        ("missing.so", "cannot locate Z_PLUGIN"),
        ("bad.so", "mlir-opt z-recover failed"),
    ] {
        let result = zil().env("Z_PLUGIN", dir.join(file)).output().unwrap();
        assert!(
            !result.status.success() && result.stdout.is_empty(),
            "{result:?}"
        );
        assert!(
            String::from_utf8_lossy(&result.stderr).contains(diagnostic),
            "{result:?}"
        );
    }

    let result = zil()
        .arg("--metrics")
        .arg(dir.join("metrics.json"))
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");
    let read =
        |path: &str| serde_json::from_slice::<Value>(&fs::read(dir.join(path)).unwrap()).unwrap();
    let roles = &read("metrics.json")["roles"];
    assert_eq!(roles["counts"]["changed"], 3);
    assert_eq!(roles["counts"]["indirect_signatures"], 1);
    let (header, slots) = roles["arity"].as_object().unwrap().iter().next().unwrap();
    assert_eq!(slots, 2);
    let signature = format!(
        "<ROUTINE R{:X} (\"OPT\" L1 L2)",
        header.parse::<u32>().unwrap()
    );
    let source = String::from_utf8(result.stdout).unwrap();
    assert!(source.contains(&signature));

    let trial = Command::new(exe)
        .arg("roundtrip")
        .args([dir.join("corpus"), dir.join("trial")])
        .arg("--stories-only")
        .output()
        .unwrap();
    assert!(trial.status.success(), "{trial:?}");
    let report = read("trial/report.json");
    assert_eq!(
        report["games"]["pointers"]["recovered"]["roles"],
        roles["counts"]
    );
    assert_eq!(report["benchmark"]["total"]["exact"], 1);
    let output = dir.join("trial/pointers/recovered");
    assert_eq!(
        fs::read_to_string(output.join("recovered.zil")).unwrap(),
        source
    );
    let rebuilt = fs::read(output.join("recovered.z5")).unwrap();
    assert_eq!(zap::play(&rebuilt, ""), "42 42 42 0");
}
