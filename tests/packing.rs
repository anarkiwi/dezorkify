//! Verify shared print literals and ZSCII mappings through both compilers.
#[path = "common/zap.rs"]
mod zap;
use dezorkify::Story;
use std::{fs, process::Command};

#[test]
#[ignore = "requires Inform 6, ZILF and ZAPF"]
fn shared_text_with_custom_alphabet() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let input = r#"
Zcharacter table + '@{0416}' '@{044F}';
Zcharacter "@{0416}@{044F}cdefghijklmnopqrstuvwxyz" "ABCDEFGHIJKLMNOPQRSTUVWXYZ" "0123456789.,!?_#'/*-:()";
[ Main;
    print "@{0416}@{044F} little stone cottage on the hill^";
    print "@{0416}@{044F} little stone cottage on the hill^";
    print "@{0416}@{044F}^";
    @quit;
];
"#;
    fs::write(root.join("test.inf"), input).unwrap();
    zap::tool(
        "inform6",
        &["-~S", "-w", "-v5", "test.inf", "test.z5"],
        root,
    );
    let story = Story::new(fs::read(root.join("test.z5")).unwrap()).unwrap();
    let case = root.join("corpus/packed");
    fs::create_dir_all(&case).unwrap();
    fs::write(case.join("input.z5"), story.bytes()).unwrap();
    fs::write(root.join("corpus/play.txt"), "look\n").unwrap();
    let run = Command::new(env!("CARGO_BIN_EXE_dezorkify"))
        .current_dir(root)
        .env("DOTNET_SYSTEM_GLOBALIZATION_INVARIANT", "1")
        .args([
            "roundtrip",
            "--stories-only",
            "--experimental-inform",
            "--seeds",
            "1",
            "corpus",
            "result",
        ])
        .output()
        .unwrap();
    assert!(run.status.success(), "{run:?}");
    let recovered = root.join("result/packed/recovered");
    let source = fs::read_to_string(recovered.join("recovered.zil")).unwrap();
    assert_eq!(
        source.matches("little stone cottage").count(),
        1,
        "{source}"
    );
    let game = Story::new(fs::read(recovered.join("recovered.z5")).unwrap()).unwrap();
    assert_eq!(game.layout().abbreviations, 0);
    for s in [&story, &game] {
        assert_eq!(
            zap::play(s.bytes(), ""),
            "Жя little stone cottage on the hill\nЖя little stone cottage on the hill\nЖя\n"
        );
    }
    let alphabet = |s: &Story| {
        let at = s.layout().alphabet as usize;
        [&s.bytes()[at..at + 52], &s.bytes()[at + 54..at + 78]].concat()
    };
    assert_eq!(alphabet(&story), alphabet(&game));
    let unicode = |s: &Story| {
        let at = s.layout().unicode as usize;
        let size = usize::from(s.bytes()[at]) * 2;
        s.bytes()[at..=at + size].to_vec()
    };
    assert_eq!(unicode(&story), unicode(&game));
}
