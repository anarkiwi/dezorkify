//! Instructions encoded by hand, and the opcodes of the Standard in every version.
use dezorkify::{Audit, Basis, Branch, Kind, Operand::*, Story, Target, audit, disassemble};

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
    let table = include_str!("opcodes.tsv");
    let rows: Vec<Vec<&str>> = table
        .lines()
        .skip(1)
        .map(|l| l.split('\t').collect())
        .collect();
    let number = |s: &str| s.parse::<u8>().unwrap();
    for version in 3..=8 {
        for kind in ["2OP", "1OP", "0OP", "VAR", "EXT"] {
            let count = match kind {
                "2OP" | "VAR" => 32,
                "EXT" => 255,
                _ => 16,
            };
            for n in 0..count {
                if (kind, n) == ("0OP", 14) || kind == "EXT" && version < 5 {
                    continue;
                }
                let mut code = match kind {
                    "2OP" => vec![n, 1, 2],
                    "1OP" => vec![0x90 | n, 1],
                    "0OP" => vec![0xb0 | n],
                    "VAR" if matches!(n, 12 | 26) => vec![0xe0 | n, 0x5f, 0xff, 1, 2],
                    "VAR" => vec![0xe0 | n, 0x5f, 1, 2],
                    _ => vec![0xbe, n, 0x5f, 1, 2],
                };
                let row = rows.iter().find(|r| {
                    r[0] == kind
                        && number(r[1]) == n
                        && (number(r[2])..=number(r[3])).contains(&version)
                });
                let what = format!("version {version} {kind}:{n}");
                let Some(row) = row else {
                    code.extend([0xff; 4]);
                    assert!(decode(version, &code).is_err(), "{what} does not exist");
                    continue;
                };
                let (stores, branches) = (row[5].contains('S'), row[5].contains('B'));
                code.extend(stores.then_some(0x11));
                code.extend(branches.then_some(0xc1));
                let text = row[5].contains('T').then_some((CODE + code.len()) as u32);
                if text.is_some() {
                    code.extend([0x94, 0xa5]);
                }
                let i = decode(version, &code).unwrap_or_else(|e| panic!("{what}: {e}"));
                assert_eq!(i.op.name(), row[4], "{what}");
                assert_eq!(i.store, stores.then_some(0x11), "{what}");
                let taken = Branch {
                    when: true,
                    to: Target::Return(true),
                };
                assert_eq!(i.branch, branches.then_some(taken), "{what}");
                assert_eq!(i.text, text, "{what}");
                assert_eq!(i.next as usize, CODE + code.len(), "{what}");
                let operands: &[_] = match kind {
                    "0OP" => &[],
                    "1OP" => &[Small(1)],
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

#[test]
fn text_constructions() {
    let text = |version, codes: &[u8]| {
        let mut codes = codes.to_vec();
        while !codes.len().is_multiple_of(3) {
            codes.push(5);
        }
        let last = codes.len() / 3 - 1;
        let words = codes.chunks(3).enumerate().flat_map(|(i, c)| {
            let word = u16::from(c[0]) << 10 | u16::from(c[1]) << 5 | u16::from(c[2]);
            (word | u16::from(i == last) << 15).to_be_bytes()
        });
        let code: Vec<u8> = words.collect();
        let mut s = story(version, &code);
        // Abbreviation 0 is at 0x180, and abbreviation 1 refers to abbreviation 0.
        s[0xc0..0xc4].copy_from_slice(&[0, 0xc0, 0, 0xc2]);
        s[0x180..0x182].copy_from_slice(&[0x98, 0xe8]);
        s[0x184..0x186].copy_from_slice(&[0x84, 0x05]);
        let (text, end) = Story::new(s)?.text(CODE as u32)?;
        assert_eq!(end as usize, CODE + code.len());
        Ok::<_, dezorkify::Error>(text)
    };
    for version in 3..=8 {
        assert_eq!(text(version, &[6, 4, 6, 6]).unwrap(), "aAa");
        assert_eq!(text(version, &[0, 5, 7, 5, 8, 5, 31]).unwrap(), " \n0)");
        assert_eq!(text(version, &[5, 6, 2, 0]).unwrap(), "@");
        assert_eq!(text(version, &[5, 6, 4, 27]).unwrap(), "ä");
        assert_eq!(text(version, &[5, 6, 2]).unwrap(), "");
        assert_eq!(text(version, &[1, 0, 6]).unwrap(), "abca");
        assert!(text(version, &[1, 1]).is_err());
    }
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
    for version in [0, 1, 2, 9, 255] {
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
