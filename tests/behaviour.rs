//! Behaviour of the machine that `tests/machine.rs` leaves out, on versions 5, 6 and 8.
#[path = "common/play.rs"]
mod play;
use dezorkify::{
    Config, FaultKind, Input, InputError, Machine, Observer, Program, Snapshot, Stop, Story,
};
use play::{BUDGET, compile, program, seeded};
use std::sync::{Arc, LazyLock};

static STORIES: LazyLock<Vec<Arc<Program>>> =
    LazyLock::new(|| [5, 6, 8].map(|v| program(compile("keys", v))).into());

#[derive(Clone, Debug, PartialEq)]
enum Event {
    Read(u32, u8, u16),
    Write(u32, u8, u16, u16),
    Reset,
    Call(u32, u32, Vec<u16>),
    Leave(u32, Option<u16>),
}
use Event::*;

/// All events of memory and calls, with their instructions.
#[derive(Default)]
struct Log(Vec<(u32, Event)>);

impl Observer for Log {
    const MEMORY: bool = true;
    const FLOW: bool = true;
    fn read(&mut self, pc: u32, address: u32, size: u8, value: u16) {
        self.0.push((pc, Read(address, size, value)));
    }
    fn write(&mut self, pc: u32, address: u32, size: u8, old: u16, new: u16) {
        self.0.push((pc, Write(address, size, old, new)));
    }
    fn reset(&mut self, pc: u32) {
        self.0.push((pc, Reset));
    }
    fn call(&mut self, pc: u32, routine: u32, arguments: &[u16]) {
        self.0.push((pc, Call(pc, routine, arguments.to_vec())));
    }
    fn leave(&mut self, pc: u32, resume: u32, value: Option<u16>) {
        self.0.push((pc, Leave(resume, value)));
    }
}

impl Log {
    /// The addresses of the bytes that were written, in order.
    fn written(&self) -> Vec<u32> {
        let bytes = self.0.iter().flat_map(|(_, event)| match *event {
            Write(address, size, ..) => address..address + u32::from(size),
            _ => 0..0,
        });
        bytes.collect()
    }

    /// Whether a byte was read.
    fn reads(&self, address: u32) -> bool {
        let covers = |e: &Event| matches!(*e, Read(at, size, _) if (at..at + u32::from(size)).contains(&address));
        self.0.iter().any(|(_, e)| covers(e))
    }

    /// Calls and returns only.
    fn flow(&self) -> Vec<&(u32, Event)> {
        let flow = |e: &&(u32, Event)| matches!(e.1, Call(..) | Leave(..));
        self.0.iter().filter(flow).collect()
    }
}

/// A machine that waits for its first key, the addresses that it prints, and its program.
struct Player(Machine, Vec<u32>, Arc<Program>);

impl Player {
    fn new(p: &Arc<Program>, config: Config) -> Player {
        let mut m = Machine::new(p.clone(), config);
        assert_eq!(m.run(&mut (), BUDGET), Stop::Key { timer: None });
        let text = m.take_output().text;
        let numbers = text.split(' ').filter_map(|word| word.parse().ok());
        Player(m, numbers.collect(), p.clone())
    }

    /// Give a key, note what happens and check that the events explain all changes of memory.
    fn press(&mut self, key: char) -> (Stop, String, Log) {
        self.0.give(&Input::Key(key as u8)).unwrap();
        self.follow()
    }

    fn follow(&mut self) -> (Stop, String, Log) {
        let mut log = Log::default();
        let mut memory = self.0.memory().to_vec();
        let stop = self.0.run(&mut log, BUDGET);
        let mut reset = false;
        for (_, event) in &log.0 {
            match *event {
                Write(address, 1, old, new) => {
                    let byte = &mut memory[address as usize];
                    assert!(reset || u16::from(*byte) == old);
                    *byte = new as u8;
                }
                Write(address, _, old, new) => {
                    let word = &mut memory[address as usize..][..2];
                    assert!(reset || word == old.to_be_bytes());
                    word.copy_from_slice(&new.to_be_bytes());
                }
                Reset => reset = true,
                _ => {}
            }
        }
        assert!(reset || memory == self.0.memory());
        (stop, self.0.take_output().text, log)
    }

    fn say(&mut self, key: char) -> String {
        self.press(key).1
    }

