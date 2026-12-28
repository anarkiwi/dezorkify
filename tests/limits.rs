//! Input at the limits of the rules: malformed parts, shared paths and closed output.
use dezorkify::{Basis, Disassembly, ErrorKind, Info, Story, disassemble};
use std::{
    io::Read,
    process::{Command, Stdio},
};

/// A story with tables in dynamic memory, `size` bytes long, and code from 0x400.
fn story(version: u8, size: usize, parts: &[(usize, &[u8])]) -> Vec<u8> {
    let mut s = vec![0; size];
    s[0] = version;
    for (at, value) in [
        (0x04, 0x400u16),
        (0x06, 0x400),
        (0x08, 0x300),
        (0x0a, 0x40),
        (0x0c, 0x200),
        (0x0e, 0x300),
    ] {
        s[at..at + 2].copy_from_slice(&value.to_be_bytes());
    }
    s[0x400] = 0xba;
    for (at, bytes) in parts {
        s[*at..at + bytes.len()].copy_from_slice(bytes);
    }
    s
}

fn sweep(bytes: Vec<u8>) -> Disassembly {
    disassemble(&Story::new(bytes).unwrap(), &[], true)
}

/// The headers of the candidates.
fn candidates(found: &Disassembly) -> Vec<u32> {
    let routines = found.routines.iter();
    let candidates = routines.filter(|r| r.basis == Basis::Candidate);
    candidates.map(|r| r.address.unwrap()).collect()
}

#[test]
fn candidates_keep_the_rules() {
    let at = |code: &[u8]| candidates(&sweep(story(5, 0x500, &[(0x410, code)])));
    assert_eq!(at(&[0, 0xb0]), [0x410]);
    assert_eq!(at(&[15, 0xb0]), [0x410]);
    assert!(at(&[16, 0xb0]).is_empty(), "too many locals");
    assert!(at(&[0, 0xb4]).is_empty(), "runs into data");
    assert!(at(&[0, 0x8c, 0xff, 0xec]).is_empty(), "leaves the gap");
    // The branch leads to the operand of `ret`, which is `rtrue` there.
    assert!(at(&[0, 0x90, 1, 0xc3, 0x9b, 0xb0]).is_empty(), "overlap");
    assert_eq!(at(&[0, 0x90, 1, 0xc4, 0x9b, 0xb0, 0xb0]), [0x410]);
}

#[test]
fn candidates_bring_the_routines_that_they_call() {
    // The first calls 0x430 and has 0x420 between the two, which nothing calls.
    let parts: [(usize, &[u8]); 3] = [
        (0x410, &[0, 0x8f, 0x01, 0x0c, 0xb0]),
        (0x420, &[0, 0xb1]),
        (0x430, &[1, 0xab, 1]),
    ];
    let found = sweep(story(5, 0x500, &parts));
    assert_eq!(candidates(&found), [0x410, 0x420, 0x430]);
    assert_eq!(found.xrefs.routines[&0x430], [0x411]);
    assert_eq!(found.routines.last().unwrap().locals, [0]);
}

#[test]
fn a_called_candidate_owns_the_gap_under_its_jump() {
    let parts: [(usize, &[u8]); 2] = [
        (0x410, &[0, 0x8f, 0x01, 0x0c, 0xb0]),
        (0x430, &[0, 0x8c, 0, 6, 0, 0xb1, 0, 0, 0xb0]),
    ];
    let found = sweep(story(5, 0x500, &parts));
    assert_eq!(candidates(&found), [0x410, 0x430]);
    let code = &found.routines.last().unwrap().code;
    assert_eq!(code[0].successors, [0x438]);
    assert_eq!(code[1].insn.pc, 0x438);
}

/// Each operand 0 of the many `inc sp` is also a header, and the path that they share ends in an
/// instruction that overlaps another.
#[test]
fn a_shared_path_is_no_candidate() {
    let mut s = story(8, 0x7fff8, &[]);
    s[0x400] = 0xba;
    for pair in s[0x401..].as_chunks_mut().0 {
        *pair = [0x95, 0];
    }
    let end = s.len() - 5;
    s[end..].copy_from_slice(&[0x90, 1, 0xc3, 0x9b, 0xb0]);
    assert!(candidates(&sweep(s)).is_empty());
}

#[test]
fn initial_values_of_locals() {
    let s = story(3, 0x500, &[(0x410, &[2, 1, 2, 0, 9, 0xb0])]);
    let found = disassemble(&Story::new(s).unwrap(), &[0x410], false);
    assert_eq!(found.routines[1].locals, [0x102, 9]);
    assert_eq!(found.routines[1].entry, 0x415);
    assert_eq!(found.routines[1].basis, Basis::Decoded);
}

