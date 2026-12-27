//! What a story means by an interpretation of its code, against stories whose meaning is known.
#[path = "common/exits.rs"]
mod exits;
#[path = "common/grammar.rs"]
mod grammar;
#[path = "common/make.rs"]
mod make;
#[path = "common/play.rs"]
mod play;
#[path = "common/world.rs"]
mod world;

use dezorkify::{
    Facts, Story,
    idioms::{Act, Attribute, Datum, Exit, Exits, Extent, Kind, Rule, Test},
    interpret,
};
use serde_json::Value as Json;
use std::collections::BTreeSet;
use world::{LINE, PARSE, World, no_facts};

const SWITCH: u8 = 18;
const DOOR: u16 = 7;

/// Reads lines and goes to where the first word says.
const START: &str = "main(0)
    again:
    READ
    loadw PARSE 1 -> g20
    call @getter g20 16 -> g17
    jz g17 ?again
    call @go -> g21
    jump again
getter(3)
    loadb l1 FLAGS -> l3
    test l3 l2 ?~rfalse
    loadb l1 NUMBER -> sp
    ret_popped
enter(1)
    insert_obj 6 l1
    store 16 l1
    rtrue
refuse(1 3)
    ret l1
second(1)
    jz l1 ?~given
    store 1 2
    given:
    ret l1
random(0)
    random 3 -> sp
    ret_popped
other(1)
    test_attr l1 3 ?rtrue
    rfalse
";

/// One case for each size of the data. Nothing is known of 8, and no code has 6.
const GO: &str = "go(4)
    get_prop_addr g16 g17 -> l1
    jz l1 ?rfalse
    get_prop_len l1 -> l2
    je l2 1 ?~two
    loadb l1 0 -> sp
    call @enter sp -> sp
    ret_popped
    two:
    je l2 2 ?~three
    loadw l1 0 -> sp
    print_paddr sp
    rtrue
    three:
    je l2 3 ?~four
    loadw l1 0 -> sp
    call sp -> l3
    jz l3 ?rfalse
    call @enter l3 -> sp
    rtrue
    four:
    je l2 4 ?~five
    loadb l1 1 -> sp
    load sp -> sp
    jz sp ?shut
    loadb l1 0 -> sp
    call @enter sp -> sp
    rtrue
    shut:
    loadw l1 1 -> l4
    jz l4 ?rtrue
    print_paddr l4
    rtrue
    five:
    je l2 5 ?~seven
    add l1 1 -> sp
    loadb sp 0 -> l3
    test_attr l3 11 ?~closed
    loadb l1 0 -> l3
    jump last
    closed:
    loadw l1 1 -> sp
    print_paddr sp
    rtrue
    last:
    call @enter l3 -> sp
    rtrue
    seven:
    je l2 7 ?~rfalse
    loadb l1 1 -> sp
    call @other sp -> sp
    jz sp ?rfalse
    loadb l1 0 -> sp
    call @enter sp -> sp
    rtrue
";

fn world(version: u8) -> World<'static> {
    let (read, flags, number) = match version {
        3 => (format!("sread {LINE} {PARSE}"), "4", "5"),
        4 => (format!("sread {LINE} {PARSE}"), "6", "7"),
        _ => (
            format!("storeb {LINE} 1 0\n aread {LINE} {PARSE} 0 0 -> sp"),
            "6",
            "7",
        ),
    };
    let code = format!("{START}{GO}")
        .replace("READ", &read)
        .replace("PARSE", &PARSE.to_string())
        .replace("FLAGS", flags)
        .replace("NUMBER", number);
    let code = match version {
        3 => code,
        _ => code.replace("call ", "call_vs "),
    };
    let room = |all: &[(u8, &str)]| {
        let all = all.iter().map(|&(number, data)| (number, data.to_string()));
        (0, all.collect::<Vec<_>>())
    };
    let plain = room(&[]);
    World {
        version,
        code,
        texts: vec![("wall", "a wall is there"), ("shut", "it is shut")],
        objects: vec![
            room(&[
                (31, "2"),
                (30, "@wall"),
                (29, "@second 0"),
                (28, "3 18 @shut"),
            ]),
            room(&[
                (31, "3"),
                (30, "1 7 @shut 0"),
                (29, "@refuse 0"),
                (28, "3 18 =0"),
            ]),
            room(&[
                (31, "1 7 0 0 0 0"),
                (30, "1 7 0 0 0 0 0"),
                (29, "@random 0"),
                (28, "0"),
            ]),
            plain.clone(),
            plain.clone(),
            (1, Vec::new()),
            plain,
        ],
        words: vec![
            ("east", vec![16, 30]),
            ("lamp", vec![128, 9]),
            ("north", vec![16, 31]),
            ("south", vec![16, 29]),
            ("up", vec![48, 29]),
            ("west", vec![16, 28]),
        ],
    }
}