    fn bytes(&self, address: u32, size: u32) -> &[u8] {
        &self.0.memory()[address as usize..(address + size) as usize]
    }
}

/// Run a check in each version.
fn each(check: impl Fn(u8, Player)) {
    for p in STORIES.iter() {
        check(p.story().layout().version, Player::new(p, seeded(7)));
    }
}

#[test]
fn undo_goes_back_level_by_level() {
    each(|_, mut p| {
        assert_eq!(p.say('b'), "0\n");
        for n in 1..=8 {
            assert_eq!(p.say('i'), format!("{n}\n"));
            assert_eq!(p.say('s'), format!("1 {n}\n"));
        }
        let from = p.0.snapshot();
        for n in (1..=8).rev() {
            p.say('i');
            let (_, text, log) = p.press('b');
            assert_eq!(text, format!("2 {n}\n"));
            assert_eq!(log.0.iter().filter(|(_, e)| *e == Reset).count(), 1);
        }
        assert_eq!(p.say('b'), "0\n");
        p.0.restore(&from).unwrap();
        assert_eq!(p.say('b'), "2 8\n", "a snapshot has the undo states");
    });
}

#[test]
fn restart_keeps_the_random_numbers_and_the_low_flags() {
    each(|_, mut p| {
        assert_eq!(p.say('i'), "1\n");
        // S 6.1.3
        p.0.give(&Input::Key(b'p')).unwrap();
        p.0.run(&mut (), 3);
        while p.0.memory()[0x11] & 1 == 0 {
            p.0.run(&mut (), 1);
        }
        let running = p.0.snapshot();
        let mut dice = Player::new(&STORIES[0], seeded(7));
        let expected = [dice.say('D'), dice.say('D')];
        p.0.run(&mut (), BUDGET);
        p.0.take_output();
        assert_eq!(p.say('D'), expected[0]);
        let (stop, text, log) = p.press('R');
        assert_eq!(stop, Stop::Key { timer: None });
        assert!(text.ends_with("ready\n"));
        assert_eq!(log.0.iter().filter(|(_, e)| *e == Reset).count(), 1);
        assert_eq!(p.say('D'), expected[1]);
        assert_eq!(p.say('i'), "1\n");
        assert_eq!(p.0.memory()[0x11] & 1, 0);
        p.0.restore(&running).unwrap();
        assert_eq!(p.0.memory()[0x11] & 1, 1);
    });
}

/// The numbers from 1 to 100 that a state gives.
fn dice(mut state: u32) -> String {
    let mut draw = || {
        state = state.wrapping_mul(22695477).wrapping_add(1);
        format!("{} ", (state >> 16 & 0x7fff) % 100 + 1)
    };
    [draw(), draw(), draw(), draw()].concat() + "\n"
}

#[test]
fn modes_of_random() {
    each(|_, mut p| {
        assert_eq!(p.say('D'), dice(7));
        assert_eq!(p.say('5'), "1 2 3 1 \n");
        assert_eq!(p.say('D'), "2 3 1 2 \n");
        assert_eq!(p.say('0'), dice(7));
        assert_eq!(p.say('m'), dice(1000));
        p.0.reseed(0);
        assert_eq!(p.say('D'), dice(1));
        assert_eq!(p.say('0'), dice(1), "the new seed is the seed");
        // Chosen draws outlast a new seed, a restart and a snapshot, and precede a sequence.
        p.0.choose(&[9, 100, 101, 0, 8]);
        assert_eq!(p.say('5'), "9 100 1 36 \n");
        p.0.reseed(5);
        p.press('R');
        let from = p.0.snapshot();
        p.0.choose(&[]);
        assert_eq!(p.say('D'), dice(5));
        p.0.restore(&from).unwrap();
        let first = dice(5);
        let rest: Vec<_> = first.split(' ').take(3).collect();
        assert_eq!(p.say('D'), format!("8 {} \n", rest.join(" ")));
    });
}

