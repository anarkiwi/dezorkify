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
    let story = dezorkify::Story::new(zap::compile("lamp")).unwrap();
    let lamp_id = story
        .objects()
        .unwrap()
        .into_iter()
        .find(|o| o.name == "brass lamp")
        .unwrap()
        .id;
    fs::write(game.join("input.z3"), story.bytes()).unwrap();
    fs::write(game.join("root"), "game.zil\n").unwrap();
    fs::write(game.join("source/game.zil"), "<ROUTINE GO (").unwrap();
    fs::write(
        game.join("assisted/game.zil"),
        include_str!("fixtures/lamp.zil")
            .replace("The lamp is on.", "Lit.")
            .replace(
                "<SETG HERE ,CELLAR>",
                "<SETG HERE ,CELLAR> <FCLEAR ,LAMP ,TAKEN>",
            ),
    )
    .unwrap();
    fs::write(dir.join("corpus/light.txt"), zap::LAMP).unwrap();
    fs::create_dir(game.join("scripts")).unwrap();
    fs::write(game.join("scripts/look.txt"), "look\nquit\n").unwrap();
    let cache = dir.join("build-cache");
    let run = |name: &str, args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_dezorkify"))
            .current_dir(dir)
            .env("DEZORKIFY_ZILF_CACHE", &cache)
            .env("DOTNET_SYSTEM_GLOBALIZATION_INVARIANT", "1")
            .args(["roundtrip", "corpus", name, "--seeds", "1,2"])
            .args(args)
            .output()
            .unwrap()
    };
    let report = |name: &str| -> Value {
        serde_json::from_slice(&fs::read(dir.join(name).join("report.json")).unwrap()).unwrap()
    };
    let quick = run("quality", &["--quality-only"]);
    assert!(quick.status.success(), "{quick:?}");
    let result = report("quality");
    let quality = &result["games"]["lamp"]["recovered"]["quality"];
    assert!(quality["replay"].is_null());
    assert_eq!(quality["performance"]["under_limit"], true);
    assert_eq!(result["ratchet"]["deadline"]["lamp"], 0);
    assert_eq!(result["ratchet"]["higher"]["lamp"], 0);
    assert_eq!(result["ratchet"]["higher"]["lamp/named_routines"], 0);
    assert_eq!(result["ratchet"]["lower"]["lamp"]["unresolved_actions"], 0);
    assert_eq!(quality["emission"]["dispatcher"]["object_arguments"], 0);
    let scan = Command::new(env!("CARGO_BIN_EXE_dezorkify"))
        .current_dir(dir)
        .args([
            "zil-metrics",
            "quality/lamp/recovered/recovered.zil",
            "--original",
            "corpus/lamp/source",
        ])
        .output()
        .unwrap();
    assert!(scan.status.success(), "{scan:?}");
    assert_eq!(
        serde_json::from_slice::<Value>(&scan.stdout).unwrap()["quality"]["zil"],
        quality["zil"]
    );
    let next = run(
        "next",
        &["--quality-only", "--baseline", "quality/report.json"],
    );
    assert!(next.status.success(), "{next:?}");
    let compared = report("next");
    assert_eq!(
        compared["games"]["lamp"]["recovered"]["quality"]["zil"]["three_way"]["count"],
        0
    );
    fs::write(dir.join("bad.json"), "{}").unwrap();
    assert!(
        !run("bad", &["--quality-only", "--baseline", "bad.json"])
            .status
            .success()
    );
    let first = run("first", &[]);
    assert!(first.status.success(), "{first:?}");
    let hits = |out: &std::process::Output| {
        String::from_utf8_lossy(&out.stderr)
            .matches("ZILF cache hit")
            .count()
    };
    assert_eq!(hits(&first), 0);
    let mut baseline = report("first");
    assert_eq!(baseline["summary"]["recovered"]["object_state_passed"], 4);
    let lamp = &mut baseline["games"]["lamp"];
    let execution = &lamp["execution"];
    assert!(execution["routines"]["hit"].as_u64().unwrap() > 1);
    assert!(
        execution["blocks"]["hit"].as_u64().unwrap()
            > execution["routines"]["hit"].as_u64().unwrap()
    );
    assert!(execution["branch_outcomes"]["hit"].as_u64().unwrap() > 0);
    assert_eq!(execution["undecoded"], serde_json::json!([]));
    assert_eq!(lamp["control"]["built"], false);
    let assisted = &lamp["assisted_control"];
    assert_eq!(assisted["built"], true);
    assert_eq!(assisted["runs"]["light:1"]["pass"], false);
    assert_eq!(assisted["runs"]["look:1"]["pass"], true);
    assert_eq!(
        assisted["runs"]["look:1"]["objects"]["first"]["object"],
        lamp_id
    );
    let recovered = &lamp["recovered"];
    assert_eq!(recovered["built"], true);
    assert_eq!(quality["zil"], recovered["quality"]["zil"]);
    assert_eq!(recovered["quality"]["replay"]["runs"], recovered["runs"]);
    assert_eq!(
        recovered["quality"]["bytecode"]["comparison"],
        recovered["comparison"]
    );
    assert_eq!(recovered["versus_control"]["light:1"]["pass"], false);
    assert_eq!(recovered["objects"]["names"]["f1"], 1.0);
    let runs = recovered["runs"].as_object().unwrap();
    assert_eq!(runs.len(), 4);
    assert!(runs.values().all(|r| r["pass"] == true));
    assert!(assisted["comparison"]["same"].as_u64().unwrap() > 0);

    lamp["control"] = assisted.clone();
    fs::write(
        dir.join("first/expected.json"),
        serde_json::to_vec(&baseline).unwrap(),
    )
    .unwrap();
    let changed = run("changed", &["--baseline", "first/expected.json"]);
    assert!(!changed.status.success());
    assert_eq!(hits(&changed), 2);
    for file in ["build.log", "recovered.zap", "recovered.z3"] {
        let bytes = |run: &str| fs::read(dir.join(run).join("lamp/recovered").join(file)).unwrap();
        assert_eq!(bytes("first"), bytes("changed"));
    }
    let result = report("changed");
    assert_eq!(
        result["games"]["lamp"]["recovered"]["quality"]["changes"],
        0
    );
    let regressions = result["regressions"].as_array().unwrap();
    assert!(regressions.iter().any(|r| {
        let message = r.as_str().unwrap();
        message.contains("lamp") && message.contains("control")
    }));

    fs::write(game.join("scripts/look.txt"), "quit\n").unwrap();
    let incompatible = run("new-input", &["--baseline", "first/report.json"]);
    assert!(!incompatible.status.success());
    assert!(String::from_utf8_lossy(&incompatible.stderr).contains("incompatible baseline"));

    let cached_story = fs::read_dir(&cache)
        .unwrap()
        .map(|e| e.unwrap().path().join("build/outputs/recovered.z3"))
        .find(|p| p.is_file())
        .unwrap();
    fs::write(&cached_story, b"damaged").unwrap();
    let repaired = run("repaired", &[]);
    assert!(repaired.status.success(), "{repaired:?}");
    assert_eq!(hits(&repaired), 1);
    assert_eq!(
        fs::read(&cached_story).unwrap(),
        fs::read(dir.join("first/lamp/recovered/recovered.z3")).unwrap()
    );
    fs::write(game.join("assisted/extra.zil"), ";new input").unwrap();
    let edited = run("edited", &[]);
    assert!(edited.status.success(), "{edited:?}");
    assert_eq!(hits(&edited), 1);
    let uncached = run("uncached", &["--no-zilf-cache", "--stories-only"]);
    assert!(uncached.status.success(), "{uncached:?}");
    assert_eq!(hits(&uncached), 0);
    assert_eq!(
        report("edited")["games"]["lamp"]["recovered"]["runs"],
        report("uncached")["games"]["lamp"]["recovered"]["runs"]
    );
}

