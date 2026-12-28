//! Verify that relaxed assembly remains distinct from direct ZIL recovery.
#[path = "common/make.rs"]
mod make;
#[path = "common/world.rs"]
mod world;
use serde_json::Value;
use std::{fs, process::Command};

#[test]
#[ignore = "requires ZILF and ZAPF"]
fn long_branch_replay() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let game = dir.join("stories/test");
    fs::create_dir_all(&game).unwrap();
    fs::write(dir.join("stories/play.txt"), "look\n").unwrap();
    let code = format!(
        "go(0)
        call_2s @run 1 -> sp
        print_num sp
        call_2s @run 0 -> sp
        print_num sp
        quit
        run(1)
        jz l1 ?body
        jump done
        body:
        {}
        done:
        ret g17",
        "inc 17\n".repeat(1 << 12)
    );
    let mut bytes = world::World {
        version: 5,
        code,
        texts: vec![],
        objects: vec![(0, vec![])],
        words: vec![("test", vec![0; 3])],
    }
    .story();
    bytes[18..24].copy_from_slice(b"012345");
    fs::write(game.join("input.z5"), bytes).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_dezorkify"))
        .current_dir(dir)
        .env("DOTNET_SYSTEM_GLOBALIZATION_INVARIANT", "1")
        .args([
            "roundtrip",
            "--stories-only",
            "--seeds",
            "1",
            "stories",
            "results",
        ])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let report: Value =
        serde_json::from_slice(&fs::read(dir.join("results/report.json")).unwrap()).unwrap();
    let case = &report["games"]["test"];
    assert_eq!(report["summary"]["recovered"]["built"], 0, "{case}");
    assert_eq!(case["recovered"]["branch_overflow"], true, "{case}");
    assert_eq!(report["summary"]["relaxed"]["built"], 1, "{case}");
    assert_eq!(report["summary"]["relaxed"]["passed"], 1);
    assert_eq!(case["relaxed"]["expanded_branches"], 1);
    assert_eq!(report["benchmark"]["total"]["exact"], 0);
}