#[test]
fn copies_write_each_byte() {
    each(|_, mut p| {
        let from = p.1[0];
        // Inform keeps the key in a global, before the arrays.
        let arrays = |log: &Log| {
            let mut written = log.written();
            written.retain(|&at| at >= from);
            written
        };
        let (_, text, log) = p.press('f');
        assert_eq!(text, "1 2 1 2 3 4 5 6 \n");
        assert_eq!(arrays(&log), Vec::from_iter((from + 2..from + 8).rev()));
        assert!((from..from + 6).all(|at| log.reads(at)));
        let (_, text, log) = p.press('g');
        assert_eq!(text, "1 2 1 2 1 2 1 2 \n");
        assert_eq!(arrays(&log), Vec::from_iter(from + 2..from + 8));
        let (_, text, log) = p.press('z');
        assert_eq!(text, "0 0 0 0 1 2 1 2 \n");
        assert_eq!(arrays(&log), Vec::from_iter(from..from + 4));
    });
}

#[test]
fn encoding_and_words_write_each_byte() {
    each(|_, mut p| {
        let [_, line, parse, coded, ..] = p.1[..] else {
            panic!()
        };
        let (_, _, log) = p.press('e');
        let story = Story::new(p.0.memory().to_vec()).unwrap();
        assert_eq!(story.text(coded).unwrap().0, "ball");
        assert!(log.written().ends_with(&Vec::from_iter(coded..coded + 6)));
        assert!((line + 5..line + 9).all(|at| log.reads(at)));
        let ball = p.bytes(coded, 6).to_vec();
        let (_, _, log) = p.press('t');
        // Unknown words keep their entries, and the fixture had set a byte of one.
        let entry = p.bytes(parse, 10).to_vec();
        let word = u32::from(u16::from_be_bytes([entry[2], entry[3]]));
        assert_eq!(p.bytes(word, 6), ball);
        assert_eq!((entry[0], entry[1]), (5, 3));
        assert_eq!(entry[4..10], [4, 2, 77, 0, 0, 0]);
        let first = [parse + 2, parse + 3, parse + 4, parse + 5, parse + 1];
        assert!(log.written().ends_with(&first), "{:?}", log.written());
        assert!((line + 2..line + 9).all(|at| log.reads(at)));
    });
}

#[test]
fn text_tables_nest_and_write_their_length() {
    each(|_, mut p| {
        let (outer, inner) = (p.1[4], p.1[5]);
        let (_, text, log) = p.press('3');
        assert_eq!(text, "3 4\n");
        assert_eq!(p.bytes(outer, 5), b"\0\x03abf");
        assert_eq!(p.bytes(inner, 6), b"\0\x04cde\r");
        let mut written = log.written();
        written.retain(|at| (outer..inner + 80).contains(at));
        let order = [
            outer + 2..outer + 4,
            inner + 2..inner + 6,
            inner..inner + 2,
            outer + 4..outer + 5,
            outer..outer + 2,
        ];
        assert_eq!(written, Vec::from_iter(order.into_iter().flatten()));
        for _ in 0..15 {
            p.say('i');
        }
        assert_eq!(p.say('n'), "closed\n", "16 levels");
        p.say('i');
        let (stop, ..) = p.press('n');
        assert!(matches!(stop, Stop::Fault(f) if f.kind == FaultKind::Streams));
    });
}

#[test]
fn a_faulting_instruction_makes_no_events() {
    each(|_, mut p| {
        let before = p.0.memory().to_vec();
        let (stop, _, log) = p.press('F');
        let Stop::Fault(fault) = stop else {
            panic!("{stop:?}")
        };
        assert_eq!(fault.kind, FaultKind::Write);
        let line = p.1[1] as usize;
        assert_eq!(p.0.memory()[line..], before[line..]);
        assert!(log.0.iter().all(|(pc, _)| *pc != fault.pc));
        let mut p = Player::new(&STORIES[0], seeded(7));
        let (stop, _, log) = p.press('X');
        assert!(matches!(stop, Stop::Fault(f) if f.kind == FaultKind::Return));
        assert!(log.flow().is_empty());
    });
}

#[test]
fn throw_leaves_every_frame_that_it_ends() {
    each(|_, mut p| {
        let (_, text, log) = p.press('x');
        assert_eq!(text, "42\n");
        let flow = log.flow();
        let [(_, Call(..)), (_, Call(..)), (_, Call(..)), leaves @ ..] = &flow[..] else {
            panic!("{flow:?}")
        };
        let values = leaves.iter().map(|(_, e)| match e {
            Leave(_, value) => *value,
            _ => panic!("{e:?}"),
        });
        assert_eq!(values.collect::<Vec<_>>(), [None, None, Some(42)]);
        assert!(leaves.iter().all(|(pc, _)| *pc == leaves[0].0));
    });
}