/// The initial values of the locals of a called routine lie beyond the end.
#[test]
fn a_story_that_ends_in_a_routine_header() {
    let call = [0xe0, 0x3f, 0x02, 0x7f, 0, 0xba];
    for size in 0x4ff..0x503 {
        let s = story(3, size, &[(0x400, &call), (0x4fe, &[2])]);
        let found = sweep(s);
        let errors: Vec<_> = found.errors.iter().map(|e| (e.pc, e.error.kind)).collect();
        assert_eq!(errors, [(0x4fe, ErrorKind::End)], "{size:x}");
    }
}

#[test]
fn paths_that_fail_are_listed() {
    // A call of a routine with 200 locals, a branch beyond the end, and an illegal opcode.
    let code = [0x8f, 0x01, 0x10, 0x90, 1, 0x1f, 0xff, 0];
    let s = story(5, 0x500, &[(0x400, &code), (0x440, &[200])]);
    let found = disassemble(&Story::new(s).unwrap(), &[0xffff_ffff], false);
    let errors: Vec<_> = found.errors.iter().map(|e| (e.pc, e.error.kind)).collect();
    let end = ErrorKind::End;
    assert_eq!(
        errors,
        [
            (0x407, ErrorKind::Opcode),
            (0x440, ErrorKind::Locals),
            (0x2404, end),
            (0xffff_ffff, end)
        ]
    );
}

#[test]
fn variables_and_strings_are_cross_referenced() {
    let code = [
        0x95, 0x10, // inc g00
        0x8d, 0x01, 0x20, // print_paddr 0x480
        0x87, 0x04, 0x84, // print_addr 0x484
        0x0d, 0x11, 0x01, // store g01 1
        0x54, 0x10, 0x01, 0x12, // add g00 1 -> g02
        0xac, 0x10, // jump g00
    ];
    let text = [0x98, 0xe8, 0, 0, 0x94, 0xa5];
    let found = sweep(story(5, 0x500, &[(0x400, &code), (0x480, &text)]));
    let uses = |v: u16| {
        let uses = &found.xrefs.globals[&v];
        (uses.read.clone(), uses.write.clone())
    };
    assert_eq!(uses(16), (vec![0x400, 0x40b, 0x40f], vec![0x400]));
    assert_eq!(uses(17), (vec![], vec![0x408]));
    assert_eq!(uses(18), (vec![], vec![0x40b]));
    assert_eq!(found.xrefs.strings[&0x480], [0x402]);
    assert_eq!(found.xrefs.strings[&0x484], [0x405]);
    assert_eq!(found.routines[0].code[1].text.as_deref(), Some("abc"));
    assert_eq!(found.unresolved[0].pc, 0x40f);
}

#[test]
fn object_tables() {
    // One entry after 63 defaults, whose table is at 0x100.
    let mut entry = [0; 14];
    entry[0] = 0x80;
    entry[12] = 1;
    let mut table = vec![0, 0x80 | 9, 0x80];
    table.extend([7; 64]);
    table.extend([0x48, 1, 2, 0x07, 3, 0x07, 4, 0]);
    let parts = [(0xbe, &entry[..]), (0x100, &table[..])];
    let story = Story::new(story(5, 0x500, &parts)).unwrap();
    let objects = story.objects().unwrap();
    assert_eq!(objects.len(), 1);
    assert_eq!(
        (objects[0].name.as_str(), &objects[0].attributes),
        ("", &vec![0])
    );
    let sizes: Vec<_> = objects[0]
        .properties
        .iter()
        .map(|p| (p.id, p.data.len()))
        .collect();
    assert_eq!(sizes, [(9, 64), (8, 2), (7, 1)]);
}

#[test]
fn dictionaries() {
    let read = |head: &[u8]| {
        let entry = [0x18, 0xe8, 0x14, 0xa5, 0x94, 0xa5, 1];
        let bytes = [head, &entry, &entry].concat();
        Story::new(story(5, 0x500, &[(0x300, &bytes)]))
            .unwrap()
            .dictionary()
    };
    let words = read(&[1, b',', 7, 0xff, 0xfe]).unwrap();
    assert_eq!(words.len(), 2);
    assert_eq!((words[1].text.as_str(), words[1].address), ("abc", 0x30c));
    assert_eq!(words[1].data, [1]);
    assert_eq!(read(&[0, 5, 0, 1]).unwrap_err().kind, ErrorKind::Entry);
    assert_eq!(read(&[0, 7, 0x7f, 0xff]).unwrap_err().kind, ErrorKind::End);
}

