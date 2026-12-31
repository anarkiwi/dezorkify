//! Decompile, compile and replay games written for these tests.
#[path = "common/make.rs"]
mod make;
#[path = "common/play.rs"]
mod play;
#[path = "common/world.rs"]
mod world;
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
    assert_eq!(
        report["quality"]["zil"]["recovered"]["routines"],
        source.matches("<ROUTINE ").count()
    );
    assert!(
        report["quality"]["performance"]["decompile_ns"]
            .as_u64()
            .unwrap()
            > 0
    );
    compile(&source, version)
}

#[test]
fn irreducible_loop_preserves_stack() {
    for locals in [1, 15] {
        let bytes = world::World {
            version: 3,
            code: format!(
                "go(0)
            call @run -> g18
            quit
            run({locals})
            push 77
            jz g16 ?right
            left:
            print_char 65
            right:
            print_char 66
            inc_chk 16 3 ?second
            jump left
            second:
            print_char 67
            inc_chk 17 1 ?done
            jump second
            done:
            print_num sp
            rtrue"
            ),
            texts: vec![],
            objects: vec![(0, vec![])],
            words: vec![("test", vec![0; 3])],
        }
        .story();
        assert_eq!(zap::play(&bytes, ""), "BABABABCC77");
        assert_eq!(zap::play(&rebuild(&bytes, 3), ""), "BABABABCC77");
    }
}

