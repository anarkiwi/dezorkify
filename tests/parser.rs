//! Grammar and directions of a parser that keeps words on a stack and results in records, against
//! tables that are known.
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
    idioms::{Extent, Grammar, Idioms, Line},
    interpret,
};
use std::collections::BTreeMap;
use world::{LINE, PARSE, World, no_facts};

/// The stack, and the record with the verb, the second preposition, the direction and the action.
const STACK: usize = 0xac0;
const RECORD: usize = 0xae0;
/// Behind the dictionary.
const VERBS: usize = 0xc00;
const MAIN: usize = 0xd20;

/// Asks a question before the first line. Global 18 counts the objects of a command, and globals
/// 24 and 25 have its prepositions.
const CODE: &str = "main(0)
    ask:
    read_char 1 -> sp
    je sp 110 ?~ask
    again:
    storew STACK 0 8
    storew RECORD 1 0
    store 18 0
    store 24 0
    store 25 0
    aread LINE PARSE 0 0 -> sp
    loadb PARSE 1 -> g20
    store 21 1
    words:
    dec_chk 20 0 ?parsed
    loadw PARSE g21 -> g22
    add g21 2 -> g21
    jz g22 ?again
    loadb g22 8 -> g23
    jz g23 ?~known
    loadw g22 3 -> g22
    loadb g22 8 -> g23
    known:
    je g23 1 ?verb
    je g23 2 ?way
    je g23 4 ?joins
    inc 18
    jump words
    verb:
    storew RECORD 1 g22
    jump words
    joins:
    jz g18 ?first
    store 25 g22
    jump words
    first:
    store 24 g22
    jump words
    way:
    loadb g22 6 -> sp
    storew RECORD 3 sp
    get_parent 1 -> sp
    call_vs @walk sp -> sp
    jump again
    parsed:
    push_stack g24 STACK ?~again
    push_stack g25 STACK ?~again
    call_vs @reduce -> sp
    jz sp ?again
    loadw RECORD 4 -> sp
    call_vs @perform sp -> sp
    jump again
walk(4)
    loadw RECORD 3 -> l4
    get_prop_addr l1 l4 -> l2
    jz l2 ?rfalse
    get_prop_len l2 -> l3
    je l3 1 ?~rfalse
    loadb l2 0 -> sp
    insert_obj 1 sp
    rtrue
perform(1)
    loadw MAIN l1 -> sp
    call_vs sp -> sp
    rtrue
reduce(5)
    pull STACK -> l1
    storew RECORD 2 l1
    pull STACK -> l1
    loadw RECORD 1 -> l2
    jz l2 ?rfalse
    loadw l2 3 -> l3
    jz l3 ?rfalse
    jz g18 ?~objects
    loadw l3 0 -> sp
    jl sp 0 ?rfalse
    loadw l3 0 -> sp
    storew RECORD 4 sp
    rtrue
    objects:
    loadw l3 1 -> l4
    jz l4 ?two
    call_vs @match l4 6 0 -> sp
    je g18 1 ?~two
    call_vs @match l4 6 l1 -> sp
    jz sp ?~rtrue
    two:
    loadw l3 2 -> l4
    jz l4 ?rfalse
    call_vs @match l4 8 l1 -> sp
    ret_popped
match(6)
    loadw l1 0 -> l4
    add l1 2 -> l5
    next:
    loadw l5 1 -> sp
    je l3 sp ?~skip
    je l2 6 ?takes
    loadw l5 2 -> sp
    loadw RECORD 2 -> l6
    je l6 sp ?~skip
    takes:
    loadw l5 0 -> sp
    storew RECORD 4 sp
    rtrue
    skip:
    dec_chk 4 1 ?rfalse
    add l5 l2 -> l5
    jump next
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

