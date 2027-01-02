//! Instructions encoded by hand, and the opcodes of the Standard in every version.
use dezorkify::{
    Audit, Basis, Branch, ErrorKind, Info, Kind, Operand::*, Story, Target, audit, disassemble,
};
use retrochipmap::{ZKind, ZOpcode, zmachine};

const CODE: usize = 0x200;

/// A story with nothing but a header, empty tables and code.
fn story(version: u8, code: &[u8]) -> Vec<u8> {
    let mut s = vec![0; 0x800];
    s[0] = version;
    let mut word = |at: usize, value: usize| {
        s[at..at + 2].copy_from_slice(&(value as u16).to_be_bytes());
    };
    word(0x04, CODE);
    word(0x06, if version == 6 { CODE / 4 } else { CODE });
    word(0x08, 0x1f0);
    word(0x0a, 0x40);
    word(0x0c, 0x100);
    word(0x0e, 0x1f0);
    word(0x18, 0xc0);
    s[CODE..CODE + code.len()].copy_from_slice(code);
    s
}

fn decode(version: u8, code: &[u8]) -> Result<dezorkify::Insn, dezorkify::Error> {
    Story::new(story(version, code))
        .unwrap()
        .decode(CODE as u32)
}

#[test]
fn every_opcode_in_every_version() {
    let has = |row: ZOpcode, flag| row.flags & flag != 0;
    for version in 1..=8 {
        for kind in [ZKind::Two, ZKind::One, ZKind::Zero, ZKind::Var, ZKind::Ext] {
            let count = match kind {
                ZKind::Two | ZKind::Var => 32,
                ZKind::Ext => 255,
                _ => 16,
            };
            for n in 0..count {
                if (kind, n) == (ZKind::Zero, 14) || kind == ZKind::Ext && version < 5 {
                    continue;
                }
                let mut code = match kind {
                    ZKind::Two => vec![n, 1, 2],
                    ZKind::One => vec![0x90 | n, 1],
                    ZKind::Zero => vec![0xb0 | n],
                    ZKind::Var if matches!(n, 12 | 26) => vec![0xe0 | n, 0x5f, 0xff, 1, 2],
                    ZKind::Var => vec![0xe0 | n, 0x5f, 1, 2],
                    ZKind::Ext => vec![0xbe, n, 0x5f, 1, 2],
                };
                let what = format!("version {version} {kind:?}:{n}");
                let Some(row) = zmachine::opcode(version, kind, n) else {
                    code.extend([0xff; 4]);
                    assert!(decode(version, &code).is_err(), "{what} does not exist");
                    continue;
                };
                let stores = has(row, zmachine::OP_STORE);
                let branches = has(row, zmachine::OP_BRANCH);
                code.extend(stores.then_some(0x11));
                code.extend(branches.then_some(0xc1));
                let text = has(row, zmachine::OP_TEXT).then_some((CODE + code.len()) as u32);
                if text.is_some() {
                    code.extend([0x94, 0xa5]);
                }
                let i = decode(version, &code).unwrap_or_else(|e| panic!("{what}: {e}"));
                assert_eq!(i.op, row.op, "{what}");
                assert_eq!(i.store, stores.then_some(0x11), "{what}");
                let taken = Branch {
                    when: true,
                    to: Target::Return(true),
                };
                assert_eq!(i.branch, branches.then_some(taken), "{what}");
                assert_eq!(i.text, text, "{what}");
                assert_eq!(i.next as usize, CODE + code.len(), "{what}");
                let operands: &[_] = match kind {
                    ZKind::Zero => &[],
                    ZKind::One => &[Small(1)],
                    _ => &[Small(1), Small(2)],
                };
                assert_eq!(i.operands(), operands, "{what}");
            }
        }
    }
}

#[test]
fn clean_stack_pop() {
    let pop = decode(4, &[0xbe, 21, 0xff]).unwrap();
    assert_eq!(pop.op, dezorkify::Op::Pop);
    assert_eq!(pop.next, CODE as u32 + 3);
    assert!(decode(4, &[0xbe, 21, 0x7f, 1]).is_err());
    assert_eq!(
        decode(6, &[0xbe, 21, 0x7f, 1]).unwrap().op,
        dezorkify::Op::PopStack
    );
}

