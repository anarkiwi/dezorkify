//! Stories written as ZAP, and what ZAPF makes of them.
#[path = "common/make.rs"]
mod make;
#[path = "common/play.rs"]
mod play;
#[path = "common/zap.rs"]
mod zap;
use dezorkify::Story;
use zap::{LAMP, assembly, build, command, compare, covers, routines};

/// Write a story, assemble it, and do so again with what came back. Returns the numbers of routines
/// that are instructions and bytes in the second.
fn comes_back(story: &[u8]) -> (usize, usize) {
    let first = assembly(story, &[], &[]);
    let once = build(story, &first);
    compare(story, &first, &once, &[]);
    covers(story, &first, &[]);
    let second = assembly(story, &[("built", &once.bytes)], &[]);
    let twice = build(story, &second);
    compare(story, &second, &twice, &[]);
    covers(story, &second, &[]);
    // ZAPF writes nothing here, and Inform the version of the Standard and of itself.
    let mut old = story.to_vec();
    let length = usize::from(u16::from_be_bytes([old[0x1a], old[0x1b]])) * 2;
    old[0x32..0x34].fill(0);
    old[0x36..0x38].fill(0);
    old.truncate(length);
    let differs = (0..length).find(|&at| old[at] != twice.bytes[at]);
    assert_eq!(differs, None);
    let (code, bytes) = routines(&second);
    (code.len(), bytes.len())
}

#[test]
fn a_game_of_zilf_comes_back_at_once() {
    let story = zap::compile("lamp");
    let text = assembly(&story, &[], &[]);
    let built = build(&story, &text);
    assert_eq!(built.bytes, story);
    assert_eq!(routines(&text).1, [0; 0]);
    let found = dezorkify::disassemble(&Story::new(story.clone()).unwrap(), &[], true);
    let count = found.routines.iter().map(|r| r.code.len()).sum::<usize>();
    assert_eq!(compare(&story, &text, &built, &[]), count);
    covers(&story, &text, &[]);
    assert!(zap::play(&story, LAMP).contains("Something drips."));
}

#[test]
fn a_program_of_inform_comes_back() {
    let story = play::compile("all", 3);
    assert!(comes_back(&story).0 > 0);
    assert!(assembly(&story, &[], &[]).contains("\tPRINT S"));
}

#[test]
fn random_stories_come_back() {
    let all = (0..40).map(|seed| comes_back(&make::random_story(3, seed)));
    let (code, bytes) = all.fold((0, 0), |a, b| (a.0 + b.0, a.1 + b.1));
    assert!(code > 0 && bytes > 0, "{code} {bytes}");
}

/// `Z_STORIES=a.z3:b.z3` adds stories.
#[test]
#[ignore = "needs fixturecache fetch tests/stories.toml"]
fn published_stories_come_back() {
    let mut paths = vec![play::cached("czech3")];
    let others = std::env::var("Z_STORIES").unwrap_or_default();
    paths.extend(others.split(':').filter(|p| !p.is_empty()).map(Into::into));
    for path in paths {
        let (code, bytes) = comes_back(&std::fs::read(&path).unwrap());
        println!(
            "{}: {code} routines as code, {bytes} as bytes",
            path.display()
        );
    }
}

/// Nothing shows where the texts of a table are, so that only the bytes before the code are safe.
#[test]
fn without_facts_words_stay_numbers_and_are_listed() {
    let story = zap::compile("lamp");
    let run = command(&story, &[], &["--move-code=100"]);
    let text = String::from_utf8(run.stdout).unwrap();
    assert!(!text.contains(".WORD"));
    let list: Vec<&str> = text
        .lines()
        .skip_while(|l| !l.contains("nothing shows"))
        .collect();
    assert!(list[0].starts_with("; 3 words can be packed addresses"));
    assert!(list[4].starts_with("; 1 instructions get packed addresses"));
    assert!(list[5].ends_with(" print_paddr"));
    let error = String::from_utf8(run.stderr).unwrap();
    assert!(
        error.contains(" 3 words;") && error.contains(" 1 instructions "),
        "{error}"
    );
    let moved = build(&story, &text);
    assert_eq!(moved.places["R5e4"], 0x5e4 + 100);
    assert_ne!(zap::play(&moved.bytes, LAMP), zap::play(&story, LAMP));
}

/// The error of a command that fails.
fn refused(story: &[u8], files: &[(&str, &[u8])], options: &[&str]) -> String {
    let run = command(story, files, options);
    assert!(!run.status.success() && run.stdout.is_empty());
    String::from_utf8(run.stderr).unwrap()
}

#[test]
fn what_cannot_be_written_is_refused() {
    let lamp = zap::compile("lamp");
    for version in 4..=8 {
        let error = refused(&play::compile("all", version), &[], &[]);
        assert!(error.contains("only stories of version 3"), "{error}");
    }
    let other = play::compile("all", 3);
    let error = refused(&lamp, &[("built", &other)], &[]);
    assert!(error.contains("not made from this assembly"), "{error}");
    let error = refused(&lamp, &[("built", &lamp)], &["--move-code=2"]);
    assert!(error.contains("cannot be used with"), "{error}");
    // A dictionary in the middle of the first instruction.
    let mut wrong = lamp.clone();
    let start = u16::from_be_bytes([lamp[6], lamp[7]]);
    wrong[8..10].copy_from_slice(&(start + 1).to_be_bytes());
    let error = refused(&wrong, &[], &[]);
    assert!(error.contains("VOCAB of the header is at"), "{error}");
}

/// The status line of a game with a clock is a bit of the header, and another bit has no name.
#[test]
fn flags_of_the_header_are_kept_or_named() {
    let mut story = zap::compile("lamp");
    story[1] = 2;
    let text = assembly(&story, &[], &[]);
    assert_eq!(build(&story, &text).bytes, story);
    story[1] = 0x12;
    let text = assembly(&story, &[], &[]);
    assert!(text.contains("byte 01 of the header is 16"));
}

#[test]
fn replay_tracks_copies_into_indirect_calls_and_prints() {
    for (fixture, script) in [("moved", ""), ("lamp", LAMP)] {
        let story = zap::compile(fixture);
        let text = assembly(
            &story,
            &[("inputs", script.as_bytes())],
            &["--move-code=100"],
        );
        let built = build(&story, &text);
        assert_eq!(zap::play(&built.bytes, script), zap::play(&story, script));
        assert!(text.contains(".WORD S"));
        if fixture == "moved" {
            assert_eq!(text.matches(".WORD R").count(), 3);
        }
    }
}

#[test]
fn replay_preserves_initial_and_installed_callbacks() {
    let story = zap::compile("clock");
    let text = assembly(&story, &[("inputs", b"")], &["--move-code=100"]);
    let built = build(&story, &text);
    let played = zap::play(&built.bytes, "");
    assert_eq!(played, zap::play(&story, ""));
    assert!(played.contains("first\nready\nsecond"));
}