#[test]
fn tell_runs_respect_branch_targets_and_calls() {
    let bytes = world::World {
        version: 3,
        code: "go(0)
            jz g16 ?shared
            print_char 88
            shared:
            print_paddr @count
            print_num g16
            new_line
            call @change -> sp
            print_num sp
            print_char 58
            print_num g16
            quit
            change(0)
            print_char 65
            store 16 4
            ret 7"
            .into(),
        texts: vec![("count", "count ")],
        objects: vec![(0, vec![])],
        words: vec![("test", vec![0; 3])],
    }
    .story();
    let story = Story::new(bytes).unwrap();
    let source = zil(&story, &disassemble(&story, &[], true)).unwrap();
    assert!(source.contains(r#"<TELL "count " N ,G0 CR>"#), "{source}");
    assert_eq!(zap::play(&compile(&source, 3), ""), "count 0\nA7:4");
}

#[test]
fn call_completes_before_global_read() {
    let bytes = world::World {
        version: 3,
        code: "go(0)
            call @run -> g18
            print_num g18
            quit
            run(15)
            call @change -> sp
            add g16 sp -> l1
            ret l1
            change(0)
            store 16 4
            ret 7"
            .into(),
        texts: vec![],
        objects: vec![(0, vec![])],
        words: vec![("test", vec![0; 3])],
    }
    .story();
    assert_eq!(zap::play(&bytes, ""), "11");
    assert_eq!(zap::play(&rebuild(&bytes, 3), ""), "11");
}

#[test]
fn inline_property_table_addresses() {
    let bytes = compile(
        r#"<VERSION 5>
<CONSTANT FIRST <TABLE 41>>
<CONSTANT SECOND <TABLE 77>>
<CONSTANT THIRD <TABLE 93>>
<OBJECT MENU (CHOICES FIRST SECOND)>
<OBJECT EXTRA (CHOICES SECOND THIRD) (ALTERNATIVES FIRST THIRD)>
<GLOBAL SELECTOR P?ALTERNATIVES>
<ROUTINE GO ()
    <TELL N <GET ,FIRST 0> CR>
    <TELL N <GET <GET <GETPT ,MENU ,P?CHOICES> 1> 0> CR>
    <TELL N <GET <GET <GETPT ,EXTRA ,P?CHOICES> 1> 0> CR>
    <TELL N <GET <GET <GETPT ,EXTRA ,SELECTOR> 0> 0> CR>
    <QUIT>>"#,
        5,
    );
    assert_eq!(zap::play(&bytes, ""), "41\n77\n93\n41\n");
    assert_eq!(zap::play(&rebuild(&bytes, 5), ""), "41\n77\n93\n41\n");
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
    for version in [3, 4, 5, 6, 8] {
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
    assert!(source.contains("<SYNTAX VIEW OBJECT (FIND FLAG31) (HELD MANY) WITH OBJECT (HELD CARRIED IN-ROOM ON-GROUND) ="));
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
fn direction_tables_share_a_dynamic_selector() {
    let original = compile(
        r#"<VERSION 5>
<DIRECTIONS EAST IN>
<PUTPROP EAST PROPSPEC>
<PUTPROP IN PROPSPEC>
<CONSTANT PATH <TABLE 17>>
<CONSTANT DOOR <TABLE 23>>
<GLOBAL DIR 0>
<OBJECT ROOM (EAST ,PATH) (IN ,DOOR)>
<SYNTAX TEST = CHECK>
<ROUTINE CHECK () <RTRUE>>
<ROUTINE GO () <SETG DIR ,P?IN>
  <TELL N <GET <GETP ,ROOM ,P?EAST> 0> " " N <GET <GETP ,ROOM ,DIR> 0>>
  <QUIT>>"#,
        5,
    );
    let story = Story::new(original).unwrap();
    let source = zil(&story, &disassemble(&story, &[], true)).unwrap();
    assert!(source.contains("(EAST T"), "{source}");
    assert!(source.contains("(IN ,T"), "{source}");
    assert_eq!(zap::play(&compile(&source, 5), ""), "17 23");
}

#[test]
fn high_bytes_in_a_counted_byte_vector_are_not_addresses() {
    let original = compile(
        r#"<VERSION 3>
<OBJECT BAG>
<GLOBAL ITEMS <TABLE (BYTE) 3 134 199 215>>
<GLOBAL INDEX 3>
<ROUTINE GO () <TELL N <GETB ,ITEMS ,INDEX>> <QUIT>>"#,
        3,
    );
    let story = Story::new(original).unwrap();
    let source = zil(&story, &disassemble(&story, &[], true)).unwrap();
    assert!(source.contains("(BYTE) 3 134 199 215"), "{source}");
    assert_eq!(zap::play(&compile(&source, 3), ""), "215");
}

#[test]
fn scan_keys_can_be_packed_callbacks() {
    let original = compile(
        r#"<VERSION 5>
<OBJECT BAG>
<GLOBAL QUEUE <ITABLE 2048>>
<ROUTINE FIRST () <RTRUE>>
<GLOBAL ALIAS FIRST>
<ROUTINE SECOND () <RFALSE>>
<ROUTINE FIND-IT (KEY) <INTBL? .KEY ,QUEUE 2 132>>
<ROUTINE LOOK-UP (KEY) <FIND-IT .KEY>>
<ROUTINE GO ()
  <FIRST> <SECOND>
  <TELL N <GETB ,ALIAS 0>>
  <PUT ,QUEUE 0 ,FIRST>
  <LOOK-UP ,FIRST> <LOOK-UP ,SECOND>
  <QUIT>>"#,
        5,
    );
    let story = Story::new(original).unwrap();
    let globals = story.layout().globals as usize;
    let packed = u16::from_be_bytes([story.bytes()[globals + 2], story.bytes()[globals + 3]]);
    let source = zil(&story, &disassemble(&story, &[], true)).unwrap();
    assert!(source.contains(&format!("<CONSTANT T{packed:X} ")));
    assert!(
        source
            .lines()
            .any(|line| line.trim_start().starts_with("<R")
                && line.contains(&format!(" ,R{:X}>", story.layout().routine(packed)))),
        "{source}"
    );
}

#[test]
fn vocabulary_records_relocate_counted_spellings() {
    let original = compile(
        r#"<VERSION 5>
<OBJECT BAG>
<CONSTANT LABEL <TABLE (BYTE) 3 66 97 103>>
<GLOBAL RECORD <TABLE <VOC "BAG" NOUN> ,LABEL 0>>
<ROUTINE GO () <TELL N <GETB <GET ,RECORD 1> 1>> <QUIT>>"#,
        5,
    );
    let story = Story::new(original).unwrap();
    let source = zil(&story, &disassemble(&story, &[], true)).unwrap();
    assert!(source.contains(r#"<VOC "BAG"> T"#), "{source}");
    assert_eq!(zap::play(&compile(&source, 5), ""), "66");
}

#[test]
fn punctuation_references_follow_the_rebuilt_dictionary() {
    let bytes = compile(
        r#"<VERSION 3>
<SETG SIBREAKS ".,\"!'">
<VOC "INT.N" ADJ>
<VOC "INT.N" NOUN>
<VOC "1ST" ADJ>
<ADJ-SYNONYM \1ST F\.C>
<GLOBAL INPUT <ITABLE BYTE 80>>
<GLOBAL LEXBUF <ITABLE BYTE 80>>
<ROUTINE GO ()
  <PUTB ,INPUT 0 78>
  <PUTB ,LEXBUF 0 10>
  <READ ,INPUT ,LEXBUF>
  <COND (<AND <EQUAL? <GET ,LEXBUF 1> ,W?\,>
              <EQUAL? <GET ,LEXBUF 3> ,W?\">
              <EQUAL? <GET ,LEXBUF 5> ,W?\.>>
         <TELL "matched">)>
  <QUIT>>"#,
        3,
    );
    let story = Story::new(bytes).unwrap();
    let source = zil(&story, &disassemble(&story, &[], true)).unwrap();
    for token in [r"W?\,", r#"W?\""#, r"W?\."] {
        assert!(source.contains(token), "{source}");
    }
    let bytes = compile(&source, 3);
    assert_eq!(zap::play(&bytes, ",\"."), "matched");
    let dict = usize::from(u16::from_be_bytes([bytes[8], bytes[9]]));
    assert_eq!(&bytes[dict + 1..dict + 6], b".,\"!'");
    let rebuilt = Story::new(bytes).unwrap().dictionary().unwrap();
    for entry in story
        .dictionary()
        .unwrap()
        .iter()
        .filter(|w| w.data[0] & 32 != 0)
    {
        let word = rebuilt.iter().find(|w| w.text == entry.text).unwrap();
        assert_eq!(word.data, entry.data, "{}", word.text);
    }
}

#[test]
fn numeric_property_sharing_a_packed_string_address() {
    let bytes = world::World {
        version: 8,
        code: "go(0)
            get_prop 1 6 -> sp
            jl sp 0 ?done
            get_prop 1 5 -> sp
            print_paddr sp
            done:
            quit"
            .into(),
        texts: vec![("msg", "hello")],
        objects: vec![(0, vec![(6, "@msg".into()), (5, "@msg".into())])],
        words: vec![("test", vec![0; 3])],
    }
    .story();
    let story = Story::new(bytes).unwrap();
    let objects = story.objects().unwrap();
    let packed = u16::from_be_bytes(objects[0].properties[0].data.as_slice().try_into().unwrap());
    let source = zil(&story, &disassemble(&story, &[], true)).unwrap();
    assert!(source.contains(&format!("(PROP6 {packed})")), "{source}");
    assert!(source.contains("(PROP5 \"hello\")"), "{source}");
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

#[test]
fn indexed_properties_and_header_signature() {
    let mut original = compile(
        r#"<VERSION 3>
<OBJECT CLOCK (TIMES <TABLE 7 21>)>
<ROUTINE GO () <PUT <GETP ,CLOCK ,P?TIMES> 0 11>
  <TELL N <GET <GETP ,CLOCK ,P?TIMES> 0> " " N <GETB 0 56> CR>
  <QUIT>>"#,
        3,
    );
    original[56] = 0;
    assert_eq!(zap::play(&original, ""), "11 0\n");
    assert_eq!(zap::play(&rebuild(&original, 3), ""), "11 0\n");
}

#[test]
fn verb_numbers_and_shared_action_routine() {
    let original = compile(
        r#"<VERSION 3>
<SETG COMPACT-SYNTAXES? T>
<SYNTAX SEARCH OBJECT = CHECK <> SEARCH-ITEM>
<SYNTAX VIEW = CHECK <> LOOK-AROUND>
<ROUTINE CHECK () <RTRUE>>
<ROUTINE GO () <TELL N <GETB ,W?SEARCH 5> " " N <GETB ,W?VIEW 5> " " N <GETB <GET ,VERBS 0> 1> CR> <QUIT>>"#,
        3,
    );
    let story = Story::new(original.clone()).unwrap();
    let source = zil(&story, &disassemble(&story, &[], true)).unwrap();
    assert!(!source.contains("<ROUTINE V-"));
    assert!(!source.contains("<GLOBAL PRSA "));
    let rebuilt = compile(&source, 3);
    assert_eq!(zap::play(&original, ""), "255 254 64\n");
    assert_eq!(zap::play(&rebuilt, ""), zap::play(&original, ""));
}

#[test]
fn print_table_preserves_bytes_that_encode_a_routine() {
    let bytes = compile(
        r#"<VERSION 5>
<CONSTANT LABEL <TABLE CHECK>>
<ROUTINE CHECK () <RTRUE>>
<ROUTINE GO () <PRINTT ,LABEL 2> <CHECK> <QUIT>>"#,
        5,
    );
    let story = Story::new(bytes).unwrap();
    let source = zil(&story, &disassemble(&story, &[], true)).unwrap();
    assert!(source.contains("<TABLE (BYTE)"));
    assert_eq!(
        zap::play(&compile(&source, 5), ""),
        zap::play(story.bytes(), "")
    );
}

#[test]
fn short_circuit_order_and_loop_returns() {
    for version in [3, 5] {
        let bytes = compile(
            &format!(
                r#"<VERSION {version}>
<GLOBAL COUNT 0>
<ROUTINE GO ()
    <REPEAT ()
        <SETG COUNT <+ ,COUNT 1>>
        <COND (<G? ,COUNT 4> <QUIT>)>
        <TELL N <CHOOSE ,COUNT> CR>>>
<ROUTINE TRACE (X) <TELL N .X> <RETURN .X>>
<ROUTINE CHOOSE (X)
    <COND (<AND <G? <TRACE .X> 1> <OR <EQUAL? .X 2> <L? <TRACE .X> 4>>> <RETURN 9>)
          (<EQUAL? .X 1> <RETURN 7>)
          (T <RETURN 8>)>>"#
            ),
            version,
        );
        let expected = "17\n29\n339\n448\n";
        assert_eq!(zap::play(&bytes, ""), expected);
        let story = Story::new(bytes).unwrap();
        let source = zil(&story, &disassemble(&story, &[], true)).unwrap();
        assert!(source.contains("<REPEAT ()"), "{source}");
        assert!(source.contains("<RETURN .L1>"), "{source}");
        assert_eq!(zap::play(&compile(&source, version), ""), expected);
    }
}

#[test]
fn property_bytes_used_as_objects() {
    let story = Story::new(
        world::World {
            version: 3,
            code: "go(0)
            get_prop_addr 1 5 -> sp
            loadb sp 1 -> sp
            print_obj sp
            quit"
                .into(),
            texts: vec![],
            objects: vec![(0, vec![(5, "2 1 2".into())]), (0, vec![])],
            words: vec![("test", vec![0; 3])],
        }
        .story(),
    )
    .unwrap();
    let source = zil(&story, &disassemble(&story, &[], true)).unwrap();
    assert!(source.contains("(PROP5 O2 O1 O2)"), "{source}");
    let rebuilt = Story::new(compile(&source, 3)).unwrap();
    assert_eq!(rebuilt.objects().unwrap()[0].properties[0].data, [2, 1, 2]);
}

#[test]
fn recovered_kinds_match_zapf_debug_symbols() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    fs::write(path.join("game.zil"), include_str!("fixtures/kinds.zil")).unwrap();
    zap::tool("zilf", &["game.zil", "-d", "--asm-options=-X"], path);
    let story = Story::new(fs::read(path.join("game.z3")).unwrap()).unwrap();
    let source = zil(&story, &disassemble(&story, &[], true)).unwrap();
    let output = path.join("recovered.zil");
    fs::write(&output, source).unwrap();
    assert!(
        Command::new("python3")
            .arg("tools/kinds.py")
            .arg(path.join("game.dbg.xml"))
            .stdin(fs::File::open(output).unwrap())
            .status()
            .unwrap()
            .success()
    );
}

#[test]
fn indirect_counted_tables() {
    let mut bytes = compile(
        r#"<VERSION 3>
<OBJECT BOX (DESC "box") (SYNONYM BOX)>
<GLOBAL A <TABLE (PURE) <LTABLE (PURE) <LTABLE (PURE) "red"> <LTABLE (PURE) "green" "blue">>>>
<GLOBAL B <TABLE (PURE) <LTABLE (PURE) <LTABLE (PURE) "white">>>>
<GLOBAL ROWS <LTABLE <TABLE 17 A> <TABLE 23 B>>>
<ROUTINE GO ()
    <TELL <GET <GET <GET <GET <GET ,ROWS 1> 1> 0> 2> 2> CR>
    <TELL <GET <GET <GET <GET <GET ,ROWS 2> 1> 0> 1> 1> CR>
    <QUIT>>"#,
        3,
    );
    // Infocom includes read-only tables in high memory.
    bytes.copy_within(14..16, 4);
    assert_eq!(zap::play(&bytes, ""), "blue\nwhite\n");
    assert_eq!(zap::play(&rebuild(&bytes, 3), ""), "blue\nwhite\n");
}

#[test]
fn extra_call_arguments_preserve_side_effects_and_count() {
    let bytes = world::World {
        version: 5,
        code: "go(0)
            call_vs @bump -> sp
            call_vs @check 2 sp -> g16
            print_num g16
            print_num g17
            call_vs @check 2 -> g16
            print_num g16
            call_vs @dynamic 2 9 -> g16
            print_num g16
            call_vs @dynamic 65535 9 -> g16
            print_num g16
            quit
            bump(0)
            inc 17
            ret 7
            check(1)
            check_arg_count 2 ?rtrue
            rfalse
            dynamic(1)
            check_arg_count l1 ?rtrue
            rfalse"
            .into(),
        texts: vec![],
        objects: vec![(0, vec![])],
        words: vec![("test", vec![0; 3])],
    }
    .story();
    assert_eq!(zap::play(&bytes, ""), "11010");
    assert_eq!(zap::play(&rebuild(&bytes, 5), ""), "11010");
}

#[test]
#[ignore = "requires pinned Praxix, ZILF and ZAPF"]
fn praxix_indirect_variables() {
    let original = fs::read(play::cached("praxix")).unwrap();
    let commands = "indirect\nquit\n";
    let expected = zap::play(&original, commands);
    assert!(expected.contains("Passed."));
    let story = Story::new(original).unwrap();
    let source = zil(&story, &disassemble(&story, &[], true)).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let serial = std::str::from_utf8(&story.bytes()[18..24]).unwrap();
    fs::write(dir.path().join("game.zil"), source).unwrap();
    zap::tool(
        "zilf",
        &["game.zil", &format!("--asm-options=-s,{serial}")],
        dir.path(),
    );
    let rebuilt = fs::read(dir.path().join("game.z5")).unwrap();
    assert_eq!(zap::play(&rebuilt, commands), expected);
}

#[test]
fn indirect_pull_reads_the_selector_before_popping_the_value() {
    for version in [3, 4, 5, 8] {
        let call = if version == 3 { "call" } else { "call_vs" };
        let discard = if version <= 4 {
            format!("push 6\npop\n{call} @effect -> sp\npop")
        } else {
            String::new()
        };
        let bytes = world::World {
            version,
            code: format!(
                "go(0)
                {call} @run 2 0 -> g16
                quit
                run(2)
                push 8
                push 9
                push 4
                pull l2
                {discard}
                print_num sp
                print_num sp
                push 7
                pull l1
                print_num l2
                push 5
                push 1
                jz l2 ?rfalse
                pull sp
                print_num l1
                rtrue
                effect(0)
                print_num 3
                rtrue"
            ),
            texts: vec![],
            objects: vec![(0, vec![])],
            words: vec![("test", vec![0; 3])],
        }
        .story();
        for game in [&bytes, &rebuild(&bytes, version)] {
            assert_eq!(
                zap::play(game, ""),
                if version <= 4 { "34875" } else { "4875" },
                "version {version}"
            );
        }
    }
}

#[test]
fn indirect_adjustments_consume_operands_before_updating_the_target() {
    let bytes = world::World {
        version: 5,
        code: "go(0)
            call_vs @run 2 7 -> g16
            quit
            run(2)
            push 41
            push 42
            store 0 9
            push 0
            inc sp
            print_num sp
            print_num sp
            inc_chk l1 l2 ?~rfalse
            print_num l2
            push 8
            push 2
            jz l2 ?rfalse
            dec_chk sp sp ?~rfalse
            print_num l2
            push 1
            push 2
            push 0
            store sp sp
            print_num sp
            push 7
            inc_chk 2 sp ?~rfalse
            print_num l2
            rtrue"
            .into(),
        texts: vec![],
        objects: vec![(0, vec![])],
        words: vec![("test", vec![0; 3])],
    }
    .story();
    for game in [&bytes, &rebuild(&bytes, 5)] {
        assert_eq!(zap::play(game, ""), "10418728");
    }
}

#[test]
fn stack_temporaries_respect_live_locals_across_branches() {
    let bytes = world::World {
        version: 3,
        code: "go(0)
            call @run 9 8 -> g16
            print_num g16
            quit
            run(15)
            get_prop 1 5 -> sp
            get_prop 2 5 -> sp
            jg sp sp ?~rfalse
            call @bump -> sp
            call @bump -> sp
            jg sp sp ?right
            ret l1
            right:
            push 41
            jz g16 ?join
            rfalse
            join:
            push l2
            sub sp sp -> l3
            add l2 l3 -> l4
            ret l4
            bump(0)
            inc 17
            ret g17"
            .into(),
        texts: vec![],
        objects: vec![(0, vec![(5, "=4".into())]), (0, vec![(5, "=8".into())])],
        words: vec![("test", vec![0; 3])],
    }
    .story();
    assert_eq!(zap::play(&bytes, ""), "-25");
    assert_eq!(zap::play(&rebuild(&bytes, 3), ""), "-25");
}

#[test]
fn loop_carried_table_address() {
    let original = compile(
        r#"<VERSION 5>
<CONSTANT DATA <TABLE 19 27 0>>
<ROUTINE GO () <SHOW> <QUIT>>
<ROUTINE SHOW ("AUX" TAB)
  <SET TAB ,DATA>
  <REPEAT ()
    <COND (<ZERO? <GET .TAB 0>> <RETURN>)>
    <TELL N <GET .TAB 0>>
    <SET TAB <+ .TAB 2>>>>"#,
        5,
    );
    assert_eq!(zap::play(&rebuild(&original, 5), ""), "1927");
}

#[test]
fn dictionary_before_short_verb_array() {
    let mut bytes = zap::compile("grammar");
    let original = bytes.clone();
    let word = |at: usize| usize::from(u16::from_be_bytes([original[at], original[at + 1]]));
    let g = word(12) + 6;
    let dict = word(8);
    let [p, a, b, v] = [word(g), word(g + 2), word(g + 4), word(g + 6)];
    let line = word(v);
    let start = word(14);
    let header = dict + 1 + usize::from(bytes[dict]);
    let length = header + 3 + usize::from(bytes[header]) * word(header + 1) - dict;
    let prep = start + length;
    let verbs = prep + v - p;
    let actions = verbs + 2;
    let before = actions + b - a;
    let first = before + b - a;
    bytes[start..prep].copy_from_slice(&original[dict..dict + length]);
    bytes[prep..verbs].copy_from_slice(&original[p..v]);
    bytes[actions..first].copy_from_slice(&original[a..a + 2 * (b - a)]);
    bytes[first..first + 17].copy_from_slice(&original[line..line + 17]);
    let count = word(p);
    let mut patch = vec![
        (8, start),
        (g, prep),
        (g + 2, actions),
        (g + 4, before),
        (g + 6, verbs),
        (verbs, first),
    ];
    for i in 0..count {
        patch.push((prep + 2 + 4 * i, start + word(p + 2 + 4 * i) - dict));
    }
    for (at, n) in patch {
        bytes[at..at + 2].copy_from_slice(&(n as u16).to_be_bytes());
    }
    assert_eq!(zap::play(&rebuild(&bytes, 3), ""), "item\nroom\n");
}

#[test]
fn action_comparisons_use_original_numbers() {
    let mut original = compile(
        r#"<VERSION 3>
<GLOBAL CURRENT 0>
<SYNTAX TASTE OBJECT = SAMPLE>
<SYNTAX WAIT = PAUSE>
<SYNTAX TASTE = SAMPLE-ALL>
<ROUTINE GO () <PERFORM 1> <PERFORM 2> <PAUSE> <QUIT>>
<ROUTINE PERFORM (N)
  <SETG CURRENT .N>
  <APPLY <GET ,ACTIONS .N>>>
<ROUTINE SAMPLE () <TELL "sample">>
<ROUTINE SAMPLE-ALL () <TELL "all">>
<ROUTINE PAUSE ()
  <COND (<EQUAL? ,CURRENT 1 2 99> <TELL "pause" N ,CURRENT>)>>"#,
        3,
    );
    // Interchange action IDs independently of ZILF's declaration order.
    let word = |at: usize| usize::from(u16::from_be_bytes([original[at], original[at + 1]]));
    let actions = word(word(12) + 4);
    let verbs = word(word(12) + 8);
    let (taste, wait) = (word(verbs), word(verbs + 2));
    original.swap(taste + 8, wait + 8);
    original[actions + 2..actions + 6].rotate_left(2);
    let story = Story::new(original).unwrap();
    let source = zil(&story, &disassemble(&story, &[], true)).unwrap();
    assert!(source.contains("<GLOBAL PRSA 0>"), "{source}");
    assert!(source.contains("<SETG PRSA .L1>"));
    assert!(source.contains("<CONSTANT ACT-WAIT 1>"));
    assert!(source.contains("<GET ,ACTIONS <GETB ,ID-TO-ACTION .L1>>"));
    assert!(source.contains("<ROUTINE V-WAIT ()"));
    assert!(source.contains("<V-WAIT>"));
    assert!(
        source.contains("<EQUAL? ,PRSA ,ACT-WAIT ,ACT-TASTE-2 99>"),
        "{source}"
    );
    assert_eq!(
        zap::play(&compile(&source, 3), ""),
        zap::play(story.bytes(), "")
    );
}

#[test]
fn parser_object_arguments_keep_distinct_globals() {
    let bytes = compile(
        r#"<VERSION 3>
<GLOBAL CURRENT 0>
<GLOBAL DIRECT 0>
<GLOBAL INDIRECT 0>
<SYNTAX OFFER OBJECT TO OBJECT = GIVE>
<OBJECT COIN (DESC "coin")>
<OBJECT BOX (DESC "box")>
<ROUTINE GO () <PERFORM 0 ,COIN ,BOX> <QUIT>>
<ROUTINE PERFORM (N A B)
  <SETG CURRENT .N>
  <SETG DIRECT .A>
  <SETG INDIRECT .B>
  <APPLY <GET ,ACTIONS .N>>>
<ROUTINE GIVE () <TELL D ,DIRECT " to " D ,INDIRECT>>"#,
        3,
    );
    let story = Story::new(bytes).unwrap();
    let source = zil(&story, &disassemble(&story, &[], true)).unwrap();
    assert!(source.contains("<ROUTINE PERFORM "), "{source}");
    assert!(
        source.contains("<PERFORM ,ACT-OFFER ,O2-COIN ,O1-BOX>"),
        "{source}"
    );
    assert!(source.contains("<SETG PRSO .L2>"), "{source}");
    assert!(source.contains("<SETG PRSI .L3>"));
    assert_eq!(zap::play(&compile(&source, 3), ""), "coin to box");
}

fn actor_dispatch(extra: &str) -> dezorkify::zil_ir::Recovery {
    let source = format!(
        r#"<VERSION 3>
<GLOBAL CURRENT 0>
<GLOBAL DIRECT 0>
<GLOBAL INDIRECT 0>
<GLOBAL ACTOR 0>
<GLOBAL ALT-ACTOR PERSON>
<SYNTAX OFFER OBJECT TO OBJECT = GIVE>
<OBJECT HALL (ACTION COMMON-F)>
<OBJECT PERSON (IN HALL) (ACTION COMMON-F)>
<OBJECT COIN (DESC "token") (ACTION COIN-F)>
<OBJECT BOX (DESC "token") (ACTION BOX-F)>
<OBJECT OTHER (ACTION GIVE)>
<OBJECT EMPTY (ACTION 0)>
<OBJECT INVALID (ACTION 1)>
<ROUTINE GO () <SETG ACTOR ,PERSON> <PERFORM 0 ,COIN ,BOX> <QUIT>>
<ROUTINE PERFORM (N A B)
  <SETG CURRENT .N>
  <SETG DIRECT .A>
  <SETG INDIRECT .B>
  <APPLY <GETP ,ACTOR ,P?ACTION>>
  <APPLY <GETP <LOC ,ACTOR> ,P?ACTION>>
  {extra}
  <APPLY <GETP .A ,P?ACTION>>
  <APPLY <GETP .B ,P?ACTION>>
  <APPLY <GET ,ACTIONS .N>>>
<ROUTINE COMMON-F () <TELL "common ">>
<ROUTINE COIN-F () <TELL "coin ">>
<ROUTINE BOX-F () <TELL "box ">>
<ROUTINE GIVE () <TELL "give">>"#
    );
    let story = Story::new(compile(&source, 3)).unwrap();
    dezorkify::recover_zil(&story, Default::default()).unwrap()
}

#[test]
fn ambiguous_actors_preserve_the_action_property() {
    let result = actor_dispatch(
        "<APPLY <GETP ,ALT-ACTOR ,P?ACTION>> <APPLY <GETP <LOC ,ALT-ACTOR> ,P?ACTION>>",
    );
    assert!(!result.text.contains("WINNER"));
    assert!(result.text.contains("(ACTION V-OFFER)"));
    let dispatch = &result.ir.dispatch.candidates[0];
    assert_eq!(dispatch.actor.len(), 2);
    for &actor in &dispatch.actor {
        let global = &result.ir.globals[usize::from(actor - 16)];
        assert_eq!(global.name, format!("G{}", global.slot));
    }
}

#[test]
fn action_fields_name_only_unshared_callbacks_without_a_player_binding() {
    let result = actor_dispatch("");
    let types = &result.metrics["types"];
    assert!(types["player"].is_null());
    assert!(!result.text.contains("<GLOBAL HERE "));
    let winner = result
        .ir
        .globals
        .iter()
        .find(|g| g.name == "WINNER")
        .unwrap();
    assert_eq!(result.ir.dispatch.candidates[0].actor, [winner.variable]);
    assert_eq!(
        types["named_globals"][winner.variable.to_string()],
        "WINNER"
    );
    assert!(result.text[winner.span.clone().unwrap()].starts_with("<GLOBAL WINNER "));
    assert!(result.text.contains("<SETG WINNER "));
    assert!(result.text.contains("<GETP ,WINNER ,P?ACTION>"));
    assert!(result.text.contains("<GETP <LOC ,WINNER> ,P?ACTION>"));
    assert_eq!(types["named_callbacks"], 2);
    assert_eq!(types["unresolved_callbacks"], 1);
    let property = result
        .ir
        .properties
        .iter()
        .find(|p| p.name == "ACTION")
        .unwrap();
    assert_eq!(types["action_property"], property.id);
    for object in &result.ir.objects {
        let field = &object.fields[0];
        let Some(at) = field.candidate_routine else {
            continue;
        };
        let handler = result.ir.routines.iter().find(|r| r.id == at).unwrap();
        if object.object.name == "token" {
            assert_eq!(handler.name, format!("F-{}", object.symbol));
        } else if handler.name != "V-OFFER" {
            assert_eq!(handler.name, format!("R{at:X}"));
        }
        assert!(result.text[field.span.clone()].contains(&handler.name));
    }
    assert!(result.text.contains("(ACTION V-OFFER)"));
    assert_eq!(
        zap::play(&compile(&result.text, 3), ""),
        "common common coin box give"
    );
}

#[test]
fn recovery_links_syntax_dispatch_and_guarded_writes() {
    use dezorkify::{
        Operand, recover_zil,
        zil_ir::{Effect, Phase},
    };
    use sha2::{Digest, Sha256};

    let bytes = compile(
        r#"<VERSION 3>
<GLOBAL CURRENT 0>
<GLOBAL DIRECT 0>
<GLOBAL INDIRECT 0>
<SYNTAX UNLOCK OBJECT = UNLOCK-IT>
<SYNTAX LOCK OBJECT = LOCK-IT>
<OBJECT DOOR (DESC "door") (ACTION INTERRUPT) (FLAGS OPENBIT)>
<ROUTINE GO () <PERFORM 0 ,DOOR 0> <QUIT>>
<ROUTINE PERFORM (N A B)
  <SETG CURRENT .N>
  <SETG DIRECT .A>
  <SETG INDIRECT .B>
  <COND (<APPLY <GETP .A ,P?ACTION>> <RTRUE>)>
  <APPLY <GET ,ACTIONS .N>>>
<ROUTINE INTERRUPT () <CHANGE ,DOOR>>
<ROUTINE CHANGE (OBJ)
  <COND (<EQUAL? ,CURRENT 0> <FSET .OBJ ,OPENBIT>)
        (T <FCLEAR .OBJ ,OPENBIT>)>
  <RTRUE>>
<ROUTINE UNLOCK-IT () <CHECK-IT 0>>
<ROUTINE LOCK-IT () <CHECK-IT 1> <PERFORM 0 ,DOOR 0>>
<ROUTINE CHECK-IT (ALLOW)
  <COND (<ZERO? .ALLOW> <RFALSE>)>
  <FSET ,DOOR ,OPENBIT>
  <COND (<EQUAL? <RANDOM 2> 1> <CHECK-IT .ALLOW>)>
  <RTRUE>>"#,
        3,
    );
    let story = Story::new(bytes).unwrap();
    let result = recover_zil(&story, Default::default()).unwrap();
    let ir = &result.ir;
    let text = &result.text;
    assert_eq!(*text, zil(&story, &disassemble(&story, &[], true)).unwrap());
    assert_eq!(ir.story.sha256, story.sha256());
    assert_eq!(
        ir.zil_sha256,
        Sha256::digest(text)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    );
    let syntax = ir.syntax.as_ref().unwrap();
    assert_eq!(syntax.alternatives.len(), 2);
    for row in &syntax.alternatives {
        assert!(text[row.span.clone()].starts_with("<SYNTAX "));
        assert_eq!(story.bytes()[row.action_offset as usize] as u16, row.action);
    }
    let d = ir
        .dispatch
        .candidates
        .iter()
        .find(|c| Some(c.routine) == ir.dispatch.perform)
        .unwrap();
    let stage = |phase| {
        d.stages
            .iter()
            .find(|s| s.sources.iter().any(|h| h.phase == phase))
            .unwrap()
    };
    let direct = stage(Phase::Direct);
    assert_eq!(d.entry.stages, [direct.pc]);
    assert!(!direct.continuation.exits.is_empty());
    assert_eq!(direct.continuation.stages, [stage(Phase::Default).pc]);
    let door = ir.objects.iter().find(|o| o.object.name == "door").unwrap();
    assert!(text[door.span.clone()].contains(&door.symbol));
    let field = door
        .fields
        .iter()
        .find(|f| Some(u16::from(f.property)) == direct.sources[0].property)
        .unwrap();
    let property = ir
        .properties
        .iter()
        .find(|p| p.id == field.property)
        .unwrap();
    assert!(text[property.span.clone().unwrap()].contains(&property.name));
    assert_eq!(
        property.offset,
        Some(story.layout().objects + 2 * (u32::from(field.property) - 1))
    );
    let routine = |id| ir.routines.iter().find(|r| r.id == id).unwrap();
    let handler = routine(field.candidate_routine.unwrap());
    let call = handler
        .instructions
        .iter()
        .find_map(|i| i.call.as_ref())
        .unwrap();
    assert_eq!(call.arguments[0].constant(), Some(door.object.id));
    let helper = routine(call.targets.as_ref().unwrap()[0]);
    let paths = &ir.effect_paths;
    let root = paths
        .roots
        .iter()
        .find(|r| r.stage == direct.pc && r.receiver == Some(door.object.id))
        .unwrap();
    let interrupt = &paths.contexts[root.context];
    assert_eq!(interrupt.routine, handler.id);
    let invoke = interrupt
        .sites
        .iter()
        .find(|s| !s.callees.is_empty())
        .unwrap();
    assert_eq!(invoke.operands[1], Some(door.object.id));
    let change = &paths.contexts[invoke.callees[0]];
    assert_eq!(change.routine, helper.id);
    let mut writes = vec![];
    for ins in &helper.instructions {
        if let [Effect::Attribute { object, value, .. }] = ins.effects.as_slice() {
            assert_eq!(*object, Operand::Variable(1));
            let site = change.sites.iter().find(|s| s.pc == ins.insn.pc).unwrap();
            assert_eq!(site.operands[0], Some(door.object.id));
            assert_eq!(site.guards, ins.guards);
            let form = helper
                .forms
                .iter()
                .find(|f| f.origins.contains(&(ins.insn.pc..ins.insn.next)))
                .unwrap();
            assert!(text[form.span.clone()].contains(if *value { "FSET" } else { "FCLEAR" }));
            writes.push((*value, ins.guards[0]));
        }
    }
    assert_eq!(writes.len(), 2);
    assert_ne!(writes[0].0, writes[1].0);
    assert_eq!(writes[0].1.pc, writes[1].1.pc);
    assert_ne!(writes[0].1.when, writes[1].1.when);
    let default = stage(Phase::Default);
    for row in &syntax.alternatives {
        let root = paths
            .roots
            .iter()
            .find(|r| r.stage == default.pc && r.action == Some(row.action))
            .unwrap();
        let handler = &paths.contexts[root.context];
        assert_eq!(Some(handler.routine), row.handler.address);
        let invoke = handler
            .sites
            .iter()
            .find(|s| !s.callees.is_empty())
            .unwrap();
        let check_id = invoke.callees[0];
        let check = &paths.contexts[check_id];
        let write = routine(check.routine)
            .instructions
            .iter()
            .find(|i| {
                matches!(
                    i.effects.as_slice(),
                    [Effect::Attribute { value: true, .. }]
                )
            })
            .unwrap();
        let allowed = row.aliases.iter().any(|word| word.text == "lock");
        let nested = handler.sites.iter().find(|s| s.redispatch);
        assert_eq!(nested.is_some(), allowed);
        if let Some(site) = nested {
            assert!(site.callees.is_empty());
            assert_eq!(site.operands[1..], [Some(0), Some(door.object.id), Some(0)]);
        }
        assert_eq!(invoke.operands[1], Some(u16::from(allowed)));
        assert_eq!(check.sites.iter().any(|s| s.pc == write.insn.pc), allowed);
        assert_eq!(
            check.sites.iter().any(|s| s.callees.contains(&check_id)),
            allowed
        );
    }
    assert!(
        ir.routines
            .iter()
            .flat_map(|r| &r.forms)
            .any(|f| f.origins.len() > 1)
    );
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("input");
    fs::write(&input, story.bytes()).unwrap();
    let run = |path: &str| {
        Command::new(env!("CARGO_BIN_EXE_dezorkify"))
            .current_dir(dir.path())
            .args(["zil", "input", "--ir", path, "--metrics", "metrics.json"])
            .output()
            .unwrap()
    };
    let output = run("ir.json");
    assert!(output.status.success(), "{:?}", output.stderr);
    assert_eq!(output.stdout, text.as_bytes());
    let json: serde_json::Value =
        serde_json::from_slice(&fs::read(dir.path().join("ir.json")).unwrap()).unwrap();
    assert_eq!(json, serde_json::to_value(ir).unwrap());
    assert!(!run("./input").status.success());
    assert_eq!(fs::read(input).unwrap(), story.bytes());
}

#[test]
#[ignore = "requires pinned stories and MLIR"]
fn dispatch_uses_active_slots_and_reaches_both_handler_tables() {
    use dezorkify::zil_ir::Phase;
    for (id, routine, action, direct, indirect, actor) in [
        ("deadline", 0x5182, 193, 191, 192, 184),
        ("suspect", 0x6df8, 242, 240, 241, 234),
        ("zork3", 0x4cba, 188, 186, 187, 179),
    ] {
        let story =
            Story::new(fs::read(play::cached_from("tests/dispatch.toml", id)).unwrap()).unwrap();
        let ir = dezorkify::recover_zil(&story, Default::default())
            .unwrap()
            .ir;
        assert_eq!(ir.dispatch.perform, Some(routine), "{id}");
        let candidate = ir
            .dispatch
            .candidates
            .iter()
            .find(|c| c.routine == routine)
            .unwrap();
        assert_eq!(candidate.action, [action]);
        assert_eq!(candidate.direct, [direct]);
        assert_eq!(candidate.indirect, [indirect]);
        assert_eq!(candidate.actor, [actor]);
        assert!(candidate.room.is_empty());
        for phase in [
            Phase::Actor,
            Phase::Room,
            Phase::Preaction,
            Phase::Direct,
            Phase::Indirect,
            Phase::Default,
        ] {
            assert!(
                candidate
                    .stages
                    .iter()
                    .flat_map(|s| &s.sources)
                    .any(|h| h.phase == phase),
                "{id} {phase:?}"
            );
        }
    }
}

#[test]
fn property_call_distinguishes_dispatch_from_a_guarded_event() {
    let source = r#"<VERSION 3>
<GLOBAL CURRENT 0>
<GLOBAL DIRECT 0>
<GLOBAL INDIRECT 0>
<GLOBAL DONE 0>
<SYNTAX FIX OBJECT = FIX-IT>
<OBJECT LOCK (DESC "lock") (ACTION CHECK-LOCK)>
<OBJECT KEY (DESC "key") (ACTION CHECK-KEY)>
<ROUTINE GO () <PERFORM 0 ,LOCK ,KEY> <QUIT>>
<ROUTINE PERFORM (N A B)
  <SETG CURRENT .N> <SETG DIRECT .A> <SETG INDIRECT .B>
  <COND (<APPLY <GETP .A ,P?ACTION>> <RTRUE>)>
  <APPLY <GET ,ACTIONS .N>>>
<ROUTINE FIX-IT () <NOTIFY ,DIRECT 2>>
<ROUTINE NOTIFY (OBJ EVENT) <APPLY <GETP .OBJ ,P?ACTION> .EVENT>>
<ROUTINE CHECK-LOCK ("OPT" EVENT)
  <COND (<EQUAL? .EVENT 2> <SETG DONE 1>)>
  <RFALSE>>
<ROUTINE CHECK-KEY () <RFALSE>>"#;
    let story = Story::new(compile(source, 3)).unwrap();
    let ir = dezorkify::recover_zil(&story, Default::default())
        .unwrap()
        .ir;
    let lock = ir
        .objects
        .iter()
        .find(|e| e.object.name == "lock")
        .unwrap()
        .object
        .id;
    let g = &ir.effect_paths;
    let direct = &g.contexts[g
        .roots
        .iter()
        .find(|r| r.receiver == Some(lock))
        .unwrap()
        .context];
    let fix = &g.contexts[g.roots.iter().find(|r| r.action.is_some()).unwrap().context];
    let notify = &g.contexts[fix.sites[0].callees[0]];
    assert_eq!(notify.arguments, [None, Some(2)]);
    let site = &notify.sites[0];
    assert!(!site.unresolved);
    let property = site.property_call.as_ref().unwrap();
    assert_eq!(property.candidates.len(), 1);
    let event = &g.contexts[property
        .candidates
        .iter()
        .find(|c| c.receiver == lock)
        .unwrap()
        .context];
    assert_eq!(direct.routine, event.routine);
    assert!(direct.sites.is_empty());
    assert_eq!(event.arguments, [Some(2)]);
    assert_eq!(event.sites.len(), 1);
    assert_eq!(event.sites[0].guards.len(), 1);
    assert_eq!(event.sites[0].operands[1], Some(1));
}

#[test]
fn timer_effect_has_a_callback_root() {
    let story = Story::new(play::compile("keys", 5)).unwrap();
    let ir = dezorkify::recover_zil(&story, Default::default())
        .unwrap()
        .ir;
    let g = &ir.effect_paths;
    let root = g
        .callbacks
        .iter()
        .find(|c| {
            ir.routines
                .iter()
                .find(|b| b.id == c.routine)
                .unwrap()
                .instructions
                .iter()
                .any(|i| i.insn.pc == c.pc && i.insn.op == dezorkify::Op::ReadChar)
        })
        .unwrap();
    assert!(g.roots.is_empty());
    let tick = &g.contexts[root.context];
    assert!(tick.sites.iter().any(|s| s.operands == [Some(17)]));
}

#[test]
fn effect_calls_forget_conflicting_and_clobbered_inputs() {
    let story = Story::new(compile(
        r#"<VERSION 5>
<GLOBAL SAVED 0>
<GLOBAL TICKS 0>
<ROUTINE GO () <INPUT 1 1 ,TIMER> <QUIT>>
<ROUTINE TIMER ("AUX" X Y)
  <SETG SAVED 3>
  <COND (<EQUAL? ,TICKS 1> <SET X 2> <SET Y 7>)
        (T <SET X 4> <SET Y 7>)>
  <UPDATE>
  <REPORT .X .Y ,SAVED>>
<ROUTINE UPDATE () <COND (<ZERO? ,TICKS> <SETG SAVED 5>) (T <SETG SAVED 6>)>>
<ROUTINE REPORT (A B C) <SETG TICKS .B> <RTRUE>>"#,
        5,
    ))
    .unwrap();
    let ir = dezorkify::recover_zil(&story, Default::default())
        .unwrap()
        .ir;
    let g = &ir.effect_paths;
    let timer = &g.contexts[g.callbacks[0].context];
    assert_eq!(
        timer.sites.iter().filter(|s| !s.callees.is_empty()).count(),
        2
    );
    let report = &g.contexts[timer.sites.last().unwrap().callees[0]];
    assert_eq!(report.arguments, [None, Some(7), None]);
    assert_eq!(report.sites[0].operands[1], Some(7));
}

#[test]
fn story_queue_tracks_potential_calls_separately_from_execution() {
    let bytes = zap::compile("queue");
    assert_eq!(zap::play(&bytes, ""), "recurring\nrecurring\nsingle\n");
    let story = Story::new(bytes).unwrap();
    let ir = dezorkify::recover_zil(&story, Default::default())
        .unwrap()
        .ir;
    let paths = &ir.effect_paths;
    assert!(paths.callbacks.is_empty() && paths.roots.is_empty());
    let [q] = paths.queues.as_slice() else {
        panic!("{paths:?}")
    };
    assert_eq!((q.stride, q.limit), (6, 18));
    assert_eq!(
        (q.enabled.offset, q.delay.offset, q.callback_offset),
        (0, 2, 4)
    );
    let [disabled, single, recurring] = q.registrations.as_slice() else {
        panic!("{q:?}")
    };
    for (registration, delay, enabled) in [(disabled, 1, 0), (single, 2, 1), (recurring, 65535, 1)]
    {
        let context = &paths.contexts[registration.context.unwrap()];
        assert_eq!(
            context.routine,
            story.layout().routine(registration.packed.unwrap())
        );
        let [schedule, flag] = registration.writes.as_slice() else {
            panic!("{registration:?}")
        };
        assert_eq!(
            (schedule.offset, schedule.value),
            (q.delay.offset, Some(delay))
        );
        assert_eq!((flag.offset, flag.value), (q.enabled.offset, Some(enabled)));
    }
    assert_eq!(paths.contexts.len(), 3);
}

#[test]
fn queue_requires_shared_records_and_keeps_unknown_targets() {
    let recover = |src: &str| {
        let story = Story::new(compile(src, 3)).unwrap();
        dezorkify::recover_zil(&story, Default::default())
            .unwrap()
            .ir
            .effect_paths
    };
    let src = include_str!("fixtures/queue.zil");
    let (prefix, scan) = src.split_once("<ROUTINE SCAN ").unwrap();
    let different = format!(
        "{prefix}<ROUTINE SCAN {}",
        scan.replace(",EVENTS", ",OTHER")
    );
    assert!(recover(&different).queues.is_empty());
    let unknown = src.replace("DISABLED 1", "<RANDOM 2> 1");
    let paths = recover(&unknown);
    let reg = &paths.queues[0].registrations[0];
    assert!(reg.packed.is_none() && reg.context.is_none());
    assert_eq!(paths.contexts.len(), 2);
}

#[test]
#[ignore = "requires pinned stories and MLIR"]
fn thief_daemon_reaches_egg_helper_from_the_turn_queue() {
    let story =
        Story::new(fs::read(play::cached_from("tests/dispatch.toml", "zork1")).unwrap()).unwrap();
    use dezorkify::zil_ir::Term::*;
    let ir = dezorkify::recover_zil(&story, Default::default())
        .unwrap()
        .ir;
    let body = ir.routines.iter().find(|b| b.id == 55944).unwrap();
    let [walk] = body.traversals.as_slice() else {
        panic!("{:?}", body.traversals)
    };
    assert_eq!(
        (walk.child, walk.sibling, walk.owner),
        (55953, 55962, Some(Constant(164)))
    );
    assert_eq!(walk.moves, [55980]);
    let expr = |pc| body.guard_expressions.iter().find(|e| e.pc == pc).unwrap();
    let item = Some(Item(walk.sibling));
    assert_eq!(expr(55972).operands, [item, Some(Constant(12))]);
    assert_eq!(
        expr(55976).operands,
        [Some(Result(55972)), Some(Constant(0))]
    );
    assert_eq!(expr(55980).operands, [item, Some(Variable(1))]);
    let egg = expr(55986);
    assert_eq!(egg.operands, [item, Some(Constant(105))]);
    assert!(egg.invalidated_by.contains(&55980));
    assert!(egg.stale_at.contains(&55990));
    let g = ir.effect_paths;
    let [q] = g.queues.as_slice() else {
        panic!("{:?}", g.queues)
    };
    assert_eq!(q.base, dezorkify::Operand::Variable(47));
    assert_eq!((q.initial_base, q.stride), (Some(9134), 6));
    assert_eq!((q.scanner, q.advance, q.countdown), (22092, 22177, 22154));
    assert_eq!((q.enabled.read, q.delay.read), (22136, 22143));
    let [invoke] = q.invocations.as_slice() else {
        panic!("{q:?}")
    };
    assert_eq!((invoke.read, invoke.pc), (22163, 22167));
    assert!(invoke.guards.iter().any(|g| g.pc == 22159 && !g.when));
    assert_eq!((q.lookup.routine, q.lookup.write), (22030, 22068));
    let reg = |pc| q.registrations.iter().find(|r| r.pc == pc).unwrap();
    let start = reg(20716);
    assert_eq!((start.routine, start.packed), (20693, Some(33921)));
    let via = start.via.as_ref().unwrap();
    assert_eq!((via.routine, via.pc), (22010, 22017));
    let delay = &start.writes[0];
    assert_eq!((delay.pc, delay.value), (22023, Some(65535)));
    for (pc, write, value) in [(56539, 56546, 1), (57195, 57202, 0)] {
        let r = reg(pc);
        assert_eq!(r.context, start.context);
        assert!(r.via.is_none());
        let w = &r.writes[0];
        assert_eq!(
            (w.offset, w.pc, w.value),
            (q.enabled.offset, write, Some(value))
        );
    }
    let daemon = &g.contexts[start.context.unwrap()];
    assert_eq!(daemon.routine, 67842);
    let call = daemon.sites.iter().find(|s| s.pc == 67894).unwrap();
    let helper = &g.contexts[call.callees[0]];
    assert_eq!(helper.routine, 55944);
    assert_eq!(helper.arguments, [Some(82)]);
    assert!(
        helper
            .sites
            .iter()
            .any(|s| s.pc == 55990 && s.operands == [Some(29), Some(1)])
    );
}

#[test]
#[ignore = "requires ZILF and MLIR"]
fn symbolic_guards_preserve_stack_pairs_and_saved_globals() {
    use dezorkify::{Op, zil_ir::Term::*};
    let bytes = zap::compile("guards");
    assert_eq!(zap::play(&bytes, ""), "3/0\n");
    let ir = dezorkify::recover_zil(&Story::new(bytes).unwrap(), Default::default())
        .unwrap()
        .ir;
    let b = ir
        .routines
        .iter()
        .find(|b| b.instructions.iter().any(|i| i.insn.op == Op::ClearAttr))
        .unwrap();
    let pc = |op| {
        b.instructions
            .iter()
            .find(|i| i.insn.op == op)
            .unwrap()
            .insn
            .pc
    };
    let expr = |op| b.guard_expressions.iter().find(|e| e.pc == pc(op)).unwrap();
    let cmp = expr(Op::Jg);
    assert_eq!(cmp.operands, [None, None]);
    let source = b.instructions.iter().find(|i| i.insn.pc == cmp.pc).unwrap();
    assert_eq!(cmp.alternatives.len(), 2);
    for arm in &cmp.alternatives {
        let path = source
            .origin_paths
            .iter()
            .find(|p| (p.join, p.incoming) == (arm.join, arm.incoming))
            .unwrap();
        let pair = if path
            .guards
            .iter()
            .find(|g| g.pc == pc(Op::Jz))
            .unwrap()
            .when
        {
            [9, 2]
        } else {
            [4, 8]
        };
        assert_eq!(arm.operands, pair.map(|v| Some(Constant(v))));
    }
    let flag = expr(Op::TestAttr);
    assert!(!flag.stale_at.contains(&pc(Op::ClearAttr)));
    assert!(flag.invalidated_by.contains(&pc(Op::ClearAttr)));
    assert!(flag.stale_at.contains(&pc(Op::Store)));
    let saved = b
        .guard_expressions
        .iter()
        .rfind(|n| n.op == Op::Jg)
        .unwrap();
    assert_eq!(saved.operands, [Some(Variable(16)), Some(Constant(1))]);
    let call = b.instructions.iter().find(|i| i.call.is_some()).unwrap();
    assert_eq!(saved.invalidated_by, [call.insn.pc]);
    assert!(saved.stale_at.contains(&saved.pc));
}

#[test]
fn initial_words_distinguish_missing_properties_and_bounded_static_tables() {
    let source = r#"<VERSION 3>
<PROPDEF COST 13>
<OBJECT TOKEN (DESC "token") (COST 5)>
<OBJECT CHIP (DESC "chip")>
<GLOBAL PRICE-LIST <LTABLE (PURE) 7 258 0 32767>>
<GLOBAL TRUNCATED <TABLE (PURE) 1024 19>>
<GLOBAL EMPTY-LIST <TABLE (PURE) 0>>
<GLOBAL MUTABLE <LTABLE 499>>
<ROUTINE GO ()
    <TELL N <GET ,PRICE-LIST 2> "/" N <GET ,TRUNCATED 1> "/" N <GET ,EMPTY-LIST 0> "/"
          N <GET ,MUTABLE 1> "/" N <GETP ,TOKEN ,P?COST> "/" N <GETP ,CHIP ,P?COST>>
    <QUIT>>"#;
    let story = Story::new(compile(source, 3)).unwrap();
    assert_eq!(zap::play(story.bytes(), ""), "258/19/0/499/5/13");
    let result = dezorkify::recover_zil(&story, Default::default()).unwrap();
    let ir = result.ir;
    let property = ir
        .objects
        .iter()
        .find(|o| o.object.name == "token")
        .unwrap()
        .object
        .properties[0]
        .id;
    assert_eq!(ir.properties[usize::from(property - 1)].default, Some(13));
    assert!(ir.attributes.iter().all(|a| a.default.is_none()));
    let words = |slot: usize| ir.globals[slot].counted_words.as_deref();
    assert_eq!(words(0), Some([7, 258, 0, 32767].as_slice()));
    assert_eq!(words(1), None);
    assert_eq!(words(2), Some([].as_slice()));
    assert_eq!(words(3), None);
}

#[test]
fn initial_memory_is_opt_in_and_excludes_file_padding() {
    let mut bytes = compile(
        r#"<VERSION 3>
<GLOBAL DATA <TABLE (PURE) 17 42>>
<ROUTINE GO () <TELL N <GET ,DATA 1>> <QUIT>>"#,
        3,
    );
    let length = bytes.len();
    bytes.extend([0x55, 0xaa]);
    let story = Story::new(bytes).unwrap();
    let default = dezorkify::recover_zil(&story, Default::default()).unwrap();
    assert!(
        serde_json::to_value(default.ir)
            .unwrap()
            .get("initial_memory")
            .is_none()
    );
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("input"), story.bytes()).unwrap();
    let run = |flags: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_dezorkify"))
            .current_dir(dir.path())
            .args(["zil", "input", "--initial-memory"])
            .args(flags)
            .output()
            .unwrap()
    };
    assert!(!run(&[]).status.success());
    let result = run(&["--ir", "data.json"]);
    assert!(result.status.success(), "{:?}", result.stderr);
    assert_eq!(result.stdout, default.text.as_bytes());
    let json: serde_json::Value =
        serde_json::from_slice(&fs::read(dir.path().join("data.json")).unwrap()).unwrap();
    assert_eq!(json["options"]["initial_memory"], true);
    let image = &json["initial_memory"];
    let word = |at: usize| u16::from_be_bytes([story.bytes()[at], story.bytes()[at + 1]]);
    for (field, at) in [
        ("high", 4),
        ("initial_pc", 6),
        ("objects", 10),
        ("globals", 12),
        ("static_base", 14),
    ] {
        assert_eq!(image[field], word(at));
    }
    assert_eq!(
        image["bytes"],
        serde_json::to_value(&story.bytes()[..length]).unwrap()
    );
}

#[test]
fn short_room_destinations_and_word_exit_callbacks() {
    let original = compile(
        r#"<VERSION 5>
<DIRECTIONS NORTH>
<PROPDEF NORTH 0
 (NORTH TO N:FIX = <BYTE .N>)
 (NORTH PER F:FCN = <WORD .F>)>
<OBJECT GATE (NORTH PER CROSS)>
<OBJECT PATH (NORTH TO 1)>
<SYNTAX TEST = CROSS>
<ROUTINE CROSS () <RETURN 42>>
<ROUTINE GO ()
  <TELL N <GETB <GETPT ,PATH ,P?NORTH> 0> " " N <APPLY <GETP ,GATE ,P?NORTH>>>
  <QUIT>>"#,
        5,
    );
    let story = Story::new(original).unwrap();
    let source = zil(&story, &disassemble(&story, &[], true)).unwrap();
    assert!(source.contains("(NORTH PER "), "{source}");
    assert_eq!(zap::play(&compile(&source, 5), ""), "1 42");
}

#[test]
fn a_reassigned_scan_base_keeps_its_runtime_sign_test() {
    let original = compile(
        r#"<VERSION 5>
<GLOBAL BASE <TABLE (BYTE) 10 20 30 40>>
<ROUTINE GO ()
  <COND (<INTBL? 30 ,BASE 4 1> <SETG BASE -1>)>
  <COND (<L? ,BASE 0> <TELL "negative">)>
  <QUIT>>"#,
        5,
    );
    let story = Story::new(original).unwrap();
    let source = zil(&story, &disassemble(&story, &[], true)).unwrap();
    assert!(source.contains("<L? ,G"), "{source}");
    assert_eq!(zap::play(&compile(&source, 5), ""), "negative");
}

#[test]
fn signed_comparison_does_not_hide_a_scan_table_global() {
    let original = compile(
        r#"<VERSION 5>
<GLOBAL INDEX-TABLE <TABLE (BYTE) 10 20 30 40>>
<ROUTINE GO () <CHECK>>
<ROUTINE CHECK ("AUX" SLOT)
  <SET SLOT <INTBL? 30 ,INDEX-TABLE 4 1>>
  <COND (<L? ,INDEX-TABLE 0> <TELL "high ">)>
  <TELL N <- .SLOT ,INDEX-TABLE>>
  <QUIT>>"#,
        5,
    );
    let story = Story::new(original).unwrap();
    let source = zil(&story, &disassemble(&story, &[], true)).unwrap();
    assert!(source.contains("(BYTE) 10 20 30 40"), "{source}");
    assert!(!source.contains("<L? ,G"), "{source}");
    assert_eq!(zap::play(&compile(&source, 5), ""), "2");
}

#[test]
fn direction_and_price_can_share_a_property() {
    let original = compile(
        r#"<VERSION 3>
<DIRECTIONS NORTH>
<PROPDEF NORTH 0 (NORTH TO R:OBJECT = <OBJECT .R>) (NORTH N:FIX = <WORD .N>)>
<ROOM RM (NORTH TO RM)>
<OBJECT COIN (NORTH 24)>
<ROUTINE GO () <TELL N <GETP ,RM ,P?NORTH> " " N <GETP ,COIN ,P?NORTH>> <QUIT>>"#,
        3,
    );
    assert_eq!(
        zap::play(&rebuild(&original, 3), ""),
        zap::play(&original, "")
    );
}

#[test]
fn adjective_number_gap_without_an_existing_synonym() {
    let original = compile(
        r#"<VERSION 3>
<VOC "PURPLE" ADJ>
<VOC "PALE" ADJ>
<VOC "PURPLE-ADJ" ADJ>
<ROUTINE GO () <TELL N <GETB ,W?PURPLE 5> " " N <GETB ,W?PALE 5>> <QUIT>>"#,
        3,
    );
    assert_eq!(zap::play(&rebuild(&original, 3), ""), "253 254");
}
