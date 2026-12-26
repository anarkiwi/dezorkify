//! One program compiled for every version, against `txd` and against what its source says.
mod common;
use common::{VERSIONS, addresses, compare, fixture, json, open};
use serde_json::{Value, json};
use std::process::Command;

fn object<'a>(info: &'a Value, name: &str) -> &'a Value {
    let objects = info["objects"].as_array().unwrap();
    objects.iter().find(|o| o["name"] == name).unwrap()
}

#[test]
fn instructions_agree_with_txd() {
    for version in VERSIONS.filter(|&v| v != 7) {
        let (_dir, path) = fixture(version);
        let (count, absent) = compare(&path);
        assert!(
            absent.is_empty(),
            "version {version}: {absent:x?} of {count}"
        );
    }
}

/// The source compiles to the same instructions with other packed addresses. The library routines
/// that Inform adds after those of the source differ.
#[test]
fn version_7_decodes_like_version_8() {
    let shape = |version| {
        let (_dir, path) = fixture(version);
        let report = json("disasm", &path, &[]);
        assert_eq!(report["errors"], json!([]));
        let routines = report["routines"].as_array().unwrap().clone();
        let shape = |r: &Value| {
            let base = r["entry"].as_u64().unwrap();
            let code = r["code"].as_array().unwrap().iter();
            code.map(|i| {
                let to = &i["branch"]["to"];
                let to = to.as_u64().map_or(to.clone(), |a| json!(a - base));
                let at = i["pc"].as_u64().unwrap() - base;
                json!([at, i["op"], i["store"], to, i["text"], i["call"].is_null()])
            })
            .collect::<Vec<_>>()
        };
        let source = include_str!("fixtures/all.inf");
        let count = source.lines().filter(|l| l.starts_with('[')).count();
        assert!(routines.len() > count);
        routines[..=count].iter().map(shape).collect::<Vec<_>>()
    };
    assert_eq!(shape(7), shape(8));
}

#[test]
fn every_routine_of_the_source_is_found() {
    for version in VERSIONS {
        let (_dir, path) = fixture(version);
        let report = json("disasm", &path, &[]);
        let all = report["routines"].as_array().unwrap();
        let names: Vec<_> = all
            .iter()
            .flat_map(|r| r["code"].as_array().unwrap())
            .map(|i| i["op"].as_str().unwrap())
            .collect();
        for (first, name) in [
            (3, "test_attr"),
            (3, "random"),
            (4, "scan_table"),
            (5, "copy_table"),
            (5, "print_unicode"),
            (5, "set_true_colour"),
            (5, "piracy"),
        ] {
            assert_eq!(names.contains(&name), version >= first, "{version} {name}");
        }
        for name in ["buffer_screen", "make_menu", "push_stack"] {
            assert_eq!(names.contains(&name), version == 6, "{version} {name}");
        }
        let unresolved = report["unresolved"].as_array().unwrap();
        assert!(!unresolved.is_empty(), "version {version}");
        let decoded = addresses(&report, Some("decoded"));
        assert!(decoded.contains(&(report["initial_pc"].as_u64().unwrap() as u32)));
        let plain = json("disasm", &path, &["--no-sweep"]);
        assert_eq!(addresses(&plain, None), decoded, "version {version}");
        let candidates = addresses(&report, Some("candidate"));
        assert!(!candidates.is_empty(), "version {version}");
    }
}

