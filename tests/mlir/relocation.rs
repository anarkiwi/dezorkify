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
    let plugin = std::path::PathBuf::from(std::env::var_os("Z_PLUGIN").unwrap())
        .canonicalize()
        .unwrap();
    let manifest = fs::read_to_string(plugin.with_extension("json")).unwrap();
    let stale = dir.join("stale.so");
    fs::write(&stale, b"not an MLIR plugin").unwrap();
    fs::write(
        stale.with_extension("json"),
        manifest.replace(plugin.to_str().unwrap(), stale.to_str().unwrap()),
    )
    .unwrap();
    fs::write(dir.join("other.so"), b"unrelated").unwrap();
    fs::write(dir.join("other.json"), manifest).unwrap();
    for (file, diagnostic) in [
        ("missing.so", "cannot locate Z_PLUGIN"),
        ("stale.so", "has changed"),
        (
            "other.so",
            "expected local LLVM 22 and the selected Z_PLUGIN",
        ),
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
        .env("PATH", dir)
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

#[test]
fn emission_plans_only_choose_available_initializer_forms() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let game = dir.join("corpus/pointers");
    fs::create_dir_all(&game).unwrap();
    let story = Story::new(play::compile("addresses", 5)).unwrap();
    fs::write(game.join("input.z5"), story.bytes()).unwrap();
    fs::write(dir.join("corpus/start.txt"), "").unwrap();
    let run = |name: &str, choice: Option<(String, &str)>| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_dezorkify"));
        cmd.arg("roundtrip")
            .args([dir.join("corpus"), dir.join(name)])
            .args(["--stories-only", "--record-mlir", "--seeds", "1"]);
        if let Some((address, key)) = choice {
            let path = dir.join("plan.json");
            let plan =
                serde_json::json!({"pointers":{"sha256": story.sha256(), "choices":{address:key}}});
            fs::write(&path, plan.to_string()).unwrap();
            cmd.arg("--emission-plan").arg(path);
        }
        cmd.output().unwrap()
    };
    let metrics = |name: &str| {
        let path = dir.join(name).join("pointers/recovered/metrics.json");
        serde_json::from_slice::<Value>(&fs::read(path).unwrap()).unwrap()
    };
    let control = run("control", None);
    assert!(control.status.success(), "{control:?}");
    let original = metrics("control");
    let sites = original["roles"]["sites"].as_array().unwrap();
    let i = sites
        .iter()
        .position(|site| site["selected"] == "table" && site["candidate"] != site["original"])
        .unwrap();
    let site = &sites[i];
    assert_eq!(site["forms"]["table"], site["candidate"]);
    assert_eq!(site["forms"]["numeric"], site["word"].to_string());
    assert_eq!(site["sources"][0]["span"]["width"], 2);
    let address = site["address"].to_string();
    let edited = run("edited", Some((address.clone(), "numeric")));
    assert!(edited.status.success(), "{edited:?}");
    assert_eq!(
        metrics("edited")["roles"]["sites"][i]["selected"],
        "numeric"
    );
    let zil =
        |name: &str| fs::read(dir.join(name).join("pointers/recovered/recovered.zil")).unwrap();
    assert_ne!(zil("edited"), zil("control"));
    for (tag, addr, key) in [
        ("bad_form", address, "<QUIT>"),
        ("bad_address", "0".into(), "numeric"),
    ] {
        let bad = run(tag, Some((addr, key)));
        assert!(!bad.status.success(), "{bad:?}");
        assert!(
            !dir.join(tag)
                .join("pointers/recovered/recovered.zil")
                .exists()
        );
    }
}
