//! Lines of verbs that are derived from the code of a parser, against tables that are known.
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
    idioms::{Extent, Grammar, Line, Verb, Wanted},
    interpret,
};
use serde_json::{Value as Json, json};
use std::collections::BTreeSet;
use world::{LINE, PARSE, World, no_facts};

/// Where the parser keeps the numbers of the verb and of both prepositions.
const KEPT: usize = 0xac0;
/// The tables, which lie behind the dictionary.
const VERBS: usize = 0xc00;
const LINES: usize = 0xc40;
const FIRST: usize = 0xd00;
const MAIN: usize = 0xd20;

/// Counts the objects of a command in global 18 and does the action in global 19.
const START: &str = "main(0)
    again:
    store 18 0
    storew KEPT 1 0
    storew KEPT 2 0
    READ
    loadb PARSE 1 -> g20
    store 21 1
    loadw PARSE 1 -> sp
    call @getter sp 64 -> sp
    storew KEPT 0 sp
    words:
    dec_chk 20 1 ?parsed
    add g21 2 -> g21
    loadw PARSE g21 -> g22
    call @getter g22 8 -> g23
    jz g23 ?noun
    add g18 1 -> sp
    storew KEPT sp g23
    jump words
    noun:
    inc 18
    jump words
    parsed:
    call @choose -> sp
    jz sp ?again
    call @perform g19 -> sp
    jump again
getter(3)
    loadb l1 FLAGS -> l3
    test l3 l2 ?~rfalse
    loadb l1 NUMBER -> sp
    ret_popped
perform(2)
    loadw FIRST l1 -> l2
    jz l2 ?main
    call l2 -> sp
    jz sp ?~rtrue
    main:
    loadw MAIN l1 -> sp
    call sp -> sp
    rtrue
find(3)
    store 24 l1
    jz g24 ?rfalse
    test_attr 1 g24 ?rtrue
    rfalse
before(0)
    rfalse
wait(0)
    rtrue
take(0)
    new_line
    rtrue
put(0)
    new_line
    new_line
    rtrue
";

/// Lines of 8 bytes: the count, two prepositions, two attributes, two that nothing reads, and the
/// action.
const FIXED: &str = "choose(9)
    loadw KEPT 0 -> l1
    jz l1 ?rfalse
    sub 255 l1 -> sp
    loadw VERBS sp -> l2
    loadb l2 0 -> l3
    inc 2
    next:
    loadb l2 0 -> sp
    and sp 3 -> l4
    jg g18 l4 ?skip
    jl l4 1 ?exact
    jz g18 ?~exact
    store 5 l2
    jump skip
    exact:
    loadw KEPT 1 -> l6
    loadb l2 1 -> sp
    je sp l6 ?~skip
    je l4 2 ?~second
    je g18 1 ?~second
    store 7 l2
    jump skip
    second:
    loadb l2 2 -> sp
    loadw KEPT 2 -> l6
    je l6 sp ?~skip
    call @found l2 -> sp
    rtrue
    skip:
    dec_chk 3 1 ?~more
    jz l5 ?other
    loadb l5 3 -> l8
    loadb l5 1 -> l9
    call @find l8 l9 -> l8
    jz l8 ?other
    call @found l5 -> sp
    rtrue
    other:
    jz l7 ?rfalse
    loadb l7 4 -> l8
    loadb l7 2 -> l9
    call @find l8 l9 -> l8
    jz l8 ?rfalse
    call @found l7 -> sp
    rtrue
    more:
    add l2 8 -> l2
    jump next
found(1)
    loadb l1 7 -> g19
    rtrue
";

/// Lines of 2, 4 or 7 bytes: the count with the first preposition, the action, for each object an
/// attribute and one that nothing reads, and the second preposition between them.
const SHORT: &str = "choose(9)
    loadw KEPT 0 -> l1
    jz l1 ?rfalse
    sub 255 l1 -> sp
    loadw VERBS sp -> l2
    loadb l2 0 -> l3
    inc 2
    next:
    loadb l2 0 -> sp
    div sp 64 -> l4
    jg g18 l4 ?skip
    jl l4 1 ?exact
    jz g18 ?~exact
    store 5 l2
    jump skip
    exact:
    call @given l2 1 -> sp
    loadw KEPT 1 -> l6
    je sp l6 ?~skip
    je l4 2 ?~second
    je g18 1 ?~second
    store 7 l2
    jump skip
    second:
    jl l4 2 ?whole
    call @given l2 2 -> sp
    loadw KEPT 2 -> l6
    je l6 sp ?~skip
    whole:
    call @found l2 -> sp
    rtrue
    skip:
    dec_chk 3 1 ?~more
    jz l5 ?other
    loadb l5 2 -> l8
    call @given l5 1 -> l9
    call @find l8 l9 -> l8
    jz l8 ?other
    call @found l5 -> sp
    rtrue
    other:
    jz l7 ?rfalse
    loadb l7 5 -> l8
    call @given l7 2 -> l9
    call @find l8 l9 -> l8
    jz l8 ?rfalse
    call @found l7 -> sp
    rtrue
    more:
    jz l4 ?none
    je l4 1 ?one
    add l2 3 -> l2
    one:
    add l2 2 -> l2
    none:
    add l2 2 -> l2
    jump next
