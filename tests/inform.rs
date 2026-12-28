//! Rebuild the parser data emitted by Inform 6.
#[path = "common/zap.rs"]
mod zap;
use dezorkify::{Story, disassemble, zil};
use std::fs;

#[test]
#[ignore = "requires Inform 6, ZILF and ZAPF"]
fn parser_tables_and_dictionary_roles() {
    for version in [1, 2] {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let source = include_str!("fixtures/verbs.inf")
            .replace("Grammar__Version 2", &format!("Grammar__Version {version}"));
        fs::write(dir.join("verbs.inf"), source).unwrap();
        zap::tool(
            "inform6",
            &[
                if version == 2 { "-S" } else { "-~S" },
                "-w",
                "-v5",
                "verbs.inf",
                "verbs.z5",
            ],
            dir,
        );
        let story = Story::new(fs::read(dir.join("verbs.z5")).unwrap()).unwrap();
        let source = zil(&story, &disassemble(&story, &[], true)).unwrap();
        assert!(source.contains("<CONSTANT IF-VERBS"), "{source}");
        if version == 2 {
            assert!(source.contains("<GET 0 2>"));
        }
        fs::write(dir.join("game.zil"), &source).unwrap();
        zap::tool("zilf", &["game.zil"], dir);
        let rebuilt = fs::read(dir.join("game.z5")).unwrap();
        for bytes in [story.bytes(), &rebuilt] {
            assert_eq!(
                zap::play(bytes, "brush with location\n"),
                "method verb noun grammar action prep\n",
                "{source}"
            );
        }
    }
}

#[test]
#[ignore = "requires Inform 6, ZILF and ZAPF"]
fn rulebook_dispatch_with_overlapping_global() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    fs::write(dir.join("rules.inf"), include_str!("fixtures/rules.inf")).unwrap();
    zap::tool(
        "inform6",
        &["-~S", "-w", "-v5", "rules.inf", "rules.z5"],
        dir,
    );
    let mut bytes = fs::read(dir.join("rules.z5")).unwrap();
    // An unrelated global coincides with the low byte of the first pointer.
    let global = usize::from(u16::from_be_bytes([bytes[12], bytes[13]]));
    let base = u16::from_be_bytes([bytes[global], bytes[global + 1]]);
    bytes[global..global + 2].copy_from_slice(&(base + 1).to_be_bytes());
    let story = Story::new(bytes).unwrap();
    fs::write(dir.join("alias.z5"), story.bytes()).unwrap();
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_dezorkify"))
        .current_dir(dir)
        .args(["zil", "--experimental-inform", "alias.z5"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let source = String::from_utf8(output.stdout).unwrap();
    assert!(source.contains(&format!("<CONSTANT T{base:X} <TABLE T")));
    fs::write(dir.join("game.zil"), source).unwrap();
    zap::tool("zilf", &["game.zil"], dir);
    let rebuilt = fs::read(dir.join("game.z5")).unwrap();
    for input in [story.bytes(), &rebuilt] {
        assert_eq!(zap::play(input, ""), "awake rest awake rest awake ");
    }
}
