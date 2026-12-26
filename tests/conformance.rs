//! Test stories that judge an interpreter themselves.
#[path = "common/play.rs"]
mod play;
use dezorkify::{Machine, Stop};
use play::{BUDGET, cached, program, seeded, squeeze, turn};

#[test]
#[ignore = "needs fixturecache fetch tests/stories.toml"]
fn czech() {
    for (id, passed) in [
        ("czech3", 349),
        ("czech4", 367),
        ("czech5", 406),
        ("czech8", 406),
    ] {
        let path = cached(id);
        let mut m = Machine::new(program(std::fs::read(&path).unwrap()), seeded(1));
        assert_eq!(m.run(&mut (), BUDGET), Stop::Quit, "{id}");
        let text = m.take_output().text;
        let line = format!("Passed: {passed}, Failed: 0, Print tests: 19");
        assert!(text.contains(&line), "{id}: {text}");
        let theirs = squeeze(&play::dfrotz(&path, &[], 1));
        let tests = |text: &str| {
            let at = text.find("print_num").unwrap();
            text[at..].to_owned()
        };
        assert_eq!(tests(&squeeze(&text)), tests(&theirs), "{id}");
    }
}

#[test]
#[ignore = "needs fixturecache fetch tests/stories.toml"]
fn praxix() {
    let mut m = Machine::new(program(std::fs::read(cached("praxix")).unwrap()), seeded(1));
    assert!(matches!(m.run(&mut (), BUDGET), Stop::Line { .. }));
    m.take_output();
    let (stop, text) = turn(&mut m, "all");
    assert!(matches!(stop, Stop::Line { .. }), "{stop:?}: {text}");
    assert!(text.contains("All tests passed."), "{text}");
}