/// The story of a world, which starts in its first room.
fn story(world: &World) -> Story {
    let mut bytes = world.story();
    bytes[0x40 + 1] = 1;
    Story::new(bytes).unwrap()
}

fn interpreted(story: &Story, facts: &Json) -> Exits {
    let facts = Facts::read(facts.to_string().as_bytes(), story).unwrap();
    let idioms = interpret(story, &facts).unwrap();
    assert!(idioms.interpretation);
    assert_eq!(idioms.story, story.sha256());
    idioms.exits
}

fn derive(world: &World) -> Exits {
    let story = story(world);
    interpreted(&story, &no_facts(&story))
}

fn exit(exits: &Exits, object: u16, direction: u8) -> &Exit {
    let mut all = exits.exits.iter();
    all.find(|e| (e.object, e.direction) == (object, direction))
        .unwrap()
}

fn rule(exits: &Exits, size: u16) -> Option<&Rule> {
    exits.readers[0].rules.iter().find(|rule| rule.size == size)
}

#[test]
fn directions_are_what_the_story_takes_from_its_words() {
    for version in [3, 4, 5, 8] {
        let world = world(version);
        let exits = derive(&world);
        let known: Vec<_> = exits
            .directions
            .iter()
            .map(|d| (d.number, d.words.join(" ")))
            .collect();
        let expected = [(28, "west"), (29, "south up"), (30, "east"), (31, "north")];
        assert_eq!(
            known,
            expected.map(|(n, words)| (n, words.to_string())),
            "{version}"
        );
        let by = exits.directions.iter().flat_map(|d| &d.by);
        let story = story(&world);
        for &pc in by {
            let call = story.decode(pc).unwrap();
            assert_eq!(
                call.routine_address(story.layout()),
                Some(world.address("getter"))
            );
        }
    }
}

#[test]
fn each_size_has_the_meaning_that_the_code_gives_it() {
    for version in [3, 4, 5, 8] {
        let world = world(version);
        let exits = derive(&world);
        let at = |name| Some(world.address(name));
        let to = |object, direction| {
            let exit = exit(&exits, object, direction);
            (exit.kind, exit.to)
        };
        assert_eq!(to(1, 31), (Kind::To, Some(2)));
        assert_eq!(to(1, 30), (Kind::Text, None));
        assert_eq!(exit(&exits, 1, 30).text, at("wall"));
        let second = exit(&exits, 1, 29);
        assert_eq!((second.kind, second.routine), (Kind::Routine, at("second")));
        assert_eq!(second.returns, Some(vec![2]));
        assert_eq!(to(1, 28), (Kind::Global, Some(3)));
        let global = exit(&exits, 1, 28);
        assert_eq!((global.global, global.text), (Some(SWITCH), at("shut")));
        assert_eq!(to(2, 30), (Kind::Attribute, Some(1)));
        let door = exit(&exits, 2, 30);
        let open = Attribute {
            object: DOOR,
            number: 11,
            set: true,
        };
        assert_eq!((door.attribute, door.text), (Some(open), at("shut")));
        // Locals start with 0 from version 5 on.
        let first = if version < 5 { vec![3] } else { vec![] };
        assert_eq!(exit(&exits, 2, 29).returns, Some(first));
        assert_eq!(exit(&exits, 2, 28).text, None);
        assert_eq!(to(3, 31), (Kind::Unknown, None));
        assert_eq!(to(3, 30), (Kind::Unclear, Some(1)));
        assert_eq!(
            (to(3, 29), exit(&exits, 3, 29).returns.clone()),
            ((Kind::Routine, None), None)
        );
        // There is no object with this number.
        assert_eq!(to(3, 28), (Kind::Unknown, None));
        assert_eq!(exits.exits.len(), 12);
        assert_eq!(exits.extent, Extent::Partial);
        assert_eq!(exits.missing, ["2 exits are unknown"]);
    }
}