/// Each line has an attribute at its end, which the code above does not read.
type Prepositions = (u16, [&'static str; 2]);

/// The action, objects and prepositions of a line that was found.
type Found = (u16, u16, [String; 2]);

/// The verb, its action without an object, and its lines with one object and with two.
const PLANS: [(&str, u16, &[Prepositions], &[Prepositions]); 3] = [
    (
        "get",
        0xffff,
        &[(2, ["on", ""]), (2, ["", ""])],
        &[(3, ["", "in"])],
    ),
    ("put", 0xffff, &[], &[(3, ["", "on"]), (3, ["in", "on"])]),
    ("wait", 1, &[], &[]),
];

/// The class of each word, and what its data have: a number, another word, or the lines of a verb.
const WORDS: [(&str, u8, &str); 12] = [
    ("get", 1, ""),
    ("in", 4, ""),
    ("into", 0, "in"),
    ("lamp", 8, ""),
    ("n", 0, "north"),
    ("north", 2, ""),
    ("on", 4, ""),
    ("put", 1, ""),
    ("rock", 8, ""),
    ("south", 2, ""),
    ("take", 0, "get"),
    ("wait", 1, ""),
];

fn word(text: &str) -> u16 {
    match WORDS.iter().position(|word| word.0 == text) {
        Some(n) => (0xb04 + 9 * n) as u16,
        None => 0,
    }
}

/// The records of the verbs with their lines, and the address of each record.
fn tables() -> (Vec<u8>, BTreeMap<&'static str, u16>) {
    let mut words = vec![0; 3 * PLANS.len()];
    let mut records = BTreeMap::new();
    let end = |words: &Vec<u16>| (VERBS + 2 * words.len()) as u16;
    for (n, (verb, alone, one, two)) in PLANS.into_iter().enumerate() {
        records.insert(verb, (VERBS + 6 * n) as u16);
        words[3 * n] = alone;
        for (place, lines) in [(1, one), (2, two)] {
            if lines.is_empty() {
                continue;
            }
            words[3 * n + place] = end(&words);
            words.push(lines.len() as u16);
            for (action, prepositions) in lines {
                words.push(*action);
                words.extend(prepositions[..place].iter().map(|text| word(text)));
                words.push(5);
            }
        }
    }
    (
        words.into_iter().flat_map(u16::to_be_bytes).collect(),
        records,
    )
}

fn world(code: &str) -> World<'static> {
    let mut code = code.to_string();
    let places = [("STACK", STACK), ("RECORD", RECORD), ("LINE", LINE)];
    for (name, at) in places.into_iter().chain([("PARSE", PARSE), ("MAIN", MAIN)]) {
        code = code.replace(name, &at.to_string());
    }
    let (_, records) = tables();
    let data = |(text, class, other): (&'static str, u8, &str)| {
        let number = match (text, class) {
            ("north", _) => 63 << 8,
            ("south", _) => 62 << 8,
            // No verb, though its data lead to lines too.
            ("lamp", _) => records["get"],
            (_, 0) => word(other),
            _ => records.get(text).copied().unwrap_or(0),
        };
        let [high, low] = number.to_be_bytes();
        (text, vec![high, low, class])
    };
    World {
        version: 6,
        code,
        texts: Vec::new(),
        objects: vec![
            (2, Vec::new()),
            (0, vec![(63, "3".into())]),
            (0, vec![(62, "2".into())]),
        ],
        words: WORDS.into_iter().map(data).collect(),
    }
}

fn story(world: &World) -> Story {
    let mut bytes = world.story();
    let mut put = |at: usize, all: &[u8]| bytes[at..at + all.len()].copy_from_slice(all);
    put(VERBS, &tables().0);
    for (action, name) in (1..).zip(["wait", "take", "put"]) {
        put(
            MAIN + 2 * action,
            &((world.address(name) / 4) as u16).to_be_bytes(),
        );
    }
    Story::new(bytes).unwrap()
}

fn interpreted(story: &Story) -> Idioms {
    let facts = no_facts(story).to_string();
    interpret(story, &Facts::read(facts.as_bytes(), story).unwrap()).unwrap()
}

/// What is found after a change of the code.
fn changed(old: &str, new: &str) -> Idioms {
    assert!(CODE.contains(old), "{old}");
    interpreted(&story(&world(&CODE.replacen(old, new, 1))))
}

/// The words of each verb, and the action, objects and prepositions of its lines.
fn lines(grammar: &Grammar) -> Vec<(String, Vec<Found>)> {
    let line = |line: &Line| {
        let mut words = [String::new(), String::new()];
        for preposition in &line.prepositions {
            words[preposition.place - 1] = preposition.words.join(" ");
        }
        (line.action, line.objects.unwrap(), words)
    };
    let verbs = grammar.verbs.iter();
    verbs
        .map(|verb| (verb.words.join(" "), verb.lines.iter().map(line).collect()))
        .collect()
}

fn planned() -> Vec<(String, Vec<Found>)> {
    let all = |text: &str| match text {
        "get" => "get take".into(),
        "in" => "in into".into(),
        _ => text.into(),
    };
    let plan = |(verb, alone, one, two): (&str, u16, &[Prepositions], &[Prepositions])| {
        let of = |objects: u16, lines: &[Prepositions]| {
            let lines = lines.iter();
            let line = lines.map(|&(action, words)| (action, objects, words.map(all)));
            line.collect::<Vec<_>>()
        };
        let mut lines = [of(1, one), of(2, two)].concat();
        if alone != 0xffff {
            lines.push((alone, 0, [String::new(), String::new()]));
        }
        (all(verb), lines)
    };
    PLANS.into_iter().map(plan).collect()
}

#[test]
fn the_data_of_words_lead_to_the_lines() {
    let world = world(CODE);
    let story = story(&world);
    let grammar = interpreted(&story).grammar;
    assert_eq!(lines(&grammar), planned());
    // Of the lines with an end that another one follows.
    assert_eq!(grammar.extent, Extent::Partial);
    let rest = "4 bytes of lines are read by no code that was followed";
    assert_eq!(grammar.missing, [rest]);
    let [table] = &grammar.tables[..] else {
        panic!("{:?}", grammar.tables)
    };
    assert_eq!(usize::from(table.address), MAIN);
    for choice in &grammar.choices {
        assert_eq!(choice.table, None);
        assert_eq!(choice.routine, world.address("reduce"));
    }
    let (_, records) = tables();
    for verb in &grammar.verbs {
        assert_eq!(records[verb.words[0].as_str()], verb.address);
        assert_eq!(verb.number, verb.address);
        for line in &verb.lines {
            let at = |at: u32| u16::from_be_bytes([0, 1].map(|n| story.bytes()[at as usize + n]));
            assert_eq!(at(line.at), line.action);
            assert!(line.prepositions.iter().all(|p| at(p.at) == p.number));
            assert_eq!(line.others, [0; 0]);
        }
    }
}

#[test]
fn lines_that_are_read_to_their_ends_are_whole() {
    let old = "    takes:\n";
    let new = "    takes:
    div l2 2 -> sp
    sub sp 1 -> sp
    loadw l5 sp -> sp
    call_vs @wants sp -> sp
";
    let code = CODE.replacen(old, new, 1) + "wants(1)\n    test_attr 1 l1 ?rtrue\n    rfalse\n";
    let grammar = interpreted(&story(&world(&code))).grammar;
    assert_eq!(
        (grammar.extent, &grammar.missing[..]),
        (Extent::Whole, &[][..])
    );
    let lines = grammar.verbs.iter().flat_map(|verb| &verb.lines);
    let wanted = lines.map(|line| line.attributes.iter().map(|a| a.number).collect::<Vec<_>>());
    let wanted: Vec<_> = wanted.collect();
    assert_eq!(
        wanted,
        [vec![5], vec![5], vec![5], vec![5], vec![5], vec![]]
    );
}

#[test]
fn saved_line_pointers_lead_to_the_attributes_of_each_object() {
    let code =
        CODE.replace(
            "    takes:",
            "    takes:
    je l2 6 ?first
    storew RECORD 6 l5
    jump found
    first:
    storew RECORD 5 l5
    found:",
        )
        .replace(
            "    loadw RECORD 4 -> sp",
            "    call_vs @look -> sp
    loadw RECORD 4 -> sp",
        ) + "look(1)
        loadw RECORD 5 -> l1
        jz l1 ?second
        loadb l1 4 -> sp
        loadb l1 5 -> sp
        jump test
        second:
        loadw RECORD 6 -> l1
        jz l1 ?rfalse
        loadb l1 6 -> sp
        loadb l1 7 -> sp
        test:
        store 1 7
        test_attr 1 l1 ?wanted
        wanted:
        test_attr 1 sp ?rtrue
        rfalse
    ";
    let grammar = interpreted(&story(&world(&code))).grammar;
    assert_eq!(grammar.extent, Extent::Whole, "{:?}", grammar.missing);
    assert_eq!(lines(&grammar), planned());
    for line in grammar.verbs.iter().flat_map(|v| &v.lines) {
        if line.objects == Some(0) {
            assert!(line.attributes.is_empty());
            continue;
        }
        let [wanted] = line.attributes.as_slice() else {
            panic!("{line:?}")
        };
        let place = usize::from(line.objects.unwrap());
        assert_eq!((wanted.place, wanted.number), (Some(place), 5));
        assert_eq!(wanted.at, line.address + 3 + 2 * place as u32);
        assert_eq!(line.others, [wanted.at - 1]);
    }
    let prompts = code
        .replace(
            "    parsed:",
            "    parsed:
    jz g25 ?one
    store 18 2
    jump ready
    one:
    store 18 1
    ready:",
        )
        .replace("call_vs @match l4 6 0 -> sp", "nop");
    let played = story(&world(&prompts));
    let derived = interpreted(&played).grammar;
    let wants = grammar::wants(played.bytes(), &derived, &["#110"], &["lamp".into()]);
    assert!(wants.wrong.is_empty(), "{wants:?}");
    assert_eq!(wants.seen.len(), 5, "{wants:?}");
    let wrong = code.replace("loadw RECORD 5 -> l1", "loadw RECORD 7 -> l1");
    let grammar = interpreted(&story(&world(&wrong))).grammar;
    assert_eq!(grammar.extent, Extent::Partial);
    assert!(
        grammar
            .verbs
            .iter()
            .flat_map(|v| &v.lines)
            .filter(|l| l.objects == Some(1))
            .all(|l| l.attributes.is_empty())
    );
}

#[test]
fn directions_are_what_the_reader_is_asked_for() {
    let world = world(CODE);
    let story = story(&world);
    let found = interpreted(&story);
    assert_eq!(
        found.exits.extent,
        Extent::Whole,
        "{:?}",
        found.exits.missing
    );
    let words = exits::words(&found.exits);
    let words: Vec<_> = words.iter().map(|(word, n)| (word.as_str(), *n)).collect();
    assert_eq!(words, [("south", 62), ("n", 63), ("north", 63)]);
    let ways = found.exits.exits.iter();
    let ways: Vec<_> = ways.map(|e| (e.object, e.direction, e.to)).collect();
    assert_eq!(ways, [(2, 63, Some(3)), (3, 62, Some(2))]);
    assert!(found.assumes.contains(&"TYPED"));
}

#[test]
fn a_number_that_is_not_the_byte_is_no_direction() {
    for (old, new) in [
        // The reader gets another number.
        (
            "get_prop_addr l1 l4",
            "sub l4 1 -> l4\n get_prop_addr l1 l4",
        ),
        ("loadw RECORD 3 -> l4", "random 2 -> l4"),
        // No run comes to the reader.
        ("get_parent 1 -> sp", "jump again\n get_parent 1 -> sp"),
    ] {
        let exits = changed(old, new).exits;
        assert!(exits.directions.is_empty(), "{new}");
        assert_eq!((exits.extent, exits.readers.len()), (Extent::Partial, 1));
        assert!(exits.missing[0].starts_with("no word was found"));
    }
}

#[test]
fn a_parser_that_is_not_understood_has_no_lines() {
    for (old, new) in [
        // It reads no line, waits for a key that no one has, or calls no routine.
        ("aread LINE PARSE 0 0 -> sp", "quit"),
        ("je sp 110 ?~ask", "je sp 7 ?~ask"),
        (
            "loadw MAIN l1 -> sp\n    call_vs sp -> sp",
            "loadw MAIN l1 -> sp",
        ),
    ] {
        let grammar = changed(old, new).grammar;
        assert_eq!(grammar.extent, Extent::Nothing, "{new}");
        assert!(
            grammar.verbs.is_empty() && !grammar.missing.is_empty(),
            "{new}"
        );
    }
}

#[test]
fn play_agrees_and_shows_a_wrong_line() {
    let story = story(&world(CODE));
    let found = interpreted(&story);
    let lines = ["#110"];
    let words = exits::words(&found.exits);
    let went = exits::play(story.bytes(), &found.exits, &lines, &words);
    assert_eq!((went.exits.len(), &went.wrong[..]), (2, &[][..]));
    let said = grammar::play(story.bytes(), &found.grammar, &lines);
    assert_eq!(said.wrong, [""; 0]);
    assert_eq!((said.forms, said.agree, said.acted), ((6, 6), 9, 9));
    let wrong = |change: fn(&mut Grammar)| {
        let mut grammar = found.grammar.clone();
        change(&mut grammar);
        !grammar::play(story.bytes(), &grammar, &lines)
            .wrong
            .is_empty()
    };
    assert!(wrong(|grammar| grammar.verbs[0].lines[0].at += 6));
    assert!(wrong(|grammar| grammar.verbs[0].lines[0]
        .prepositions
        .clear()));
}