#[test]
fn timers_call_from_the_input_instruction() {
    each(|_, mut p| {
        let (stop, ..) = p.press('T');
        let Stop::Key { timer: Some(timer) } = stop else {
            panic!("{stop:?}")
        };
        assert_eq!(timer.tenths, 3);
        let input = p.0.pc();
        let from = p.0.snapshot();
        for value in [0, 1] {
            p.0.give(&Input::Timeout).unwrap();
            let (end, text, log) = p.follow();
            let flow = log.flow();
            assert_eq!(flow[0], &(input, Call(input, timer.routine, vec![])));
            assert_eq!(flow[1].1, Leave(input, Some(value)));
            assert_eq!(flow.len(), 2);
            match value {
                0 => assert_eq!((end, text.as_str(), p.0.pc()), (stop, "", input)),
                _ => assert_eq!(text, "0 2\n"),
            }
        }
        p.0.restore(&from).unwrap();
        assert_eq!(p.say('A'), "65 0\n");
    });
}

/// Give an input to a line prompt that the key `L` or `l` made, and return what the story prints.
fn finish(p: &mut Player, key: char, input: Input) -> Result<(String, Log), InputError> {
    let stop = p.press(key).0;
    assert!(matches!(stop, Stop::Line { timer: None, .. }));
    let input = p.0.give(&input);
    input.map(|()| p.follow()).map(|(_, text, log)| (text, log))
}

#[test]
fn keys_that_end_a_line() {
    each(|_, mut p| {
        let from = p.0.snapshot();
        let (line, parse) = (p.1[1], p.1[2]);
        let ended = |key| Input::Ended("Ball".into(), key);
        let (text, log) = finish(&mut p, 'L', ended(129)).unwrap();
        assert_eq!(text, "129 4\n");
        assert_eq!(p.bytes(line, 6), b"\x14\x04ball");
        assert_eq!(p.bytes(parse + 1, 1), [1]);
        let written = log.written();
        assert!((line + 1..line + 6).all(|at| written.contains(&at)));
        assert!((parse + 1..parse + 6).all(|at| written.contains(&at)));
        // The fixture leaves the line in the buffer for `l`.
        let from_line = p.0.snapshot();
        let (room, typed) = (16, 4);
        let waits = Stop::Line {
            timer: None,
            room,
            typed,
        };
        assert_eq!(p.press('l').0, waits);
        let long = Input::Ended("x".repeat(17), 13);
        assert_eq!(p.0.give(&long), Err(InputError::Long));
        p.0.restore(&from_line).unwrap();
        let more = Input::Line("s!".into());
        let (text, _) = finish(&mut p, 'l', more).unwrap();
        assert_eq!(text, "13 6\n");
        assert_eq!(p.bytes(line, 8), b"\x14\x06balls!");
        for key in [130, b'a'] {
            p.0.restore(&from).unwrap();
            p.press('L');
            let before = p.0.snapshot();
            assert_eq!(p.0.give(&ended(key)), Err(InputError::Unexpected));
            assert!(p.0.snapshot() == before);
        }
        for input in [Input::Key(65), Input::Timeout] {
            assert_eq!(p.0.give(&input), Err(InputError::Unexpected));
        }
        let before = p.0.memory().to_vec();
        p.0.give(&ended(13)).unwrap();
        assert!(p.0.memory() == before, "memory changes in the next run");
        // Characters that ZSCII lacks still take a place.
        p.0.restore(&from).unwrap();
        let full = format!("\u{2603}{}", "x".repeat(19));
        finish(&mut p, 'L', Input::Line(full.clone())).unwrap();
        assert_eq!(p.bytes(line, 4), b"\x14\x14?x");
        // The buffer can shrink before the run that takes the line.
        p.0.restore(&from).unwrap();
        p.press('L');
        p.0.give(&Input::Line(full)).unwrap();
        p.0.poke(line, &[3]).unwrap();
        p.follow();
        assert_eq!(p.bytes(line, 6), b"\x03\x03?xx\0");
    });
}

