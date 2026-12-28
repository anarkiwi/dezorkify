//! Regression checks for the original-source and decompiler builds.
#[path = "common/zap.rs"]
mod zap;
use serde_json::Value;
use std::{fs, process::Command};

#[test]
#[ignore = "requires ZILF and ZAPF"]
fn replay_and_gate() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let game = dir.join("corpus/lamp");
    fs::create_dir_all(game.join("source")).unwrap();
    fs::create_dir(game.join("assisted")).unwrap();
    fs::write(game.join("input.z3"), zap::compile("lamp")).unwrap();
    fs::write(game.join("root"), "game.zil\n").unwrap();
    fs::write(game.join("source/game.zil"), "<ROUTINE GO (").unwrap();
    fs::write(
        game.join("assisted/game.zil"),
        include_str!("fixtures/lamp.zil").replace("The lamp is on.", "Lit."),
    )
    .unwrap();
    fs::write(dir.join("corpus/light.txt"), zap::LAMP).unwrap();
    fs::write(dir.join("corpus/look.txt"), "look\nquit\n").unwrap();
    let run = |name: &str, args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_dezorkify"))
            .current_dir(dir)
            .env("DOTNET_SYSTEM_GLOBALIZATION_INVARIANT", "1")
            .args(["roundtrip", "corpus", name, "--seeds", "1,2"])
            .args(args)
            .output()
            .unwrap()
    };
    let report = |name: &str| -> Value {
        serde_json::from_slice(&fs::read(dir.join(name).join("report.json")).unwrap()).unwrap()
    };
    let first = run("first", &[]);
    assert!(first.status.success(), "{first:?}");
    let mut baseline = report("first");
    let lamp = &mut baseline["games"]["lamp"];
    assert_eq!(lamp["control"]["built"], false);
    let assisted = &lamp["assisted_control"];
    assert_eq!(assisted["built"], true);
    assert_eq!(assisted["runs"]["light:1"]["pass"], false);
    assert_eq!(assisted["runs"]["look:1"]["pass"], true);
    let recovered = &lamp["recovered"];
    assert_eq!(recovered["built"], true);
    assert_eq!(recovered["versus_control"]["light:1"]["pass"], false);
    assert_eq!(recovered["objects"]["names"]["f1"], 1.0);
    let runs = recovered["runs"].as_object().unwrap();
    assert_eq!(runs.len(), 4);
    assert!(runs.values().all(|r| r["pass"] == true));
    assert!(assisted["comparison"]["same"].as_u64().unwrap() > 0);

    lamp["control"] = assisted.clone();
    fs::write(
        dir.join("expected.json"),
        serde_json::to_vec(&baseline).unwrap(),
    )
    .unwrap();
    let changed = run("changed", &["--baseline", "expected.json"]);
    assert!(!changed.status.success());
    let result = report("changed");
    let regressions = result["regressions"].as_array().unwrap();
    assert!(regressions.iter().any(|r| {
        let message = r.as_str().unwrap();
        message.contains("lamp") && message.contains("control")
    }));

    fs::write(dir.join("corpus/look.txt"), "quit\n").unwrap();
    let incompatible = run("new-input", &["--baseline", "first/report.json"]);
    assert!(!incompatible.status.success());
    assert!(String::from_utf8_lossy(&incompatible.stderr).contains("incompatible baseline"));
}
