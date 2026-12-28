//! Decompile, compile and replay games written for these tests.
#[path = "common/zap.rs"]
mod zap;
use dezorkify::{Config, Input, Machine, Program, Stop, Story, disassemble, zil};
use std::{fs, process::Command};

fn compile(source: &str, version: u8) -> Vec<u8> {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("game.zil"), source).unwrap();
    zap::tool("zilf", &["game.zil"], dir.path());
    fs::read(dir.path().join(format!("game.z{version}"))).unwrap()
}

fn rebuild(bytes: &[u8], version: u8) -> Vec<u8> {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("original");
    fs::write(&path, bytes).unwrap();
    let metrics = dir.path().join("metrics.json");
    let output = Command::new(env!("CARGO_BIN_EXE_dezorkify"))
        .arg("zil")
        .arg(&path)
        .arg("--metrics")
        .arg(&metrics)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let source = String::from_utf8(output.stdout).unwrap();
    assert!(source.contains("<ROUTINE GO "));
    let report: serde_json::Value = serde_json::from_slice(&fs::read(metrics).unwrap()).unwrap();
    assert_eq!(
        report["routines"].as_array().unwrap().len(),
        source.matches("<ROUTINE ").count()
    );
    assert!(
        report["distributions"]["instructions"]["median"]
            .as_u64()
            .unwrap()
            > 0
    );
    compile(&source, version)
}

#[test]
fn play_lamp() {
    let bytes = zap::compile("lamp");
    let rebuilt = rebuild(&bytes, 3);
    let [mut a, mut b] = [bytes, rebuilt]
        .map(|v| Machine::new(Program::new(Story::new(v).unwrap()), Config::default()));
    use rand::{SeedableRng, seq::IndexedRandom};
    let choices: Vec<_> = zap::LAMP.lines().filter(|&s| s != "quit").collect();
    let mut rng = rand::rngs::StdRng::seed_from_u64(51);
    let mut inputs = choices
        .iter()
        .copied()
        .chain((0..128).map(|_| *choices.choose(&mut rng).unwrap()))
        .chain(["quit"]);
    loop {
        let [left, right] = [&mut a, &mut b].map(|m| {
            let stop = m.run(&mut (), 1000000);
            assert!(matches!(stop, Stop::Line { .. } | Stop::Quit), "{stop:?}");
            let objects = m.objects();
            let tree = (1..=objects.count())
                .map(|i| {
                    (
                        objects.name(i),
                        objects.parent(i),
                        objects.child(i),
                        objects.sibling(i),
                        objects.attributes(i).to_vec(),
                    )
                })
                .collect::<Vec<_>>();
            (
                stop == Stop::Quit,
                m.take_output().text,
                tree,
                [16, 17, 18, 19].map(|v| m.global(v)),
            )
        });
        assert_eq!(left, right);
        if left.0 {
            break;
        }
        let input = Input::Line(inputs.next().unwrap().into());
        a.give(&input).unwrap();
        b.give(&input).unwrap();
    }
    assert!(inputs.next().is_none());
}

#[test]
fn indirect_calls_and_text() {
    let bytes = zap::compile("moved");
    assert_eq!(zap::play(&rebuild(&bytes, 3), ""), zap::play(&bytes, ""));
}

#[test]
fn versions() {
    for version in [3, 4, 5, 8] {
        let source = format!(
            r#"<VERSION {version}>
<GLOBAL G 2>
<ROUTINE GO () <TELL "a\"b|c\\d" N <DOUBLE ,G>> <QUIT>>
<ROUTINE DOUBLE (X) <RETURN <* .X 2>>>"#
        );
        let bytes = compile(&source, version);
        assert_eq!(zap::play(&rebuild(&bytes, version), ""), "a\"b\nc\\d4");
    }
}

#[test]
fn wrong_story() {
    let a = Story::new(zap::compile("lamp")).unwrap();
    let b = Story::new(zap::compile("moved")).unwrap();
    assert!(zil(&a, &disassemble(&b, &[], true)).is_err());
}

#[test]
fn syntax_dispatch() {
    let bytes = zap::compile("grammar");
    let story = Story::new(bytes.clone()).unwrap();
    let source = zil(&story, &disassemble(&story, &[], true)).unwrap();
    assert!(source.contains("<SYNTAX VIEW OBJECT (FIND FLAG31) (HELD MANY) WITH OBJECT ="));
    assert_eq!(zap::play(&compile(&source, 3), ""), "item\nroom\n");
}

#[test]
fn compare_changed_routine() {
    let original = compile(
        "<VERSION 3> <ROUTINE GO () <F> <QUIT>> <ROUTINE F () <TELL \"one\" CR>>",
        3,
    );
    let changed = compile(
        "<VERSION 3> <ROUTINE GO () <F> <QUIT>> <ROUTINE F () <TELL \"one more\" CR>>",
        3,
    );
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("a"), original).unwrap();
    fs::write(dir.path().join("b"), changed).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_dezorkify"))
        .current_dir(dir.path())
        .args(["zil", "a", "--built=b", "--metrics=report"])
        .output()
        .unwrap();
    assert!(output.status.success());
    let report: serde_json::Value =
        serde_json::from_slice(&fs::read(dir.path().join("report")).unwrap()).unwrap();
    assert_eq!(report["comparison"]["same"], 1);
    assert_eq!(report["comparison"]["share"], 0.5);
    assert_eq!(report["coverage"]["share"], 1.0);
}