#[test]
fn abbreviations_can_change() {
    each(|_, p| {
        let slow = Program::uncached(Story::new(p.2.story().bytes().to_vec()).unwrap());
        for mut p in [p, Player::new(&slow, seeded(7))] {
            for (key, word) in [('S', "red"), ('B', "blue"), ('S', "red")] {
                assert_eq!(p.say(key), format!("It is {word}.\n"));
            }
        }
    });
}

#[test]
fn the_upper_window() {
    each(|version, mut p| {
        p.0.give(&Input::Key(b'w')).unwrap();
        p.0.run(&mut (), BUDGET);
        let output = p.0.take_output();
        assert_eq!(output.text, "2 7\n");
        if version == 6 {
            assert!(output.upper.is_empty());
            return;
        }
        assert_eq!(output.upper, ["", "    Hi", ""]);
        let drawn = p.0.snapshot();
        p.press('c');
        p.0.give(&Input::Key(b'c')).unwrap();
        p.0.run(&mut (), BUDGET);
        assert_eq!(p.0.take_output().upper, ["", "    H", ""]);
        p.press('v');
        assert!(p.0.take_output().upper.is_empty());
        p.0.restore(&drawn).unwrap();
        assert_eq!(p.0.take_output().upper, ["", "    Hi", ""]);
    });
}

/// Whether text is kept changes nothing in the story.
#[test]
fn dropped_text() {
    each(|_, mut p| {
        let quiet = Config {
            text: false,
            ..seeded(7)
        };
        let mut q = Player(Machine::new(p.2.clone(), quiet), vec![], p.2.clone());
        q.0.run(&mut (), BUDGET);
        for key in ['w', 'S', '3', 'o', 'N', 'W', 'P', 'p'] {
            p.press(key);
            q.0.give(&Input::Key(key as u8)).unwrap();
            q.0.run(&mut (), BUDGET);
            let output = q.0.take_output();
            assert_eq!((output.text.as_str(), output.upper.len()), ("", 0));
            assert!(output.windows.is_empty());
            assert!(p.0.snapshot() == q.0.snapshot(), "{key}");
        }
    });
}

#[test]
fn the_transcript_has_what_is_printed_while_it_is_on() {
    each(|_, mut p| {
        p.0.give(&Input::Key(b'p')).unwrap();
        p.0.run(&mut (), BUDGET);
        let output = p.0.take_output();
        assert_eq!(output.text, "copied\nnot\n");
        assert_eq!(output.transcript, "copied\n");
    });
}

#[test]
fn object_0_and_attributes_out_of_range() {
    each(|_, mut p| {
        let before = p.0.memory().to_vec();
        assert_eq!(p.say('o'), "0 0 0 0 0 ball\n");
        assert_eq!(p.say('a'), "set done\n");
        let (globals, after) = (p.2.story().layout().globals as usize, p.1[0] as usize);
        assert!(p.0.memory()[..globals] == before[..globals]);
        assert!(p.0.memory()[after..] == before[after..]);
    });
}

#[test]
fn characters() {
    each(|_, mut p| assert_eq!(p.say('u'), "\u{e9}\u{2603} 3\n"));
}

/// The rows of the table in docs/vm.md, one for each line.
#[test]
fn choices_that_the_standard_leaves() {
    each(|_, mut p| {
        let lines = ["11 77 77 5", "0 0 -1 -1 0", "-32768 0 258", ""];
        assert_eq!(p.say('r'), lines.join("\n"));
    });
}

#[test]
fn windows_of_version_6() {
    let mut p = Player::new(&STORIES[1], seeded(7));
    // The stack of the story takes 11 at word 3 and 12 at word 2.
    let expected = "5 6 7 8 1 2 1 2 99 0 0 521 1 257 10 \n11112 11 3 none\n";
    p.0.give(&Input::Key(b'W')).unwrap();
    p.0.run(&mut (), BUDGET);
    let output = p.0.take_output();
    assert_eq!(output.text, expected);
    let (before, after) = expected.split_at(expected.find('\n').unwrap());
    let windows = [(0, before), (2, "dropped"), (0, after)];
    assert_eq!(
        output.windows,
        windows.map(|(n, text)| (n, text.to_string()))
    );
    assert!(p.0.take_output().windows.is_empty());
    assert_eq!(p.say('P'), "one\ntwo\nthree\n");
}