#[test]
fn a_deed_names_its_evidence() {
    let world = world(5);
    let exits = derive(&world);
    let story = story(&world);
    let reader = &exits.readers[0];
    assert_eq!(reader.routine, world.address("go"));
    assert_eq!(story.decode(reader.at).unwrap().op.name(), "get_prop_addr");
    let deeds = &rule(&exits, 4).unwrap().deeds;
    let [enter, print] = &deeds[..] else {
        panic!("{deeds:?}")
    };
    assert_eq!((enter.act, enter.datum), (Act::Enter, Datum::Byte(0)));
    assert_eq!(enter.tests, [(Test::Is(Datum::Variable(1), 0), false)]);
    assert_eq!(story.decode(enter.by).unwrap().op.name(), "insert_obj");
    assert!(enter.by > world.address("enter") && enter.at > world.address("go.four"));
    assert_eq!(
        (print.act, print.datum, print.by),
        (Act::Print, Datum::Word(2), print.at)
    );
    let shut = [
        (Test::Is(Datum::Word(2), 0), false),
        (Test::Is(Datum::Variable(1), 0), true),
    ];
    assert_eq!(print.tests, shut);
    let unclear = &rule(&exits, 7).unwrap().deeds[0];
    assert_eq!(unclear.unclear.len(), 1);
    assert_eq!(story.decode(unclear.unclear[0]).unwrap().op.name(), "jz");
    // Size 6 is in the data, and size 5 has the tests of an address that is added up.
    assert!(rule(&exits, 6).unwrap().deeds.is_empty() && rule(&exits, 8).is_none());
    let mut doors = rule(&exits, 5).unwrap().deeds.iter();
    let door = doors.find(|deed| deed.act == Act::Enter).unwrap();
    assert_eq!(door.tests, [(Test::Attribute(Datum::Byte(1), 11), true)]);
}

#[test]
fn exits_are_what_happens_in_play() {
    for version in [3, 5] {
        let world = world(version);
        let exits = derive(&world);
        for lines in [&[][..], &["lamp"]] {
            let words = exits::words(&exits);
            let played = exits::play(story(&world).bytes(), &exits, lines, &words);
            assert_eq!(played.wrong, [""; 0]);
            assert_eq!(played.others, BTreeSet::new());
            assert_eq!(played.places, 3);
            // Where locals can start with another value than 0, one more routine leads somewhere.
            assert_eq!(played.exits.len(), if version < 5 { 11 } else { 10 });
            let sum = |kind| played.kinds[&kind].agree;
            assert!(sum(Kind::To) >= 2 && sum(Kind::Text) >= 1);
            assert!(sum(Kind::Global) >= 2 && sum(Kind::Attribute) >= 1);
        }
    }
}

#[test]
fn play_shows_a_wrong_exit() {
    let world = world(3);
    let mut exits = derive(&world);
    let words = exits::words(&exits);
    let wrong = |exits: &Exits| {
        exits::play(story(&world).bytes(), exits, &[], &words)
            .wrong
            .len()
    };
    let index = exits.exits.iter().position(|e| e.to == Some(2)).unwrap();
    exits.exits[index].to = Some(3);
    assert!(wrong(&exits) > 0);
    exits.exits[index].kind = Kind::Text;
    assert!(wrong(&exits) > 0);
}

/// A world whose code differs in one place.
fn changed(old: &str, new: &str) -> Exits {
    let mut world = world(3);
    assert!(world.code.contains(old), "{old}");
    world.code = world.code.replacen(old, new, 1);
    derive(&world)
}

#[test]
fn a_story_whose_code_does_not_fit_has_no_exits() {
    // The size is not tested, nothing moves, and the number is always the same.
    let lines = [
        ("insert_obj 6 l1", "set_attr l1 6"),
        ("get_prop_addr g16 g17", "get_prop_addr g16 31"),
    ];
    for (old, new) in lines {
        let exits = changed(old, new);
        assert!(exits::silent(&exits), "{new}: {exits:?}");
    }
}