#[test]
fn branch_on_a_stack_result() {
    let original = compile(
        r#"<VERSION 4>
<GLOBAL TBL <TABLE 1 3 5>>
<ROUTINE GO () <TEST 3> <TEST 4> <QUIT>>
<ROUTINE TEST (N)
  <COND (<INTBL? .N ,TBL 3> <TELL "found" CR>)
        (T <TELL "absent" CR>)>>"#,
        4,
    );
    assert_eq!(zap::play(&rebuild(&original, 4), ""), "found\nabsent\n");
}

#[test]
fn compact_parser() {
    // Move the two action tables and the prepositions after the syntax lines.
    let mut bytes = zap::compile("grammar");
    let word = |at: usize| usize::from(u16::from_be_bytes([bytes[at], bytes[at + 1]]));
    let g = word(12) + 6;
    let dict = word(8);
    let [p, a, b, v] = [word(g), word(g + 2), word(g + 4), word(g + 6)];
    let line = word(v);
    let prep = dict - (v - p);
    let actions = prep - 2 * (b - a);
    bytes.copy_within(line..line + 17, v + 2);
    bytes.copy_within(a..a + 2 * (b - a), actions);
    bytes.copy_within(p..v, prep);
    for (at, n) in [
        (v, v + 2),
        (g, prep),
        (g + 2, actions),
        (g + 4, actions + b - a),
    ] {
        bytes[at..at + 2].copy_from_slice(&(n as u16).to_be_bytes());
    }
    let expected = zap::play(&bytes, "");
    assert_eq!(expected, "item\nroom\n");
    assert_eq!(zap::play(&rebuild(&bytes, 3), ""), expected);
}

#[test]
fn preserves_sentence_spacing() {
    let bytes = compile(
        r#"<VERSION 5>
<FILE-FLAGS SENTENCE-ENDS?>
<ROUTINE GO () <TELL "Start|  Indented" CR> <QUIT>>"#,
        5,
    );
    let text = zap::play(&bytes, "");
    assert_eq!(text, "Start\n  Indented\n");
    assert_eq!(zap::play(&rebuild(&bytes, 5), ""), text);
}

#[test]
fn a_length_that_equals_a_string_address() {
    let mut bytes = compile(
        r#"<VERSION 5>
<GLOBAL BUF <ITABLE BYTE 250>>
<GLOBAL MSG "done">
<ROUTINE GO () <COPYT ,BUF 0 300> <TELL ,MSG> <QUIT>>"#,
        5,
    );
    let story = Story::new(bytes.clone()).unwrap();
    let globals = story.layout().globals as usize;
    let packed = u16::from_be_bytes([bytes[globals + 2], bytes[globals + 3]]);
    assert_eq!(story.text(story.layout().string(packed)).unwrap().0, "done");
    let pc = story.layout().initial_pc;
    let ins = story.decode(pc).unwrap();
    assert_eq!(ins.op, dezorkify::Op::CopyTable);
    let end = ins.next as usize;
    bytes[end - 2..end].copy_from_slice(&packed.to_be_bytes());
    let original = Story::new(bytes).unwrap();
    let source = zil(&original, &disassemble(&original, &[], true)).unwrap();
    assert!(source.contains(&format!("<COPYT ,G0 0 {packed}>")));
    assert_eq!(zap::play(&compile(&source, 5), ""), "done");
}

#[test]
fn named_block_exit_in_v5() {
    let bytes = compile("<VERSION 5> <ROUTINE GO () <QUIT>>", 5);
    let story = Story::new(bytes).unwrap();
    let source = zil(&story, &disassemble(&story, &[], true)).unwrap();
    let (header, _) = source.split_once("<ROUTINE GO ").unwrap();
    let probe = format!(
        r#"{header}
<GLOBAL SWITCH 1>
<ROUTINE GO ()
    <PROG JOIN-1 () <COND (,SWITCH <RETURN 0 .JOIN-1>)> <TELL "bad">>
    <TELL "ok"> <QUIT>>"#
    );
    assert_eq!(zap::play(&compile(&probe, 5), ""), "ok");
}

#[test]
fn table_passed_to_a_routine() {
    let bytes = compile(
        r#"<VERSION 5>
<CONSTANT DATA <TABLE 19 27>>
<ROUTINE GO () <TELL N <FETCH ,DATA>> <QUIT>>
<ROUTINE FETCH (TAB) <RETURN <GET .TAB 1>>>"#,
        5,
    );
    let story = Story::new(bytes).unwrap();
    let source = zil(&story, &disassemble(&story, &[], true)).unwrap();
    assert!(source.contains("<TABLE 19 27"));
    assert_eq!(zap::play(&compile(&source, 5), ""), "27");
}
