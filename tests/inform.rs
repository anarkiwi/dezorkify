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