#[test]
fn numbers_that_no_word_gives_are_missing() {
    let lines = [
        // Another table than that of the input, a number that is no property, and no word.
        ("loadw 2688 1 -> g20", "loadw 2600 1 -> g20"),
        ("loadb l1 5 -> sp", "loadb l1 4 -> sp"),
        ("call @getter g20 16", "call @getter 9 16"),
    ];
    for (old, new) in lines {
        let exits = changed(old, new);
        assert_eq!(
            (exits.extent, exits.readers.len()),
            (Extent::Partial, 1),
            "{new}"
        );
        assert!(
            exits.directions.is_empty() && exits.exits.is_empty(),
            "{new}"
        );
        assert!(exits.missing[0].starts_with("no word"), "{new}");
    }
}

#[test]
fn a_byte_of_a_word_can_be_the_number() {
    let exits = changed("call @getter g20 16 -> g17", "loadb g20 5 -> g17");
    // All words have one then.
    let all: usize = exits.directions.iter().map(|d| d.words.len()).sum();
    assert_eq!(all, 6);
}

#[test]
fn one_of_two_ways_is_unknown() {
    let twice = "loadb l1 0 -> sp
        jz g16 ?~one
        loadb l1 0 -> sp
        call @enter 2 -> sp
        one:";
    let exits = changed("loadb l1 0 -> sp", twice);
    assert_eq!(exit(&exits, 1, 31).kind, Kind::To);
    let other = "jz g18 ?one
        add l1 0 -> sp
        loadb sp 1 -> sp
        call @enter sp -> sp
        rtrue
        one:
        loadb l1 0 -> sp";
    let mut world = world(3);
    world.code = world
        .code
        .replacen("loadb l1 0 -> sp", other, 1)
        .replace("je l2 1 ?~two", "je l2 1 5 ?~two");
    let exits = derive(&world);
    assert_eq!(exit(&exits, 2, 30).kind, Kind::Unknown);
}

#[test]
fn a_condition_is_one_of_every_way() {
    let exits = changed(
        "shut:",
        "shut:
        jz g19 ?no
        loadb l1 0 -> sp
        call @enter sp -> sp
        rtrue
        no:",
    );
    let exit = exit(&exits, 1, 28);
    assert_eq!((exit.kind, exit.to, exit.global), (Kind::To, Some(3), None));
}

#[test]
fn a_test_that_does_not_decide_is_no_condition() {
    let exits = changed("jz sp ?shut", "jz sp ?on\n new_line\n on:");
    let exit = exit(&exits, 1, 28);
    assert_eq!((exit.kind, exit.to, exit.global), (Kind::To, Some(3), None));
    let deeds = &rule(&exits, 4).unwrap().deeds;
    assert!(deeds[0].act == Act::Enter && deeds[0].tests.is_empty());
}

#[test]
fn a_word_can_be_an_argument_of_a_routine_between() {
    let mut world = world(3);
    let relay = "call @relay g19 g20 -> g17";
    world.code = world.code.replace("call @getter g20 16 -> g17", relay);
    world.code += "relay(2)
        call @getter l2 16 -> sp
        ret_popped";
    let exits = derive(&world);
    assert_eq!(exits.directions.len(), 4);
    assert_eq!(exits.exits.len(), 12);
}

#[test]
fn facts_say_what_runs_and_what_is_assumed() {
    let world = world(3);
    let story = story(&world);
    let mut facts = no_facts(&story);
    facts["assumes"] = serde_json::json!(["TABLES"]);
    facts["facts"][0]["assumes"] = serde_json::json!(["TABLES"]);
    let exits = interpreted(&story, &facts);
    let deed = &rule(&exits, 1).unwrap().deeds[0];
    assert!(deed.assumes.iter().eq(["TABLES"]));
    // No run comes to the code for a size.
    let two = world.address("go.two");
    let three = world.address("go.three");
    for routine in facts["routines"].as_array_mut().unwrap() {
        for row in routine["code"].as_array_mut().unwrap() {
            if (two.into()..three.into()).contains(&row[0].as_u64().unwrap()) {
                row[1] = 1.into();
            }
        }
    }
    let exits = interpreted(&story, &facts);
    assert_eq!(exit(&exits, 1, 31).kind, Kind::To);
    assert_eq!(exit(&exits, 1, 30).kind, Kind::Unknown);
}