#[test]
fn operand_forms() {
    let operands = |version, code: &[u8]| decode(version, code).unwrap().operands().to_vec();
    assert_eq!(operands(3, &[0x54, 1, 2, 0]), [Variable(1), Small(2)]);
    assert_eq!(operands(3, &[0x34, 1, 2, 0]), [Small(1), Variable(2)]);
    assert_eq!(operands(3, &[0x74, 1, 2, 0]), [Variable(1), Variable(2)]);
    assert_eq!(
        operands(3, &[0xd4, 0x1f, 1, 2, 3, 0]),
        [Large(0x102), Small(3)]
    );
    assert_eq!(operands(3, &[0x8b, 1, 2]), [Large(0x102)]);
    assert_eq!(operands(3, &[0xab, 9]), [Variable(9)]);
    assert_eq!(operands(3, &[0xc1, 0x55, 1, 2, 3, 4, 0xc1]).len(), 4);
    let many = [0xec, 0x55, 0x55, 1, 2, 3, 4, 5, 6, 7, 8, 0];
    assert_eq!(operands(4, &many), [1, 2, 3, 4, 5, 6, 7, 8].map(Small));
    assert!(decode(3, &[0xe0, 0xd5, 1, 2, 3, 0]).is_err());
    assert!(decode(4, &[0xec, 0x5f, 0x5f, 1, 2, 3, 4, 0]).is_err());
}

#[test]
fn branch_forms() {
    let branch = |bytes: &[u8]| {
        let code = [&[0x90, 1][..], bytes].concat();
        let i = decode(5, &code).unwrap();
        assert_eq!(i.next as usize, CODE + code.len());
        (i.branch.unwrap(), i.next)
    };
    let short = branch(&[0x40 | 10]);
    assert_eq!(
        (short.0.when, short.0.to),
        (false, Target::Address(short.1 + 8))
    );
    let back = branch(&[0xbf, 0xfa]);
    assert_eq!(
        (back.0.when, back.0.to),
        (true, Target::Address(back.1 - 8))
    );
    let far = branch(&[0x1f, 0xff]);
    assert_eq!(
        (far.0.when, far.0.to),
        (false, Target::Address(far.1 + 0x1ffd))
    );
    assert_eq!(branch(&[0xc0]).0.to, Target::Return(false));
    assert_eq!(branch(&[0x80, 0x01]).0.to, Target::Return(true));
}

#[test]
fn packed_addresses() {
    for (version, routine, string) in [
        (1, 0x2468, 0x2468),
        (2, 0x2468, 0x2468),
        (3, 0x2468, 0x2468),
        (4, 0x48d0, 0x48d0),
        (5, 0x48d0, 0x48d0),
        (6, 0x48d0 + 0x80, 0x48d0 + 0x100),
        (7, 0x48d0 + 0x80, 0x48d0 + 0x100),
        (8, 0x91a0, 0x91a0),
    ] {
        let mut s = story(version, &[0xba]);
        s[0x28..0x2c].copy_from_slice(&[0, 0x10, 0, 0x20]);
        if version == 6 {
            s[6..8].copy_from_slice(&(((CODE - 0x80) / 4) as u16).to_be_bytes());
        }
        let story = Story::new(s).unwrap();
        let layout = story.layout();
        assert_eq!(layout.routine(0x1234), routine, "version {version}");
        assert_eq!(layout.string(0x1234), string, "version {version}");
        let main = CODE as u32 + u32::from(version == 6);
        assert_eq!(layout.initial_pc, main, "version {version}");
    }
}

/// Z-characters as the words of a text, padded.
fn packed(codes: &[u8]) -> Vec<u8> {
    let mut codes = codes.to_vec();
    codes.resize(codes.len().max(1).next_multiple_of(3), 5);
    let last = codes.len() / 3 - 1;
    let words = codes.chunks(3).enumerate().flat_map(|(i, c)| {
        let word = u16::from(c[0]) << 10 | u16::from(c[1]) << 5 | u16::from(c[2]);
        (word | u16::from(i == last) << 15).to_be_bytes()
    });
    words.collect()
}