#[test]
fn new_lines_call_a_routine_in_version_6() {
    let p = &STORIES[1];
    let text = "a\n0b\n1c\nx\ny\nz3r\n6\n";
    let mut whole = Player::new(p, seeded(7));
    let (_, printed, log) = whole.press('N');
    assert_eq!(printed, text);
    // The routine returns 7 to the instruction that prints.
    let flow = log.flow();
    let routines: Vec<_> = flow
        .windows(2)
        .filter_map(|pair| match pair {
            [
                (pc, Call(_, routine, arguments)),
                (_, Leave(resume, Some(7))),
            ] => {
                assert_eq!((*pc, arguments.len()), (*resume, 0));
                Some(*routine)
            }
            _ => None,
        })
        .collect();
    assert_eq!(routines.len(), 4);
    assert!(routines.iter().all(|r| *r == routines[0]));
    // Text that waits for a routine survives a budget and a snapshot.
    let mut parts = Player::new(p, seeded(7));
    let mut other = Player::new(p, seeded(1));
    parts.0.give(&Input::Key(b'N')).unwrap();
    let mut printed = String::new();
    while parts.0.run(&mut (), 1) == Stop::Budget {
        printed += &parts.0.take_output().text;
        other.0.restore(&parts.0.snapshot()).unwrap();
        std::mem::swap(&mut parts, &mut other);
    }
    assert_eq!(printed + &parts.0.take_output().text, text);
    assert!(parts.0.snapshot() == whole.0.snapshot());
}

/// A story of version 5 with code in dynamic memory from its start at 0x40. Global 16 is at 0x100.
fn raw(code: &[u8]) -> Vec<u8> {
    let mut story = vec![0; 0x400];
    story[0] = 5;
    for (at, value) in [
        (0x04, 0x300u16),
        (0x06, 0x40),
        (0x08, 0x2f0),
        (0x0a, 0x180),
        (0x0c, 0x100),
        (0x0e, 0x2e0),
    ] {
        story[at..at + 2].copy_from_slice(&value.to_be_bytes());
    }
    story[0x40..0x40 + code.len()].copy_from_slice(code);
    story
}

#[test]
fn code_that_changes_itself() {
    // 40: add 1 n -> g16; 44: inc_chk g17 1 ?4f; 48: storeb 0 0x42 7; 4d: jump 40; 50: quit
    let mut code = vec![0x14, 1, 5, 16, 0x05, 17, 1, 0xca, 0xe2, 0x57, 0, 0x42, 7];
    code.extend([0x8c, 0xff, 0xf2, 0xba]);
    let story = || Story::new(raw(&code)).unwrap();
    for p in [Program::new(story()), Program::uncached(story())] {
        let mut m = Machine::new(p, Config::default());
        assert_eq!(m.run(&mut (), 1), Stop::Budget);
        assert_eq!(m.global(16), 6);
        assert_eq!(m.run(&mut (), 100), Stop::Quit);
        assert_eq!((m.global(16), m.pc()), (8, 0x50));
        assert_eq!(m.steps(), 7);
    }
}

fn fault(code: &[u8]) -> (Stop, Snapshot, Log) {
    let mut m = Machine::new(program(raw(code)), Config::default());
    let mut log = Log::default();
    let stop = m.run(&mut log, 100);
    (stop, m.snapshot(), log)
}

#[test]
fn an_empty_stack_is_a_fault() {
    let instructions: [(&str, &[u8]); 8] = [
        ("store", &[0x0d, 0, 5]),
        ("load", &[0x9e, 0, 16]),
        ("inc", &[0x95, 0]),
        ("dec", &[0x96, 0]),
        ("inc_chk", &[0x05, 0, 5, 0xc2]),
        ("dec_chk", &[0x04, 0, 5, 0xc2]),
        ("pull", &[0xe9, 0x7f, 16]),
        ("add", &[0x54, 0, 1, 16]),
    ];
    for (name, code) in instructions {
        let (stop, ..) = fault(code);
        let empty = |f: dezorkify::Fault| (f.pc, f.kind) == (0x40, FaultKind::StackEmpty);
        assert!(matches!(stop, Stop::Fault(f) if empty(f)), "{name}");
    }
}

