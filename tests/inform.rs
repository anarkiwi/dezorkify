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
                "method verb noun grammar action brush prep\n",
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
    let source = zil(&story, &disassemble(&story, &[], true)).unwrap();
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_dezorkify"))
        .current_dir(dir)
        .args(["zil", "--experimental-inform", "alias.z5"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    for source in [source, String::from_utf8(output.stdout).unwrap()] {
        assert!(source.contains(&format!("<CONSTANT T{base:X} <TABLE T")));
        fs::write(dir.join("game.zil"), source).unwrap();
        zap::tool("zilf", &["game.zil"], dir);
        let rebuilt = fs::read(dir.join("game.z5")).unwrap();
        assert_eq!(zap::play(&rebuilt, ""), zap::play(story.bytes(), ""));
        assert_eq!(zap::play(&rebuilt, ""), "awake rest awake rest awake ");
    }
}

#[test]
#[ignore = "requires Inform 6, ZILF and ZAPF"]
fn dictionary_word_aliases_common_and_individual_callbacks() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let compile = |template: &str, extra: usize| {
        let fixture = template.replace("xxx", &"x".repeat(3 + extra));
        fs::write(dir.join("callbacks.inf"), fixture).unwrap();
        zap::tool(
            "inform6",
            &["-~S", "-w", "-v5", "callbacks.inf", "callbacks.z5"],
            dir,
        );
        Story::new(fs::read(dir.join("callbacks.z5")).unwrap()).unwrap()
    };
    let addresses = |story: &Story| {
        let objects = story.objects().unwrap();
        let sign = objects.iter().find(|o| o.name == "Sign").unwrap();
        let property = |id| {
            let p = sign.properties.iter().find(|p| p.id == id).unwrap();
            u16::from_be_bytes(p.data.as_slice().try_into().unwrap())
        };
        let individual = usize::from(property(3));
        let data = &story.bytes()[individual + 3..individual + 5];
        assert_eq!(u16::from_be_bytes(data.try_into().unwrap()), property(4));
        (property(1), property(4))
    };
    let template = include_str!("fixtures/callbacks.inf");
    let indirect = template
        .replace("Property visit;", "Property visit; Property selector;")
        .replace("visit Callback", "selector visit, visit Callback")
        .replace("Sign.visit();", "key = Sign.selector; Sign.(key)();");
    let text = template
        .replace(
            "Property visit;",
            "Property visit; Constant Label = \"label\";",
        )
        .replace("visit Callback", "visit Label")
        .replace("inspect Callback", "inspect Label");
    for (fixture, expected) in [
        (template, "called called word\n"),
        (&indirect, "called called word\n"),
        (&text, "label\nlabel\nword\n"),
    ] {
        let (word, callback) = addresses(&compile(fixture, 0));
        // A V5 packed address advances by one for every two words of inline Z-text.
        let story = compile(fixture, usize::from(word - callback) * 6);
        assert_eq!(addresses(&story), (word, word));
        let source = zil(&story, &disassemble(&story, &[], true)).unwrap();
        assert!(source.contains(&format!("(PROP1 IFW-{word}-SIGN)")));
        fs::write(dir.join("game.zil"), source).unwrap();
        zap::tool("zilf", &["game.zil"], dir);
        let rebuilt = fs::read(dir.join("game.z5")).unwrap();
        for bytes in [story.bytes(), &rebuilt] {
            assert_eq!(zap::play(bytes, "sign\n"), expected);
        }
    }
}
