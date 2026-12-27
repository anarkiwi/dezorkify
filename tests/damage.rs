//! Damaged stories give errors with addresses, never panics or endless work.
mod common;
use common::fixture;
use dezorkify::{Story, ZapOptions, audit, disassemble, zap};
use proptest::prelude::*;
use std::sync::LazyLock;

static STORIES: LazyLock<Vec<Vec<u8>>> = LazyLock::new(|| {
    let read = |version| std::fs::read(fixture(version).1).unwrap();
    common::VERSIONS.map(read).collect()
});

fn exercise(bytes: Vec<u8>) {
    let Ok(story) = Story::new(bytes) else { return };
    let size = story.bytes().len() as u32;
    for pc in 0..size + 4 {
        match story.decode(pc) {
            Ok(i) => assert!(i.pc == pc && i.next > pc && i.next <= size),
            Err(e) => assert!(e.to_string().contains(&format!("{:x}", e.address))),
        }
        if let Ok((_, end)) = story.text(pc) {
            assert!(end > pc && end <= size);
        }
    }
    let _ = (story.objects(), story.dictionary());
    let found = audit(&story);
    let length = story.layout().length;
    assert_eq!(found.spans.iter().map(|s| s.length).sum::<u32>(), length);
    let options = ZapOptions {
        built: Some(&story),
        ..ZapOptions::default()
    };
    let written = zap(&story, &disassemble(&story, &[], true), &options);
    assert!(written.is_err() || story.layout().version == 3);
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(48))]
    #[test]
    fn changed_bytes(which in 0usize..6, edits in prop::collection::vec((any::<prop::sample::Index>(), any::<u8>()), 1..40)) {
        let mut bytes = STORIES[which].clone();
        for (at, value) in edits {
            let at = at.index(bytes.len());
            bytes[at] = value;
        }
        exercise(bytes);
    }

    #[test]
    fn changed_headers(which in 0usize..6, edits in prop::collection::vec((1usize..64, any::<u8>()), 1..12)) {
        let mut bytes = STORIES[which].clone();
        for (at, value) in edits {
            bytes[at] = value;
        }
        exercise(bytes);
    }

    #[test]
    fn cut_short(which in 0usize..6, at in any::<prop::sample::Index>()) {
        let mut bytes = STORIES[which].clone();
        bytes.truncate(at.index(bytes.len()));
        if bytes.len() > 0x1b {
            bytes[0x1a..0x1c].fill(0);
        }
        exercise(bytes);
    }

    #[test]
    fn noise(version in 3u8..=8, mut bytes in prop::collection::vec(any::<u8>(), 64..4096)) {
        bytes[0] = version;
        bytes[0x1a..0x1c].fill(0);
        exercise(bytes);
    }
}