/// An instruction that counts and then returns from the main routine takes back the count.
#[test]
fn a_write_before_a_fault_is_taken_back() {
    let start = Machine::new(program(raw(&[0xba])), Config::default()).memory()[0x100..].to_vec();
    for code in [[0x05, 16, 0, 0xc1], [0x04, 16, 5, 0xc0]] {
        let (stop, after, log) = fault(&code);
        assert!(matches!(stop, Stop::Fault(f) if f.kind == FaultKind::Return));
        assert!(after.memory()[0x100..] == start[..after.memory().len() - 0x100]);
        assert!(log.written().is_empty() && log.flow().is_empty());
    }
}

/// The entries of objects 1 and 0x8001 are 65536 * 7 bytes apart, so they are the same.
#[test]
fn entries_of_objects_wrap() {
    // Object 1 has attribute 0, parent 2 and property 5 in a table at 0x250.
    let run = |object: [u8; 2]| {
        let [high, low] = object;
        // get_prop, get_prop_addr and get_next_prop of property 5 -> g16, g17, g18
        let mut code = vec![];
        for (op, global) in [(0xd1, 16), (0xd2, 17), (0xd3, 18)] {
            code.extend([op, 0x1f, high, low, 5, global]);
        }
        // get_parent -> g19; test_attr 0 ?~end; clear_attr 0; set_attr 1; end: quit
        code.extend([0x83, high, low, 19, 0xca, 0x1f, high, low, 0, 0x4c]);
        code.extend([0xcc, 0x1f, high, low, 0, 0xcb, 0x1f, high, low, 1, 0xba]);
        let mut story = raw(&code);
        let entry = 0x180 + 126;
        (story[entry], story[entry + 7]) = (0x80, 2);
        story[entry + 12..entry + 14].copy_from_slice(&0x250u16.to_be_bytes());
        story[0x250..0x255].copy_from_slice(&[0, 0x45, 3, 4, 0]);
        let mut m = Machine::new(program(story), Config::default());
        assert_eq!(m.run(&mut (), 100), Stop::Quit);
        assert_eq!([16, 17, 18, 19].map(|g| m.global(g)), [0x304, 0x252, 0, 2]);
        assert_eq!(m.memory()[entry], 0x40);
        m.memory()[0x100..].to_vec()
    };
    assert!(run([0, 1]) == run([0x80, 1]));
}

/// What a search passes on its way is read (docs/vm.md, "Observers").
#[test]
fn reads_cover_the_way_to_a_result() {
    // Object 1 has child 2, 2 has siblings 3 and 4, and properties 9 and 5 are in a table at 0x250.
    let mut story = raw(&[0x99, 4, 0x11, 1, 5, 16, 0xba]);
    let entry = |n: usize| 0x180 + 126 + (n - 1) * 14;
    for (n, parent, sibling, child) in [(1, 0, 0, 2), (2, 1, 3, 0), (3, 1, 4, 0), (4, 1, 0, 0)] {
        for (at, value) in [(7, parent), (9, sibling), (11, child)] {
            story[entry(n) + at] = value;
        }
    }
    story[entry(1) + 12..entry(1) + 14].copy_from_slice(&0x250u16.to_be_bytes());
    story[0x250..0x258].copy_from_slice(&[0, 0x49, 1, 2, 0x45, 3, 4, 0]);
    let mut m = Machine::new(program(story), Config::default());
    let mut log = Log::default();
    assert_eq!(m.run(&mut log, 100), Stop::Quit);
    assert_eq!(m.global(16), 0x0304);
    let word = |at: usize| [at as u32, at as u32 + 1];
    let relatives = [
        entry(4) + 6,
        entry(1) + 10,
        entry(2) + 8,
        entry(3) + 8,
        entry(1) + 12,
    ];
    let passed = [0x250, 0x251, 0x254, 0x255, 0x256];
    for at in relatives.into_iter().flat_map(word).chain(passed) {
        assert!(log.reads(at), "{at:x}");
    }
}