/// `IDIOMS` is a directory with a story `NAME.story`, its facts `NAME.json` and, if play has to
/// start with some lines, `NAME.txt` for each name.
#[test]
fn idioms_hold_in_the_given_stories() {
    let Ok(directory) = std::env::var("IDIOMS") else {
        return;
    };
    let mut paths: Vec<_> = std::fs::read_dir(directory)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    paths.retain(|path| path.extension().is_some_and(|e| e == "story"));
    paths.sort();
    let mut wrong = Vec::new();
    for path in paths {
        let story = Story::new(std::fs::read(&path).unwrap()).unwrap();
        let facts = std::fs::read(path.with_extension("json")).unwrap();
        let facts = Facts::read(&facts, &story).unwrap();
        let found = interpret(&story, &facts).unwrap();
        let exits = found.exits;
        let lines = std::fs::read_to_string(path.with_extension("txt")).unwrap_or_default();
        let lines: Vec<&str> = lines.lines().collect();
        let played = exits::play(story.bytes(), &exits, &lines, &exits::words(&exits));
        let name = path.file_stem().unwrap().display();
        println!("{name}: exits {}", exits::row(&exits, &played));
        let said = grammar::play(story.bytes(), &found.grammar, &lines);
        println!("{name}: grammar {}", grammar::row(&found.grammar, &said));
        let wants = grammar::wants(story.bytes(), &found.grammar, &lines, &said.nouns);
        println!("{name}: {wants}");
        wrong.extend(wants.wrong.into_iter().map(|one| format!("{name}: {one}")));
        let (held, other) = (&said.held, &said.other);
        println!(
            "  held {held:?}\n  other {other:?}\n  replaced {:?}",
            said.replaced
        );
        wrong.extend(said.wrong.into_iter().map(|one| format!("{name}: {one}")));
        wrong.extend(played.wrong.into_iter().map(|one| format!("{name}: {one}")));
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn the_command_prints_what_the_library_finds() {
    let world = world(3);
    let story = story(&world);
    let dir = tempfile::tempdir().unwrap();
    let path = |name: &str| dir.path().join(name);
    std::fs::write(path("story"), story.bytes()).unwrap();
    std::fs::write(path("facts"), no_facts(&story).to_string()).unwrap();
    let run = |arguments: &[&str]| {
        let mut command = std::process::Command::new(env!("CARGO_BIN_EXE_dezorkify"));
        let run = command
            .arg("idioms")
            .args([path("story"), path("facts")])
            .args(arguments);
        let run = run.output().unwrap();
        assert!(
            run.status.success(),
            "{}",
            String::from_utf8_lossy(&run.stderr)
        );
        String::from_utf8(run.stdout).unwrap()
    };
    let found: Json = serde_json::from_str(&run(&["--json"])).unwrap();
    assert_eq!(
        found["exits"],
        serde_json::to_value(derive(&world)).unwrap()
    );
    let text = run(&[]);
    let shut = world.address("shut");
    for line in [
        "An interpretation of the code, no fact. It assumes CELLS, DATA, LINES, ORDER, PLACES, WORDS.",
        "exits: partial",
        "  2 exits are unknown",
        "  size 1: enter byte 0 ;",
        "  size 4: enter byte 0 if the variable in byte 1 is not 0 ;",
        "  size 5: print word 2 if byte 1 has not attribute 11 ;",
        "  size 6: unknown",
        "  size 7: enter byte 0 if unclear at",
        "  29: south up ;",
        "  31 to 2 \"\" ;",
        "grammar: nothing",
        "  no word was found that gives the index of an entry in a table",
        "which is 0 or one of [2 \"\"] ;",
        &format!("  28 to 3 \"\" if g02 is not 0 or prints {shut:05x} ;"),
        &format!("  30 to 1 \"\" if 7 \"\" has attribute 11 or prints {shut:05x} ;"),
        "  30 to 1 \"\" under an unclear condition ;",
        "  31 unknown, size 6 ;",
    ] {
        assert!(text.contains(line), "{line} is not in:\n{text}");
    }
}