given(2)
    je l2 1 ?~two
    loadb l1 0 -> sp
    and sp 63 -> sp
    ret_popped
    two:
    loadb l1 4 -> sp
    and sp 63 -> sp
    ret_popped
found(1)
    loadb l1 1 -> g19
    rtrue
";

/// The number of objects, prepositions and attributes, and the action.
type Plan = (u8, [u8; 2], [u8; 2], u8);

/// The lines of each verb by its number.
const PLANS: [(u8, &[Plan]); 3] = [
    (255, &[(0, [0, 0], [0, 0], 1)]),
    (
        254,
        &[
            (2, [0, 21], [5, 0], 3),
            (1, [20, 0], [0, 0], 2),
            (1, [0, 0], [7, 0], 2),
        ],
    ),
    (253, &[(2, [0, 20], [0, 9], 3), (2, [21, 20], [5, 9], 3)]),
];

fn world(version: u8, choose: &str) -> World<'static> {
    let (read, flags, number) = match version {
        3 => (format!("sread {LINE} {PARSE}"), "4", "5"),
        4 => (format!("sread {LINE} {PARSE}"), "6", "7"),
        _ => (
            format!("storeb {LINE} 1 0\n aread {LINE} {PARSE} 0 0 -> sp"),
            "6",
            "7",
        ),
    };
    let mut code = format!("{START}{choose}").replace("READ", &read);
    let places = [
        ("PARSE", PARSE),
        ("KEPT", KEPT),
        ("VERBS", VERBS),
        ("FIRST", FIRST),
    ];
    for (name, at) in places.into_iter().chain([("MAIN", MAIN)]) {
        code = code.replace(name, &at.to_string());
    }
    let code = code.replace("FLAGS", flags).replace("NUMBER", number);
    let code = match version {
        3 => code,
        _ => code.replace("call ", "call_vs "),
    };
    World {
        version,
        code,
        texts: Vec::new(),
        objects: vec![(0, Vec::new()); 2],
        words: vec![
            ("get", vec![64, 254]),
            ("in", vec![8, 21]),
            ("into", vec![8, 21]),
            ("lamp", vec![0, 0]),
            ("on", vec![8, 20]),
            ("put", vec![64, 253]),
            ("rock", vec![0, 0]),
            ("take", vec![64, 254]),
            ("wait", vec![64, 255]),
        ],
    }
}

/// The story of a world with its tables of lines in one of both forms.
fn story(world: &World, short: bool) -> Story {
    let mut bytes = world.story();
    let mut at = LINES;
    let mut put = |at: usize, all: &[u8]| bytes[at..at + all.len()].copy_from_slice(all);
    for (verb, lines) in PLANS {
        put(
            VERBS + 2 * usize::from(255 - verb),
            &(at as u16).to_be_bytes(),
        );
        put(at, &[lines.len() as u8]);
        at += 1;
        for &(count, [one, two], [first, second], action) in lines {
            let line = match (short, count) {
                (false, _) => vec![count, one, two, first, second, 0, 0, action],
                (true, 0) => vec![one, action],
                (true, 1) => vec![64 | one, action, first, 0],
                (true, _) => vec![128 | one, action, first, 0, two, second, 0],
            };
            put(at, &line);
            at += line.len();
        }
    }
    let scale = [2, 4, 4, 4, 4, 8][usize::from(world.version) - 3];
    let packed = |name: &str| ((world.address(name) / scale) as u16).to_be_bytes();
    put(FIRST + 2 * 3, &packed("before"));
    for (action, name) in (1..).zip(["wait", "take", "put"]) {
        put(MAIN + 2 * action, &packed(name));
    }
    Story::new(bytes).unwrap()
}

fn interpreted(story: &Story, facts: &Json) -> Grammar {
    let facts = Facts::read(facts.to_string().as_bytes(), story).unwrap();
    interpret(story, &facts).unwrap().grammar
}

fn derive(world: &World) -> Grammar {
    let story = story(world, false);
    interpreted(&story, &no_facts(&story))
}