/// The addresses of the abbreviations 0 to 6 that `planted` gives a story.
const SHORT: [usize; 7] = [0x180, 0x184, 0x188, 0x18c, 0x300, 0x340, 0x380];

/// Abbreviation 0 is "abc", 1 has it twice, 2 has 1 and 3 has itself. Abbreviation 4 has 5 forty
/// times and 5 has 6 as often, which is empty as are all after it. The last is beyond the story.
fn planted(s: &mut [u8]) {
    let count = usize::from(zmachine::version(s[0]).unwrap().abbreviations);
    let many = |to: u8| [1, to].repeat(40);
    let texts = [
        vec![6, 7, 8],
        vec![1, 0, 1, 0],
        vec![1, 1],
        vec![1, 3],
        many(5),
        many(6),
        vec![],
    ];
    for n in 0..count {
        let at = SHORT[n.min(SHORT.len() - 1)];
        s[0xc0 + 2 * n..][..2].copy_from_slice(&((at / 2) as u16).to_be_bytes());
    }
    if let Some(last) = count.checked_sub(1) {
        s[0xc0 + 2 * last..][..2].copy_from_slice(&[0xff, 0xff]);
    }
    for (at, text) in SHORT.into_iter().zip(texts) {
        let words = packed(&text);
        s[at..at + words.len()].copy_from_slice(&words);
    }
}

#[test]
fn text_constructions() {
    let text = |version, codes: &[u8]| {
        let code = packed(codes);
        let mut s = story(version, &code);
        planted(&mut s);
        let (text, end) = Story::new(s)?.text(CODE as u32)?;
        assert_eq!(end as usize, CODE + code.len());
        Ok::<_, dezorkify::Error>(text)
    };
    let wrong = |version, codes: &[u8]| {
        let error = text(version, codes).unwrap_err();
        (error.kind, error.address)
    };
    for version in 3..=8 {
        assert_eq!(text(version, &[6, 4, 6, 6]).unwrap(), "aAa");
        assert_eq!(text(version, &[0, 5, 7, 5, 8, 5, 31]).unwrap(), " \n0)");
        assert_eq!(text(version, &[5, 6, 2, 0]).unwrap(), "@");
        assert_eq!(text(version, &[5, 6, 4, 27]).unwrap(), "ä");
        assert_eq!(text(version, &[5, 6, 2]).unwrap(), "");
        assert_eq!(text(version, &[1, 0, 6]).unwrap(), "abca");
        assert_eq!(text(version, &[1, 1, 1, 2]).unwrap(), "abcabcabcabc");
        assert_eq!(wrong(version, &[3, 31]), (ErrorKind::End, 0x1fffe));
    }
    for version in 2..=8 {
        assert_eq!(text(version, &[1, 5]).unwrap(), "");
        assert_eq!(wrong(version, &[6, 1, 3]), (ErrorKind::Abbreviation, 0x18c));
        assert_eq!(wrong(version, &[1, 4]).0, ErrorKind::Text);
    }
    // A shift is for one character and a lock for all that follow, each from the locked alphabet.
    for version in 1..=2 {
        assert_eq!(text(version, &[6, 2, 6, 6, 3, 6, 2, 0]).unwrap(), "aAa@");
        assert_eq!(text(version, &[4, 6, 7, 3, 6, 2, 31, 7]).unwrap(), "ABa)B");
        assert_eq!(
            text(version, &[5, 31, 4, 6, 4, 6, 3, 6, 6]).unwrap(),
            ")aAaA"
        );
        assert_eq!(
            text(version, &[5, 6, 4, 27, 31, 2, 2, 3, 6]).unwrap(),
            "ä)A"
        );
    }
    assert_eq!(text(1, &[1, 3, 7, 3, 27, 6]).unwrap(), "\n0<a");
    assert_eq!(text(1, &[2, 0, 3, 0]).unwrap(), "  ");
    assert_eq!(text(2, &[1, 0, 3, 7, 3, 27, 2, 0]).unwrap(), "abc\n\\ ");
    assert_eq!(text(2, &[1, 1]).unwrap(), "abcabc");
    assert_eq!(wrong(2, &[1, 31]), (ErrorKind::End, 0x1fffe));
}