/// The size of a word is fixed, so it ends without a bit that says so.
#[test]
fn dictionary_words_without_an_end() {
    // abcdef and defabc, with data that would go on with the text.
    let entries = [[0x18, 0xe8, 0x25, 0x4b], [0x25, 0x4b, 0x18, 0xe8]];
    for (version, rest) in [(3, &[][..]), (5, &[0x14, 0xa5])] {
        let entry = |word: &[u8]| [word, rest, &[0x18, 0xe8]].concat();
        let size = entry(&entries[0]).len() as u8;
        let bytes = [
            &[0, size, 0, 2],
            &entry(&entries[0])[..],
            &entry(&entries[1]),
        ]
        .concat();
        let story = Story::new(story(version, 0x500, &[(0x300, &bytes)])).unwrap();
        let words = story.dictionary().unwrap();
        let texts: Vec<&str> = words.iter().map(|w| w.text.as_str()).collect();
        assert_eq!(texts, ["abcdef", "defabc"], "version {version}");
        assert!(words.iter().all(|w| w.data == [0x18, 0xe8]));
        assert!(Info::new(&story).unwrap().errors.is_empty());
    }
}

#[test]
fn embedded_tabs_in_early_text() {
    let text = [0x14, 0xc0, 0x24, 0xa6, 0x80, 0xa5];
    for version in [3, 4] {
        let story = Story::new(story(version, 0x500, &[(0x480, &text)])).unwrap();
        assert_eq!(story.text(0x480).unwrap(), ("\t\u{fffd}".into(), 0x486));
    }
}

#[test]
fn unicode_table_and_undefined_characters() {
    // ZSCII 155 is in the table, 156 is not, and 1 is not defined.
    let escape = |zscii: u16| {
        let word = |a: u16, b: u16, c: u16| a << 10 | b << 5 | c;
        [word(5, 6, zscii >> 5), word(zscii & 31, 5, 5)]
    };
    let mut text: Vec<u16> = [155, 156, 1, 0].into_iter().flat_map(escape).collect();
    *text.last_mut().unwrap() |= 0x8000;
    let text: Vec<u8> = text.into_iter().flat_map(u16::to_be_bytes).collect();
    let parts: [(usize, &[u8]); 4] = [
        (0x36, &[2, 0x80]),
        (0x280, &[0, 3, 0, 0, 0, 0, 2, 0x90]),
        (0x290, &[1, 0x04, 0x16]),
        (0x480, &text),
    ];
    let story = Story::new(story(5, 0x500, &parts)).unwrap();
    assert_eq!(story.text(0x480).unwrap().0, "Ж\u{fffd}\u{fffd}");
}

/// Abbreviations that each take half of the story cannot multiply its size.
#[test]
fn expanded_text_is_bounded() {
    let mut s = story(5, 0x20000, &[(0x18, &[2, 0]), (0x200, &[0x40, 0])]);
    s[0x8000..0x1fffe].fill(0x18);
    s[0x1fffe] = 0x80;
    for at in (0x500..0x7ffe).step_by(2) {
        s[at..at + 2].copy_from_slice(&[0x04, 0x06]);
    }
    s[0x7ffe] = 0x80;
    let error = Story::new(s).unwrap().text(0x500).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Text);
}

#[test]
fn parts_that_cannot_be_read_are_null() {
    let story = Story::new(story(5, 0x500, &[(0x08, &[0xff, 0xff])])).unwrap();
    let info = Info::new(&story).unwrap();
    assert!(info.dictionary.is_none() && info.objects.is_some());
    assert_eq!(info.errors[0].part, "dictionary");
    let mut listing = Vec::new();
    info.listing(&mut listing).unwrap();
    assert!(String::from_utf8(listing).unwrap().contains("ffff"));
}

#[test]
fn command_line_failures() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("big.z5");
    // Enough code to fill a pipe.
    let mut s = story(5, 0x30000, &[]);
    s[0x400..].fill(0xb4);
    *s.last_mut().unwrap() = 0xba;
    std::fs::write(&path, s).unwrap();
    let path = path.to_str().unwrap();
    let program = || Command::new(env!("CARGO_BIN_EXE_dezorkify"));
    for args in [
        &["disasm", "absent.z5"][..],
        &["disasm"],
        &["disasm", path, "--json", "--dot"],
        &["disasm", path, "--routine=xyz"],
    ] {
        let run = program().args(args).output().unwrap();
        assert_eq!(run.status.code(), Some(1), "{args:?}");
        assert!(run.stdout.is_empty());
        assert_eq!(String::from_utf8(run.stderr).unwrap().lines().count(), 1);
    }
    assert!(program().arg("--help").status().unwrap().success());
    for option in ["--json", "--dot", "--no-sweep"] {
        let mut run = program()
            .args(["disasm", path, option])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        run.stdout.take().unwrap().read_exact(&mut [0; 8]).unwrap();
        let run = run.wait_with_output().unwrap();
        assert!(run.status.success() && run.stderr.is_empty(), "{option}");
    }
}