/// The grammar of the first form with a change of its code.
fn changed(old: &str, new: &str) -> Grammar {
    let mut world = world(3, FIXED);
    assert!(world.code.contains(old), "{old}");
    world.code = world.code.replacen(old, new, 1);
    derive(&world)
}

fn verb(grammar: &Grammar, number: u16) -> &Verb {
    grammar.verbs.iter().find(|v| v.number == number).unwrap()
}

/// A line as its plan, in which no fact says that attribute 0 is none.
fn plan(line: &Line) -> Plan {
    let mut plan = (
        line.objects.unwrap() as u8,
        [0; 2],
        [0; 2],
        line.action as u8,
    );
    for preposition in &line.prepositions {
        plan.1[preposition.place - 1] = preposition.number as u8;
    }
    for wanted in &line.attributes {
        plan.2[wanted.place.unwrap() - 1] = wanted.number as u8;
    }
    plan
}

fn plans(grammar: &Grammar) -> Vec<(u8, Vec<Plan>)> {
    let of = |verb: &Verb| (verb.number as u8, verb.lines.iter().map(plan).collect());
    grammar.verbs.iter().map(of).collect()
}

fn planned() -> Vec<(u8, Vec<Plan>)> {
    let mut all: Vec<_> = PLANS
        .iter()
        .map(|&(n, lines)| (n, lines.to_vec()))
        .collect();
    all.sort();
    let sort = |(n, lines)| (n, lines);
    all.into_iter().map(sort).collect()
}

#[test]
fn lines_are_what_the_parser_reads() {
    for version in [3, 4, 5, 8] {
        for (short, choose) in [(false, FIXED), (true, SHORT)] {
            let world = world(version, choose);
            let story = story(&world, short);
            let grammar = interpreted(&story, &no_facts(&story));
            assert_eq!(grammar.extent, Extent::Whole, "{:?}", grammar.missing);
            assert_eq!(plans(&grammar), planned(), "version {version}, {short}");
            let words: Vec<_> = grammar.verbs.iter().map(|v| v.words.join(" ")).collect();
            assert_eq!(words, ["put", "get take", "wait"]);
            let take = &verb(&grammar, 254).lines;
            assert_eq!(take[0].prepositions[0].words, ["in", "into"]);
            assert_eq!(take[1].prepositions[0].words, ["on"]);
            let [first, main] = &grammar.tables[..] else {
                panic!("{:?}", grammar.tables)
            };
            assert_eq!((first.address, main.address), (FIRST as u16, MAIN as u16));
            let address = |name| Some(world.address(name));
            assert_eq!(take[0].routines, [address("before"), address("put")]);
            assert_eq!(take[1].routines, [None, address("take")]);
            // The evidence is where the code and the data are.
            let [choice] = &grammar.choices[..] else {
                panic!("{:?}", grammar.choices)
            };
            assert_eq!(choice.routine, world.address("choose"));
            assert_eq!(choice.table.map(usize::from), Some(VERBS));
            assert_eq!(choice.kept, [[KEPT as u32 + 2], [KEPT as u32 + 4]]);
            for line in grammar.verbs.iter().flat_map(|verb| &verb.lines) {
                let at = |at: u32| u16::from(story.bytes()[at as usize]);
                assert_eq!(at(line.at), line.action);
                assert!(line.attributes.iter().all(|a| at(a.at) == a.number));
                assert!(line.address <= line.at && line.others.is_empty());
            }
        }
    }
}

#[test]
fn lines_are_what_happens_in_play() {
    for (short, choose) in [(false, FIXED), (true, SHORT)] {
        let story = story(&world(5, choose), short);
        let grammar = interpreted(&story, &no_facts(&story));
        let played = grammar::play(story.bytes(), &grammar, &[]);
        println!("{}", grammar::row(&grammar, &played));
        assert_eq!(played.wrong, [""; 0]);
        assert_eq!(played.nouns, ["lamp", "rock"]);
        assert_eq!((played.forms, played.agree, played.acted), ((6, 6), 9, 9));
    }
}