/// A dictionary that the story made in dynamic memory, with entries out of order.
#[test]
fn words_in_a_changing_dictionary() {
    // tokenise 0x260 0x270 0x280, quit
    let mut story = raw(&[0xfb, 0x03, 2, 0x60, 2, 0x70, 2, 0x80, 0xba]);
    let mut put = |at: usize, bytes: &[u8]| story[at..at + bytes.len()].copy_from_slice(bytes);
    put(0x260, b"\x09\x03b,a");
    put(0x270, &[4]);
    // One separator, entries of 7 bytes, and -3 of them: b, a and c.
    put(0x280, &[1, b',', 7, 0xff, 0xfd]);
    for (n, letter) in [7u8, 6, 8].into_iter().enumerate() {
        put(0x285 + 7 * n, &[letter << 2, 0xa5, 0x14, 0xa5, 0x94, 0xa5]);
    }
    let mut m = Machine::new(program(story), Config::default());
    let mut log = Log::default();
    assert_eq!(m.run(&mut log, 10), Stop::Quit);
    let expected = [3, 2, 0x85, 1, 2, 0, 0, 1, 3, 2, 0x8c, 1, 4];
    assert_eq!(m.memory()[0x271..0x27e], expected);
    let passed = (0x280..0x28b).chain(0x28c..0x292).chain(0x293..0x299);
    assert!(
        passed
            .chain(0x260..0x265)
            .filter(|&at| at != 0x260)
            .all(|at| log.reads(at))
    );
    assert!(
        !log.reads(0x28b),
        "what follows the text of an entry does not matter"
    );
}

/// Data accesses stop at the end of the window, but the header of a routine can lie on both sides.
#[test]
fn a_routine_header_across_the_window() {
    let mut s = vec![0; 0x10100];
    s[0] = 4;
    for (at, value) in [
        (0x04, 0x400u16),
        (0x06, 0x400),
        (0x0c, 0x100),
        (0x0e, 0x400),
    ] {
        s[at..at + 2].copy_from_slice(&value.to_be_bytes());
    }
    // Call the routine at 0xfffc, whose third local starts as 7, and store it in the first global.
    s[0x400..0x406].copy_from_slice(&[0xe0, 0x3f, 0x3f, 0xff, 0x10, 0xba]);
    s[0xfffc..0x10005].copy_from_slice(&[3, 0, 5, 0, 6, 0, 7, 0xab, 3]);
    let mut m = Machine::new(Program::new(Story::new(s).unwrap()), Config::default());
    assert_eq!(m.run(&mut (), 10), Stop::Quit);
    assert_eq!(m.global(16), 7);
}

/// Arguments replace initial values, which stay for the other locals, and those that have no local
/// are dropped but count.
#[test]
fn arguments_and_initial_values() {
    // The routine at 0x380 has locals and jumps to itself.
    let frame = |version: u8, call: &[u8], header: &[u8]| {
        let mut story = raw(call);
        story[0] = version;
        story[0x380..0x380 + header.len()].copy_from_slice(header);
        let story = || Story::new(story.clone()).unwrap();
        let frame = |p| {
            let mut m = Machine::new(p, Config::default());
            assert_eq!(m.run(&mut (), 3), Stop::Budget);
            let frame = m.frames().pop().unwrap();
            assert!(frame.stack.is_empty());
            (frame.locals, frame.arguments)
        };
        let found = frame(Program::new(story()));
        assert_eq!(found, frame(Program::uncached(story())));
        found
    };
    let jump = [0x8c, 0xff, 0xff];
    let values = [&[3, 0, 5, 0, 6, 0, 7][..], &jump].concat();
    // call 0xe0, call_vs2 0xec, with the packed address 0xe0
    let one = [0xe0, 0x1f, 0, 0xe0, 9, 16];
    assert_eq!(frame(4, &one, &values), (vec![9, 6, 7], 1));
    let none = [0xe0, 0x3f, 0, 0xe0, 16];
    assert_eq!(frame(4, &none, &values), (vec![5, 6, 7], 0));
    let seven = [0xec, 0x15, 0x55, 0, 0xe0, 1, 2, 3, 4, 5, 6, 7, 16];
    assert_eq!(frame(4, &seven, &values), (vec![1, 2, 3], 7));
    let zeros = |locals| [&[locals][..], &jump].concat();
    assert_eq!(frame(5, &seven, &zeros(2)), (vec![1, 2], 7));
    let most = [&[1, 2, 3, 4, 5, 6, 7][..], &[0; 8]].concat();
    assert_eq!(frame(5, &seven, &zeros(15)), (most, 7));
}