/// A routine is a block of instructions that follow each other, and all links lead to one.
#[test]
fn reports_are_consistent() {
    for version in VERSIONS {
        let (_dir, path) = fixture(version);
        let (story, report) = (open(&path), json("disasm", &path, &[]));
        let known = addresses(&report, None);
        let bases: Vec<_> = report["routines"].as_array().unwrap().iter().collect();
        for r in &bases {
            let code = r["code"].as_array().unwrap();
            assert_eq!(code[0]["pc"], r["entry"]);
            for pair in code.windows(2) {
                assert!(pair[0]["next"].as_u64() <= pair[1]["pc"].as_u64());
            }
            for i in code {
                let pc = i["pc"].as_u64().unwrap() as u32;
                let insn = story.decode(pc).unwrap();
                assert_eq!(i["next"], insn.next);
                assert_eq!(i["op"], insn.op.name());
                for to in i["successors"].as_array().unwrap() {
                    assert!(known.contains(&(to.as_u64().unwrap() as u32)), "{i}");
                }
                if let Some(to) = i["call"].as_u64() {
                    assert!(bases.iter().any(|r| r["address"] == to), "{i}");
                    let users = &report["xrefs"]["routines"][to.to_string()];
                    assert!(users.as_array().unwrap().contains(&json!(pc)));
                }
            }
        }
    }
}

#[test]
fn text_of_the_source() {
    for version in VERSIONS {
        let (_dir, path) = fixture(version);
        let report = json("disasm", &path, &[]);
        let all = report["routines"].as_array().unwrap();
        let texts: Vec<_> = all
            .iter()
            .flat_map(|r| r["code"].as_array().unwrap())
            .filter_map(|i| i["text"].as_str())
            .collect();
        let line = "Plain, UPPER 0123 é @ and the lamp.\n";
        for expected in ["tail", "never\n", line] {
            assert!(texts.contains(&expected), "version {version}: {texts:?}");
        }
    }
}

#[test]
fn objects_and_words_of_the_source() {
    for version in VERSIONS {
        let (_dir, path) = fixture(version);
        let info = json("info", &path, &[]);
        assert_eq!(info["version"], version);
        let sum = &info["checksum"];
        assert_eq!(sum["header"], sum["computed"], "version {version}");
        let [room, lamp, rest, gem] =
            ["The Round Room", "brass lamp", "box", "gem"].map(|n| object(&info, n));
        assert_eq!(room["parent"], 0);
        assert_eq!(room["child"], lamp["id"]);
        assert_eq!(lamp["parent"], room["id"]);
        assert_eq!(lamp["sibling"], rest["id"]);
        assert_eq!(gem["parent"], rest["id"]);
        assert_eq!(room["attributes"], json!([0]));
        assert_eq!(rest["attributes"], json!([1]));
        let data = |o: &Value| -> Vec<Value> {
            let all = o["properties"].as_array().unwrap();
            all.iter().map(|p| p["data"].clone()).collect()
        };
        assert!(data(lamp).contains(&json!([0, 5])));
        assert!(data(rest).contains(&json!([0, 1, 0, 2])));
        assert!(data(rest).contains(&json!([0, 1, 0, 2, 0, 3, 0, 4])));
        let words = info["dictionary"].as_array().unwrap();
        let words: Vec<_> = words.iter().map(|w| w["text"].as_str().unwrap()).collect();
        let long = if version == 3 { "lanter" } else { "lantern" };
        assert_eq!(words, ["brass", "gem", "lamp", long]);
    }
}

#[test]
fn command_line() {
    let (_dir, path) = fixture(5);
    let run = |args: &[&str]| {
        let program = env!("CARGO_BIN_EXE_dezorkify");
        Command::new(program).args(args).output().unwrap()
    };
    let path = path.to_str().unwrap();
    let text = String::from_utf8(run(&["disasm", path]).stdout).unwrap();
    assert!(text.contains("print_unicode") && text.contains("and the lamp."));
    let dot = String::from_utf8(run(&["disasm", path, "--dot"]).stdout).unwrap();
    assert!(dot.starts_with("digraph") && dot.contains("style=dashed"));
    let info = String::from_utf8(run(&["info", path]).stdout).unwrap();
    assert!(info.contains("The Round Room") && info.contains("lantern"));
    let bad = run(&["disasm", "tests/fixtures/all.inf", "--json"]);
    assert_eq!(bad.status.code(), Some(1));
    assert!(bad.stdout.is_empty());
    assert_eq!(String::from_utf8(bad.stderr).unwrap().lines().count(), 1);
}