#[test]
fn each_abbreviation_is_listed() {
    for version in 2..=8 {
        let mut s = story(version, &[0xba]);
        planted(&mut s);
        let story = Story::new(s).unwrap();
        let info = Info::new(&story).unwrap();
        let count = usize::from(zmachine::version(version).unwrap().abbreviations);
        assert_eq!(info.abbreviations.len(), count, "version {version}");
        let texts: Vec<_> = info.abbreviations.iter().map(|t| t.as_deref()).collect();
        let known = [Some("abc"), Some("abcabc"), Some("abcabc"), None, None];
        assert_eq!(texts[..5], known);
        assert!(texts[5..count - 1].iter().all(|&text| text == Some("")));
        assert_eq!(texts[count - 1], None);
        let errors = info.errors.iter().filter(|e| e.part == "abbreviations");
        let errors: Vec<_> = errors.map(|e| (e.part, e.error.kind)).collect();
        let wrong = [ErrorKind::Abbreviation, ErrorKind::Text, ErrorKind::End];
        assert_eq!(errors, wrong.map(|kind| ("abbreviations", kind)));
        let mut listing = Vec::new();
        info.listing(&mut listing).unwrap();
        let listing = String::from_utf8(listing).unwrap();
        assert!(listing.contains("abbreviation 2 \"abcabc\"\nabbreviation 5 \"\"\n"));
        assert!(listing.contains("error in abbreviations: address 18c: an abbreviation contains"));
    }
    let none = Info::new(&Story::new(story(1, &[0xba])).unwrap()).unwrap();
    assert!(none.abbreviations.is_empty() && none.errors.is_empty());
}

#[test]
fn text_that_cannot_be_read_keeps_its_words() {
    // print abbreviation 1; print "abc" and abbreviation 3; print_paddr abbreviation 0; quit
    let code = [
        0xb2, 0x84, 0x25, 0xb2, 0x18, 0xe8, 0x84, 0x65, 0x8d, 0, 0xc0, 0xba,
    ];
    let mut s = story(3, &code);
    planted(&mut s);
    let story = Story::new(s).unwrap();
    assert_eq!(story.words(0x184).unwrap(), [0x0401, 0x80a5]);
    assert_eq!(story.words(0x7fe).unwrap_err().kind, ErrorKind::End);
    let found = disassemble(&story, &[], false);
    let lines = &found.routines[0].code;
    let read = |n: usize| (lines[n].text.as_deref(), lines[n].words.as_deref());
    assert_eq!(read(0), (Some("abcabc"), Some(&[0x8425][..])));
    assert_eq!(read(1), (None, Some(&[0x18e8, 0x8465][..])));
    assert_eq!(read(2), (Some("abc"), Some(&[0x98e8][..])));
    assert_eq!(read(3), (None, None));
    let errors: Vec<_> = found.errors.iter().map(|e| (e.pc, e.error.kind)).collect();
    assert_eq!(errors, [(CODE as u32 + 3, ErrorKind::Abbreviation)]);
}

/// A version has the fields of the header that S 11.1 gives it, and what is there before is no
/// field.
#[test]
fn header_fields_that_a_version_lacks() {
    let sized = |version| {
        let mut s = story(version, &[0xba]);
        s[0x1a..0x1e].copy_from_slice(&[0x7f, 0xff, 0x12, 0x34]);
        Story::new(s)
    };
    for version in 1..=2 {
        let story = sized(version).unwrap();
        assert_eq!(story.layout().length, 0x800);
        assert_eq!(Info::new(&story).unwrap().checksum.header, 0);
        let table = if version == 1 { 0 } else { 0xc0 };
        assert_eq!(story.layout().abbreviations, table);
    }
    assert_eq!(sized(3).err().map(|e| e.kind), Some(ErrorKind::Length));
}

#[test]
fn custom_alphabet() {
    let mut s = story(5, &[0x18, 0xc5, 0x94, 0xa5]);
    s[0x34..0x36].copy_from_slice(&[0x07, 0x00]);
    for (i, byte) in s[0x700..0x700 + 78].iter_mut().enumerate() {
        *byte = b'!' + i as u8;
    }
    assert_eq!(Story::new(s).unwrap().text(CODE as u32).unwrap().0, "!!");
}

