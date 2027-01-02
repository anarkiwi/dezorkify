//! The machine on stories of versions 1 and 2, which are written here by hand.
use dezorkify::{Config, Input, Machine, Program, Stop, Story};

const OBJECTS: usize = 0x220;
const LINE: usize = 0x300;
const PARSE: usize = 0x340;
const SHORT: usize = 0x380;
const WORDS: usize = 0x400;
const CODE: usize = 0x500;
/// The bytes of a dictionary entry: the text and one more.
const ENTRY: usize = 5;

/// Z-characters as the words of a text, padded to a number of them.
fn packed(codes: &[u8], least: usize) -> Vec<u8> {
    let mut codes = codes.to_vec();
    codes.resize(codes.len().max(least).max(1).next_multiple_of(3), 5);
    let mut words: Vec<u16> = codes
        .chunks(3)
        .map(|c| u16::from(c[0]) << 10 | u16::from(c[1]) << 5 | u16::from(c[2]))
        .collect();
    *words.last_mut().unwrap() |= 0x8000;
    words.into_iter().flat_map(u16::to_be_bytes).collect()
}

/// The Z-character of a digit or of the full stop in the last alphabet (S 3.5.3, S 3.5.4).
fn mark(version: u8, c: char) -> u8 {
    let first = if version == 1 { 7 } else { 8 };
    match c {
        '.' => first + 10,
        _ => first + c as u8 - b'0',
    }
}

/// The words "lamp", "a1", "12", "x12y" and ".", as S 3.7.1 encodes them: a shift for one character
/// of another alphabet and a lock for two.
fn words(version: u8) -> Vec<Vec<u8>> {
    let (one, two) = (mark(version, '1'), mark(version, '2'));
    vec![
        vec![17, 6, 18, 21],
        vec![6, 3, one],
        vec![5, one, two],
        vec![29, 5, one, two, 2, 30],
        vec![3, mark(version, '.')],
    ]
}

/// A story with an object "ab", a dictionary, and code that prints and reads two lines.
fn story(version: u8, text: &[u8]) -> Vec<u8> {
    let mut s = vec![0; CODE];
    s[0] = version;
    for (at, value) in [
        (0x04, CODE),
        (0x06, CODE),
        (0x08, WORDS),
        (0x0a, OBJECTS),
        (0x0c, 0x40),
        (0x0e, WORDS),
        (0x18, SHORT),
    ] {
        s[at..at + 2].copy_from_slice(&(value as u16).to_be_bytes());
    }
    // The score and the turns of the status line.
    s[0x42..0x46].copy_from_slice(&[0xff, 0xfe, 0, 3]);
    let name = OBJECTS + 62 + 9;
    s[OBJECTS + 62 + 7..name].copy_from_slice(&(name as u16).to_be_bytes());
    s[name..name + 4].copy_from_slice(&[1, 0x98, 0xe5, 0]);
    (s[LINE], s[PARSE]) = (40, 6);
    s[SHORT..SHORT + 2].copy_from_slice(&((SHORT + 0x40) as u16 / 2).to_be_bytes());
    s[SHORT + 0x40..SHORT + 0x42].copy_from_slice(&packed(&[6, 7, 8], 0));
    let entries = words(version);
    let mut dictionary = vec![1, b'.', ENTRY as u8, 0, entries.len() as u8];
    for entry in &entries {
        dictionary.extend(packed(entry, 6));
        dictionary.push(0);
    }
    s[WORDS..WORDS + dictionary.len()].copy_from_slice(&dictionary);
    // print; print_obj 1; sread; sread; quit
    s.push(0xb2);
    s.extend(text);
    s.extend([0x9a, 1]);
    s.extend([0xe4, 0x0f, 3, 0, 3, 0x40].repeat(2));
    s.push(0xba);
    s
}

#[test]
fn a_line_is_divided_into_the_words_of_the_dictionary() {
    for version in 1..=2 {
        let text = match version {
            // "Hi", a new line, "9" and "<".
            1 => packed(&[2, 13, 14, 1, 5, 16, 27], 0),
            // "Hi", the abbreviation "abc", a new line, "9" and "-".
            _ => packed(&[2, 13, 14, 1, 0, 3, 7, 5, 17, 28], 0),
        };
        let program = Program::new(Story::new(story(version, &text)).unwrap());
        for program in [program.clone(), Program::interpreted(story_of(&program))] {
            let mut m = Machine::new(program, Config::default());
            assert!(matches!(m.run(&mut (), 1000), Stop::Line { .. }));
            let shown = if version == 1 {
                "Hi\n9<ab"
            } else {
                "Hiabc\n9-ab"
            };
            assert_eq!(m.take_output().text, shown);
            assert_eq!(m.score(), Some(-2));
            m.give(&Input::Line("lamp a1 12 x12y. 21 lamps".into()))
                .unwrap();
            assert!(matches!(m.run(&mut (), 1000), Stop::Line { .. }));
            let parse = &m.memory()[PARSE..PARSE + 2 + 4 * 6];
            assert_eq!(parse[1], 6);
            let found: Vec<_> = parse[2..]
                .chunks(4)
                .map(|e| (usize::from(u16::from_be_bytes([e[0], e[1]])), e[2], e[3]))
                .collect();
            let entry = |n: usize| WORDS + 5 + ENTRY * n;
            let expected = [
                (entry(0), 4, 1),
                (entry(1), 2, 6),
                (entry(2), 2, 9),
                (entry(3), 4, 12),
                (entry(4), 1, 16),
                (0, 2, 18),
            ];
            assert_eq!(found, expected, "version {version}");
        }
    }
}

fn story_of(program: &Program) -> Story {
    Story::new(program.story().bytes().to_vec()).unwrap()
}

#[test]
fn later_operations_are_not_there() {
    for version in 1..=2 {
        // split_window 1
        let mut bytes = story(version, &packed(&[], 0));
        bytes.truncate(CODE);
        bytes.extend([0xea, 0x7f, 1]);
        let mut m = Machine::new(Program::new(Story::new(bytes).unwrap()), Config::default());
        assert!(matches!(m.run(&mut (), 10), Stop::Fault(_)));
    }
}
