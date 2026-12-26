//! Published stories of `tests/stories.toml`, which pyfixturecache keeps, against `txd`.
mod common;
use std::{path::PathBuf, process::Command};

const MANIFEST: &str = "tests/stories.toml";

fn cached(id: &str) -> PathBuf {
    let run = Command::new("fixturecache")
        .args(["path", MANIFEST, id])
        .output()
        .expect("fixturecache is required");
    let path = String::from_utf8(run.stdout).unwrap();
    assert!(run.status.success(), "run fixturecache fetch {MANIFEST}");
    path.trim().into()
}

#[test]
#[ignore = "needs fixturecache fetch tests/stories.toml"]
fn stories_agree_with_txd() {
    let manifest = std::fs::read_to_string(MANIFEST).unwrap();
    let ids = manifest
        .lines()
        .filter_map(|l| l.strip_prefix("[fixtures.")?.strip_suffix(']'));
    let mut failed = Vec::new();
    for id in ids {
        let (count, absent) = common::compare(&cached(id));
        println!("{id}: {count} agree, {} not listed", absent.len());
        if !absent.is_empty() {
            let some = &absent[..absent.len().min(20)];
            failed.push(format!("{id}: {} of {count}: {some:x?}", absent.len()));
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}