#[test]
#[ignore = "requires ZILF and ZAPF"]
fn binaries_without_sources() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let corpus = dir.join("corpus");
    fs::create_dir_all(corpus.join("lamp")).unwrap();
    fs::create_dir(corpus.join("truncated")).unwrap();
    fs::write(corpus.join("look.txt"), "look\nquit\n").unwrap();
    let bytes = zap::compile("lamp");
    fs::write(corpus.join("lamp/input.z3"), &bytes).unwrap();
    fs::write(corpus.join("truncated/input.z3"), &bytes[..32]).unwrap();

    let run = |name: &str, args: &[&str]| -> Value {
        let output = Command::new(env!("CARGO_BIN_EXE_dezorkify"))
            .current_dir(dir)
            .env("DOTNET_SYSTEM_GLOBALIZATION_INVARIANT", "1")
            .args([
                "roundtrip",
                "corpus",
                name,
                "--stories-only",
                "--seeds",
                "1",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        serde_json::from_slice(&fs::read(dir.join(name).join("report.json")).unwrap()).unwrap()
    };

    let report = run("first", &[]);
    assert_eq!(report["config"]["stories_only"], true);
    assert!(report["summary"].get("control").is_none());
    assert!(report["games"]["truncated"]["archive_error"].is_string());
    assert_eq!(report["summary"]["archive"]["games"], 2);
    assert_eq!(report["summary"]["archive"]["loaded"], 1);
    assert_eq!(report["summary"]["archive"]["valid"], 1);
    assert_eq!(report["summary"]["recovered"]["emitted"], 1);
    assert_eq!(report["summary"]["recovered"]["total"], 2);
    assert_eq!(report["summary"]["recovered"]["passed"], 1);
    let lamp = &report["games"]["lamp"];
    assert!(lamp.get("control").is_none());
    assert!(lamp["recovered"].get("source").is_none());
    assert_eq!(lamp["recovered"]["runs"]["look:1"]["pass"], true);

    let limited = run("limited", &["--budget", "1"]);
    assert_eq!(
        limited["games"]["lamp"]["archive_failures"]["look:1"],
        "budget"
    );
    assert_eq!(limited["games"]["lamp"]["recovered"]["built"], true);
    assert_eq!(limited["summary"]["recovered"]["passed"], 0);
    assert_eq!(limited["summary"]["recovered"]["object_state_passed"], 0);

    let mut changed = bytes;
    changed[18..24].copy_from_slice(b"930711");
    fs::write(corpus.join("lamp/input.z3"), changed).unwrap();
    run("serial", &[]);
    let rebuilt = fs::read(dir.join("serial/lamp/recovered/recovered.z3")).unwrap();
    assert_eq!(&rebuilt[18..24], b"930711");
}

#[test]
fn ifarchive_manifest_has_unique_titles_and_stories() {
    use std::collections::BTreeSet;
    let mut ids = BTreeSet::new();
    let mut hashes = BTreeSet::new();
    for row in include_str!("ifarchive.tsv").lines() {
        let fields: Vec<_> = row.split('\t').collect();
        let [id, language, path, sha] = fields.as_slice() else {
            panic!("invalid manifest row: {row}");
        };
        assert!(!language.is_empty() && !path.contains(".."));
        assert!(id.bytes().all(|c| c.is_ascii_alphanumeric()) && ids.insert(*id));
        assert_eq!(sha.len(), 64);
        assert!(sha.bytes().all(|c| c.is_ascii_hexdigit()) && hashes.insert(*sha));
    }
    assert!(ids.len() >= 300);
}

#[test]
#[ignore = "requires Inform 6, ZILF and ZAPF"]
fn cached_inform_game() {
    use sha2::{Digest, Sha256};
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    for sub in ["tests", "tools", "cache"] {
        fs::create_dir(dir.join(sub)).unwrap();
    }
    fs::copy("tools/ifarchive.sh", dir.join("tools/ifarchive.sh")).unwrap();
    let story = dir.join("cache/search.z3");
    assert!(
        Command::new("inform6")
            .args(["-w", "-~S", "-v3", "tests/fixtures/search.inf"])
            .arg(&story)
            .status()
            .unwrap()
            .success()
    );
    let hash = Sha256::digest(fs::read(&story).unwrap());
    let sha = hash.iter().map(|b| format!("{b:02x}")).collect::<String>();
    fs::write(
        dir.join("tests/ifarchive.tsv"),
        format!("search\tenglish\tsearch.z3\t{sha}\n"),
    )
    .unwrap();
    let prepare = |dest: &str| {
        Command::new("bash")
            .current_dir(dir)
            .env("IFARCHIVE_CACHE", dir.join("cache"))
            .args(["tools/ifarchive.sh", dest])
            .output()
            .unwrap()
    };
    assert!(prepare("corpus").status.success());
    fs::write(dir.join("corpus/long.txt"), "é".repeat(128)).unwrap();
    fs::write(story, b"damaged").unwrap();
    assert!(!prepare("bad").status.success());
    assert!(!dir.join("bad").exists());
    let run = Command::new(env!("CARGO_BIN_EXE_dezorkify"))
        .current_dir(dir)
        .env("DOTNET_SYSTEM_GLOBALIZATION_INVARIANT", "1")
        .args([
            "roundtrip",
            "--stories-only",
            "--seeds",
            "1",
            "corpus",
            "result",
        ])
        .output()
        .unwrap();
    assert!(run.status.success(), "{run:?}");
    let report: Value = serde_json::from_slice(&run.stdout).unwrap();
    assert_eq!(report["recovered"]["passed"], 3);
    assert_eq!(report["recovered"]["object_state_passed"], 3);
}

#[test]
#[ignore = "requires ZILF, ZAPF and MLIR"]
fn pass_schedules_keep_native_evidence() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fs::create_dir_all(root.join("games/lamp")).unwrap();
    fs::write(root.join("games/lamp/input.z3"), zap::compile("lamp")).unwrap();
    fs::write(root.join("games/start.txt"), "").unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_dezorkify"))
        .current_dir(root)
        .args([
            "roundtrip",
            "games",
            "results",
            "--stories-only",
            "--seeds",
            "1",
            "--pass",
            "mem2reg",
            "--pass",
            "mem2reg",
            "--record-mlir",
        ])
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");
    let read = |name: &str| {
        serde_json::from_slice::<Value>(&fs::read(root.join("results").join(name)).unwrap())
            .unwrap()
    };
    let report = read("report.json");
    assert_eq!(
        report["pipeline"]["prefix"],
        "func.func(mem2reg),func.func(mem2reg)"
    );
    assert!(
        report["games"]["lamp"]["recovered"]["mlir"]["instructions"]
            .as_u64()
            .unwrap()
            > 0
    );
    let profile = &report["games"]["lamp"]["recovered"]["mlir"];
    assert!(profile["accesses"].as_u64().unwrap() >= 2);
    assert_eq!(profile["unrestricted_bases"], 0);
    assert_eq!(profile["unrestricted_indices"], 0);
    assert_eq!(profile["unrestricted"], 0);
    assert!(read("lamp/recovered/solve.json").is_array());
    assert!(read("lamp/recovered/passes.json").is_array());
    assert!(read("lamp/recovered/facts.json")["routines"][0]["flow"].is_array());
}
