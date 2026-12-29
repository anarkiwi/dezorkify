//! Recovery under repeated invocation and changing assumptions.
use super::{Module, Story, mlir_opt, output, play};
use std::fs;

#[test]
fn weakening_assumptions_replaces_old_annotations() {
    let solve = |file: &std::path::Path, pipeline: &str| {
        output(
            mlir_opt()
                .arg(file)
                .arg("--split-input-file")
                .arg(format!("--pass-pipeline=builtin.module({pipeline})")),
        )
    };
    let input = std::path::Path::new("mlir/tests/basis.mlir");
    let weak = "z-analyze{assume=FOUND}";
    let fresh = solve(input, weak);
    let previous = "z-analyze{globals=true basis=true}";
    let strong = solve(input, previous);
    assert_ne!(strong, fresh);
    assert_eq!(solve(input, &format!("{previous},{weak}")), fresh);
    // Reparse the annotated IR without any preserved analyses.
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let stale = dir.path().join("annotated.mlir");
    fs::write(&stale, strong).unwrap();
    assert_eq!(solve(&stale, weak), fresh);
}

#[test]
fn recovery_is_repeatable() {
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let path = |name: &str| dir.path().join(name);
    let story = Story::new(play::compile("rules", 5)).unwrap();
    let text = Module::new(&story, &[], false).text;
    assert!(text.contains("memref.alloca"));
    fs::write(path("rules.mlir"), text).unwrap();
    let pass = |file: &str, flags: &str| {
        format!(
            "z-recover{{facts={} closed=true trace=true {flags}}}",
            path(file).display()
        )
    };
    let first = pass("first", "");
    let cached = pass("cached", "");
    let second = pass("second", "reverse=true");
    let weaker = pass("weaker", "without=ALL globals=false");
    let run = |pipeline: &str, serial: bool| {
        let mut cmd = mlir_opt();
        if serial {
            cmd.arg("--mlir-disable-threading");
        }
        let result = cmd
            .arg(path("rules.mlir"))
            .arg(format!("--pass-pipeline=builtin.module({pipeline})"))
            .output()
            .unwrap();
        let log = String::from_utf8(result.stderr).unwrap();
        assert!(result.status.success(), "{log}");
        assert!(
            !String::from_utf8(result.stdout)
                .unwrap()
                .contains("memref.alloca")
        );
        log
    };
    let read = |name| fs::read(path(name)).unwrap();
    run(&first, true);
    let standalone = format!(
        "z-analyze{{globals=true basis=true closed=true trace=true facts={}}}",
        path("plain").display()
    );
    let log = run(
        &format!("func.func(mem2reg),{standalone},{cached},{standalone}"),
        false,
    );
    assert_eq!(log.matches("solution=reused").count(), 2, "{log}");
    assert_eq!(read("first"), read("cached"));
    let recovered: serde_json::Value = serde_json::from_slice(&read("cached")).unwrap();
    let plain: serde_json::Value = serde_json::from_slice(&read("plain")).unwrap();
    assert!(plain.get("roles").is_none());
    assert!(!recovered["roles"].as_array().unwrap().is_empty());
    for key in [
        "options", "values", "facts", "routines", "globals", "assumes", "without",
    ] {
        assert_eq!(plain[key], recovered[key], "{key}");
    }
    let original = dezorkify::Facts::read(&read("first"), &story).unwrap();
    let pc = original
        .operations()
        .find(|op| !op.assumes().is_empty())
        .unwrap()
        .pc;
    let flags = format!("open={pc} reverse=true");
    let opened = pass("opened", &flags);
    let log = run(
        &format!("{first},{cached},{second},{opened},{weaker}"),
        false,
    );
    assert_eq!(log.matches("solution=reused").count(), 1, "{log}");
    assert_eq!(log.matches("roles=reused").count(), 1, "{log}");
    assert!(log.contains("structure=reused"), "{log}");
    assert!(log.contains("z-analyze changed=0\n"), "{log}");
    assert_eq!(read("first"), read("cached"));
    assert_eq!(read("first"), read("second"));
    let serial = pass("serial", &flags);
    run(&serial, true);
    assert_eq!(read("opened"), read("serial"));
    let opened = dezorkify::Facts::read(&read("opened"), &story).unwrap();
    assert!(opened.at(pc).all(|op| op.assumes().is_empty()));
    let serial = pass("serial", "without=ALL globals=false");
    run(&serial, true);
    assert_eq!(read("weaker"), read("serial"));
    let weak: serde_json::Value = serde_json::from_slice(&read("weaker")).unwrap();
    assert_eq!(weak["options"]["assume"], serde_json::json!(["FOUND"]));
    assert_eq!(weak["options"]["basis"], false);
    assert!(weak.get("globals").is_none());
    assert!(weak.get("without").is_none());
}

#[test]
fn widening_preserves_the_strict_bound_between_mutually_growing_counters() {
    for reverse in [false, true] {
        let result = mlir_opt()
            .arg("mlir/tests/feedback.mlir")
            .arg(format!(
                "--pass-pipeline=builtin.module(z-analyze{{trace=true reverse={reverse}}})"
            ))
            .output()
            .unwrap();
        let log = String::from_utf8(result.stderr).unwrap();
        assert!(result.status.success(), "{log}");
        let visits: usize = log
            .split_whitespace()
            .find_map(|field| field.strip_prefix("visits="))
            .unwrap()
            .parse()
            .unwrap();
        assert!(visits < i16::MAX as usize, "{log}");
        let text = String::from_utf8(result.stdout).unwrap();
        assert!(
            text.lines()
                .any(|l| l.contains("z.set 16,") && l.contains("#z.range<1 to 32767 by 1>")),
            "{text}"
        );
    }
}