#[test]
fn attributes_are_what_the_parser_tests_in_play() {
    let nouns = ["lamp", "rock"].map(String::from);
    for (short, choose) in [(false, FIXED), (true, SHORT)] {
        let story = story(&world(5, choose), short);
        let right = interpreted(&story, &no_facts(&story));
        let wants = |change: fn(&mut Wanted)| {
            let mut grammar = right.clone();
            let lines = grammar.verbs.iter_mut().flat_map(|verb| &mut verb.lines);
            lines.flat_map(|line| &mut line.attributes).for_each(change);
            grammar::wants(story.bytes(), &grammar, &[], &nouns)
        };
        let shown = wants(|_| {});
        assert_eq!(shown.wrong, BTreeSet::new());
        // The 5 of the first verb is in a line that a later one takes the place of, and nothing is
        // looked for with attribute 0.
        let number = |at: &u32| story.bytes()[*at as usize];
        assert_eq!(
            shown.seen.iter().map(number).collect::<Vec<_>>(),
            [7, 9, 5, 9]
        );
        assert!(shown.read.is_superset(&shown.seen) && shown.all.len() > shown.read.len());
        assert!(!wants(|wanted| wanted.number += 1).wrong.is_empty());
        let other = |wanted: &mut Wanted| wanted.place = wanted.place.map(|place| 3 - place);
        assert!(!wants(other).wrong.is_empty());
    }
}

#[test]
fn play_shows_a_wrong_line() {
    let story = story(&world(3, FIXED), false);
    let right = interpreted(&story, &no_facts(&story));
    let wrong = |change: fn(&mut Line)| {
        let mut grammar = right.clone();
        change(&mut grammar.verbs[1].lines[1]);
        !grammar::play(story.bytes(), &grammar, &[]).wrong.is_empty()
    };
    assert!(!wrong(|_| {}));
    assert!(wrong(|line| line.at += 8));
    assert!(wrong(|line| line.prepositions.clear()));
    assert!(wrong(
        |line| line.routines[1] = line.routines[1].map(|at| at + 1)
    ));
}

#[test]
fn a_story_whose_code_does_not_fit_has_no_lines() {
    let none = "no word was found";
    let uncalled = "no byte that an entry";
    let all = [
        ("loadw 3072 sp -> l2", "loadw 3072 0 -> l2", none),
        ("call @getter sp 64 -> sp", "random 9 -> sp", none),
        ("loadb l1 7 -> g19", "loadb l1 7 -> g26", uncalled),
        ("loadw 3360 l1 -> sp", "loadb 3360 l1 -> sp", uncalled),
    ];
    for (old, new, why) in all {
        // Only one of both tables is left in the last case.
        let old_first = "loadw 3328 l1 -> l2";
        let mut world = world(3, FIXED);
        assert!(world.code.contains(old), "{old}");
        world.code = world.code.replacen(old, new, 1);
        if old.contains("3360") {
            world.code = world.code.replacen(old_first, "store 2 0", 1);
        }
        let grammar = derive(&world);
        assert_eq!(grammar.extent, Extent::Nothing, "{new}");
        assert!(
            grammar.verbs.is_empty() && grammar.choices.is_empty(),
            "{new}"
        );
        assert!(
            grammar.missing[0].starts_with(why),
            "{new}: {:?}",
            grammar.missing
        );
    }
}

#[test]
fn the_last_object_that_is_looked_for_counts_if_nothing_is_compared() {
    let grammar = changed("jg g18 l4 ?skip", "nop");
    assert_eq!(plans(&grammar), planned());
}

#[test]
fn a_byte_with_another_use_has_no_name() {
    let grammar = changed("inc 2\n", "inc 2\n loadb l2 5 -> sp\n print_num sp\n");
    let lines = &verb(&grammar, 254).lines;
    assert_eq!(lines[0].others, [lines[0].address + 5]);
    // A comparison with neither a word nor a count.
    let grammar = changed("inc 2\n", "inc 2\n loadb l2 6 -> sp\n je sp g27 ?rfalse\n");
    assert_eq!(
        grammar.missing,
        ["1 comparisons of what is in a line are unclear"]
    );
    let lines = &verb(&grammar, 254).lines;
    assert_eq!(lines[0].others, [lines[0].address + 6]);
    assert_eq!(plans(&grammar), planned());
}

#[test]
fn an_action_without_a_routine_is_missing() {
    let world = world(3, FIXED);
    let mut bytes = story(&world, false).bytes().to_vec();
    bytes[MAIN + 2..MAIN + 4].copy_from_slice(&[0xff, 0xff]);
    let story = Story::new(bytes).unwrap();
    let grammar = interpreted(&story, &no_facts(&story));
    assert_eq!(grammar.extent, Extent::Partial);
    assert_eq!(grammar.missing, ["1 actions have no routine in a table"]);
    assert_eq!(verb(&grammar, 255).lines[0].routines, [None, None]);
}