#[test]
fn stories_that_cannot_be_opened() {
    assert!(Story::new(vec![]).is_err());
    assert!(Story::new(vec![3; 10]).is_err());
    for version in [0, 9, 255] {
        assert!(Story::new(story(version, &[])).is_err());
    }
    let mut long = story(5, &[]);
    long[0x1a..0x1c].copy_from_slice(&[0x02, 0x01]);
    assert!(Story::new(long).is_err());
    let mut padded = story(5, &[]);
    padded[0x1a..0x1c].copy_from_slice(&[0x01, 0xff]);
    assert_eq!(Story::new(padded).unwrap().layout().length, 0x7fc);
}

/// The code at the initial PC is a routine if the byte before it is a header that something names.
#[test]
fn a_main_routine_that_is_named_has_an_address() {
    let main = CODE as u32;
    for version in [3, 4, 5, 7, 8] {
        let scale = [2, 4, 4, 4, 4, 8][usize::from(version) - 3];
        let packed = ((CODE / scale) as u16).to_be_bytes();
        // The routine has `rtrue`, or pushes the packed address first.
        let push = [0xe8, 0x3f, packed[0], packed[1], 0xb0];
        let address = |header: u8, data: [u8; 2], code: &[u8]| {
            let mut bytes = story(version, &[&[header], code].concat());
            bytes[6..8].copy_from_slice(&(CODE as u16 + 1).to_be_bytes());
            bytes[0x140..0x142].copy_from_slice(&data);
            let story = Story::new(bytes).unwrap();
            let found = disassemble(&story, &[], false);
            let [routine] = &found.routines[..] else {
                panic!("version {version}: {:?}", found.routines)
            };
            assert_eq!((routine.entry, routine.basis), (main + 1, Basis::Decoded));
            let Audit { spans, .. } = audit(&story);
            let start = spans.iter().find(|s| s.kind == Kind::Routine);
            assert_eq!(start.unwrap().address, routine.address.unwrap_or(main + 1));
            routine.address
        };
        assert_eq!(address(0, [0, 0], &[0xb0]), None);
        assert_eq!(address(0, packed, &[0xb0]), Some(main));
        assert_eq!(address(0, [0, 0], &push), Some(main));
        assert_eq!(address(1, packed, &[0xb0]), None);
    }
}

#[test]
fn a_later_call_recovers_an_entry_hidden_in_initial_locals() {
    let headers = |op| {
        let code = [
            0xb0, 0, 2, 0, 0, op, 0xb4, 0xb0, 0, 0xe0, 0x3f, 1, 2, 0, 0xb0,
        ];
        let story = Story::new(story(3, &code)).unwrap();
        let found = disassemble(&story, &[], true);
        found
            .routines
            .iter()
            .filter_map(|r| r.address.map(|a| (a, r.entry)))
            .collect::<Vec<_>>()
    };
    assert_eq!(headers(0xb4), [(516, 517), (520, 521)]);
    assert_eq!(headers(0xb0), [(514, 519), (520, 521)]);
}

#[test]
fn sweep_checks_local_operands_against_the_header() {
    let candidate = |locals| {
        let bytes = story(5, &[0xba, 0, 0, 0, locals, 0x7c, 1, 44]);
        let story = Story::new(bytes).unwrap();
        disassemble(&story, &[], true)
            .routines
            .iter()
            .any(|r| r.address == Some(516))
    };
    assert!(!candidate(0));
    assert!(candidate(1));
}

#[test]
fn recovery_follows_legacy_status_instructions_in_later_stories() {
    let story = Story::new(story(5, &[0xbc, 0xba])).unwrap();
    assert!(story.decode(CODE as u32).is_err());
    let found = disassemble(&story, &[], false);
    let body = &found.routines[0].code;
    assert_eq!(body[0].insn.op, dezorkify::Op::Nop);
    assert_eq!(body[1].insn.op, dezorkify::Op::Quit);
}