/// Facts that say what the operands of an operation can be, by the name of a label before it.
fn say(facts: &mut Json, pc: u32, name: &str, operands: &[Json]) {
    let values = facts["values"].as_array_mut().unwrap();
    let first = values.len();
    values.extend(operands.iter().cloned());
    let numbers: Vec<usize> = (first..first + operands.len()).collect();
    let names = facts["facts"].as_array_mut().unwrap();
    let fact = names.len();
    names.push(json!({"name": name, "in": numbers}));
    for routine in facts["routines"].as_array_mut().unwrap() {
        for line in routine["code"].as_array_mut().unwrap() {
            if line[0] == pc {
                line[1] = fact.into();
            }
        }
    }
}

#[test]
fn an_attribute_that_comes_to_no_test_is_none() {
    let mut world = world(3, FIXED);
    world.code = world
        .code
        .replace("    test_attr 1 g24", "tested:\n    test_attr 1 g24");
    let story = story(&world, false);
    let mut facts = no_facts(&story);
    let count = |grammar: &Grammar| {
        let lines = grammar.verbs.iter().flat_map(|verb| &verb.lines);
        lines.map(|line| line.attributes.len()).collect::<Vec<_>>()
    };
    assert_eq!(count(&interpreted(&story, &facts)), [2, 2, 2, 1, 1, 0]);
    let at = world.address("find.tested");
    let any = json!({});
    say(
        &mut facts,
        at,
        "z.attr",
        &[any, json!({"range": [1, 255, 1]})],
    );
    let grammar = interpreted(&story, &facts);
    assert_eq!(count(&grammar), [1, 2, 1, 0, 1, 0]);
    assert_eq!(plans(&grammar), planned());
}

/// A parser that keeps what it had in another table and takes it back.
#[test]
fn a_table_that_is_copied_keeps_its_places() {
    let copies = "    store 18 0
    store 28 0
    copy:
    loadw 2740 g28 -> sp
    save:
    storew 2752 g28 sp
    inc_chk 28 2 ?~copy
    store 18 0
";
    let mut world = world(3, FIXED);
    world.code = world.code.replacen("    store 18 0\n", copies, 1);
    let keeps = "    parsed:
    loadw 2752 0 -> sp
    storew 2740 0 sp
    loadw 2752 1 -> sp
    storew 2740 1 sp
    loadw 2752 2 -> sp
    storew 2740 2 sp
";
    world.code = world.code.replacen("    parsed:\n", keeps, 1);
    let place = "add g18 1 -> sp\n";
    let label = format!("{place}    prep:\n");
    world.code = world.code.replacen(place, &label, 1);
    let story = story(&world, false);
    let mut facts = no_facts(&story);
    let index = json!({"numbers": [0, 1, 2]});
    let number = |n: u16| json!({"numbers": [n]});
    let copy = world.address("main.copy");
    say(&mut facts, copy, "z.loadw", &[number(2740), index.clone()]);
    // Then nothing but the index tells the numbers of verbs from those of prepositions.
    let prep = world.address("main.prep");
    let places = json!({"numbers": [1, 2]});
    say(
        &mut facts,
        prep,
        "z.storew",
        &[json!({}), number(2752), places],
    );
    let save = world.address("main.save");
    say(
        &mut facts,
        save,
        "z.storew",
        &[json!({}), number(2752), index],
    );
    let grammar = interpreted(&story, &facts);
    assert_eq!(plans(&grammar), planned());
    let words: Vec<_> = grammar.verbs.iter().map(|v| v.words.join(" ")).collect();
    assert_eq!(words, ["put", "get take", "wait"]);
}

#[test]
fn the_command_prints_the_lines() {
    let world = world(3, FIXED);
    let story = story(&world, false);
    let dir = tempfile::tempdir().unwrap();
    let path = |name: &str| dir.path().join(name);
    std::fs::write(path("story"), story.bytes()).unwrap();
    std::fs::write(path("facts"), no_facts(&story).to_string()).unwrap();
    let mut command = std::process::Command::new(env!("CARGO_BIN_EXE_dezorkify"));
    let run = command.arg("idioms").args([path("story"), path("facts")]);
    let text = String::from_utf8(run.output().unwrap().stdout).unwrap();
    let [before, take, put] = ["before", "take", "put"].map(|name| world.address(name));
    for line in [
        "grammar: whole".into(),
        format!("lines by the table {VERBS:05x} at "),
        format!("routines by the table {MAIN:05x} at "),
        "254: get take ; ".into(),
        format!(
            "  * in/into * (1 has attribute 5) (2 has attribute 0) -> 3 {before:05x} {put:05x} ;"
        ),
        format!("  on * (1 has attribute 0) -> 2 - {take:05x} ;"),
    ] {
        assert!(text.contains(&line), "{line} is not in:\n{text}");
    }
}
