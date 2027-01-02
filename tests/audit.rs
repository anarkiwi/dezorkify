//! Texts that look like routines, and the audit of all bytes.
#[path = "common/play.rs"]
mod play;
use dezorkify::{
    Audit, Clash, Conflict, Disassembly, Ground, Kind, Line, Routine, Story, audit, disassemble,
};
use serde_json::Value;
use std::process::{Command, Output};

const VERSIONS: std::ops::RangeInclusive<u8> = 3..=8;

/// A compiled program that tests damage.
struct Planted {
    bytes: Vec<u8>,
    story: Story,
    found: Disassembly,
}

impl Planted {
    fn new(bytes: Vec<u8>) -> Planted {
        let story = Story::new(bytes.clone()).unwrap();
        let found = disassemble(&story, &[], true);
        Planted {
            bytes,
            story,
            found,
        }
    }

    fn text(version: u8) -> Planted {
        Planted::new(play::compile("text", version))
    }

    fn lines(&self) -> impl Iterator<Item = (&Routine, &Line)> {
        let routines = self.found.routines.iter();
        routines.flat_map(|r| r.code.iter().map(move |line| (r, line)))
    }

    /// The routine that prints a text and the instruction that does.
    fn printer(&self, text: &str) -> (u32, u32) {
        let mut lines = self.lines();
        let found = lines.find(|(_, l)| l.text.as_deref() == Some(text));
        let (routine, line) = found.unwrap();
        (routine.address.unwrap(), line.insn.pc)
    }

    /// The address of the text that an instruction prints.
    fn printed(&self, pc: u32) -> u32 {
        let insn = self.story.decode(pc).unwrap();
        insn.string_address(self.story.layout()).unwrap()
    }

    /// The program with other bytes from an address.
    fn with(&self, at: u32, bytes: &[u8]) -> Planted {
        let mut changed = self.bytes.clone();
        changed[at as usize..][..bytes.len()].copy_from_slice(bytes);
        Planted::new(changed)
    }

    /// The program with another first operand of an instruction in the short form.
    fn prints(&self, pc: u32, packed: u16) -> Planted {
        self.with(pc + 1, &packed.to_be_bytes())
    }

    /// The packed address of a string.
    fn string(&self, address: u32) -> u16 {
        let layout = self.story.layout();
        let mut packed = 1..=u16::MAX;
        packed.find(|&n| layout.string(n) == address).unwrap()
    }

    fn lists(&self, address: u32) -> bool {
        self.found
            .routines
            .iter()
            .any(|r| r.address == Some(address))
    }

    fn audit(&self) -> Audit {
        checked(&self.story)
    }
}

/// The audit of a story, in which the kinds are those of all bytes.
fn checked(story: &Story) -> Audit {
    let found = audit(story);
    let mut end = 0;
    for span in &found.spans {
        assert!(span.address == end && span.length > 0, "{span:?}");
        end += span.length;
    }
    assert_eq!(end, story.layout().length);
    assert_eq!(found.bytes.values().sum::<u32>(), end);
    for (&kind, &count) in &found.bytes {
        let spans = found.spans.iter().filter(|s| s.kind == kind);
        assert_eq!(spans.map(|s| s.length).sum::<u32>(), count, "{kind:?}");
    }
    found
}

fn kind(found: &Audit, address: u32) -> Kind {
    let place = found.spans.partition_point(|s| s.address <= address);
    found.spans[place - 1].kind
}

fn only(found: &Audit) -> &Conflict {
    assert_eq!(found.conflicts.len(), 1, "{:x?}", found.conflicts);
    &found.conflicts[0]
}

#[test]
fn clean_programs_have_no_conflict() {
    for version in VERSIONS {
        // Two of the programs need version 5.
        let names = ["all", "text", "play", "keys"];
        for name in &names[..if version < 5 { 2 } else { 4 }] {
            let Planted { story, .. } = Planted::new(play::compile(name, version));
            let found = checked(&story);
            assert_eq!(found.conflicts, [], "{name} {version}");
            assert_eq!(found.bytes[&Kind::Header], 64);
            let layout = story.layout();
            for table in [layout.globals, layout.objects, layout.dictionary] {
                assert_eq!(kind(&found, table), Kind::Table);
            }
            for routine in disassemble(&story, &[], true).routines {
                for line in &routine.code {
                    assert_eq!(kind(&found, line.insn.pc), Kind::Routine);
                }
            }
        }
    }
}

/// Reached code prints the first text, and a routine that data names prints the last.
#[test]
fn printed_texts_are_not_routines() {
    for version in VERSIONS {
        let story = Planted::text(version);
        for text in [" 8 lamps are here.", " 8 bats are here."] {
            let address = story.printed(story.printer(text).1);
            assert_eq!(story.bytes[address as usize..][..2], [0x00, 0xb0]);
            assert!(!story.lists(address), "version {version}: {text}");
            assert_eq!(kind(&story.audit(), address), Kind::Text);
        }
        let entries = [
            "Nothing special.",
            "Nobody reads this.",
            " 8 bats are here.",
        ];
        for text in entries {
            assert!(story.lists(story.printer(text).0), "version {version}");
        }
    }
}

#[test]
fn what_nothing_used_names_is_stranded() {
    for version in VERSIONS {
        let story = Planted::text(version);
        let (routine, pc) = story.printer("Nobody reads this.");
        let (named, _) = story.printer(" 8 bats are here.");
        let found = story.audit();
        let stranded: Vec<_> = found.stranded_routines.iter().map(|f| f.address).collect();
        assert!(stranded.contains(&routine) && !stranded.contains(&named));
        let [text] = found.stranded_texts[..] else {
            panic!("version {version}: {:x?}", found.stranded_texts)
        };
        assert_eq!(text.address, story.printed(pc));
        assert_eq!((text.names.prints, text.names.data), (1, 0));
    }
}

/// Data names a routine at the text that a named routine prints.
#[test]
fn a_print_outranks_a_word_of_data() {
    for version in VERSIONS.filter(|v| ![6, 7].contains(v)) {
        let story = Planted::text(version);
        let text = story.printed(story.printer(" 8 bats are here.").1);
        let globals = story.story.layout().globals;
        let story = story.with(globals + 200, &story.string(text).to_be_bytes());
        assert!(!story.lists(text), "version {version}");
        let found = story.audit();
        assert_eq!(found.conflicts, [], "version {version}");
        assert_eq!(kind(&found, text), Kind::Text);
    }
}

/// A program whose one text that nothing prints has other bytes, and the address of that text.
fn between(version: u8, change: impl Fn(&mut [u8])) -> (Planted, u32) {
    let story = Planted::text(version);
    let (_, pc) = story.printer("Nobody reads this.");
    let (_, other) = story.printer(" 8 bats are here.");
    let at = story.printed(pc);
    let story = story.prints(pc, story.string(story.printed(other)));
    let end = story.story.text(at).unwrap().1;
    let mut text = story.bytes[at as usize..end as usize].to_vec();
    assert_eq!(text.len(), 14);
    // A routine without locals, and `rtrue`.
    text[..2].copy_from_slice(&[0x00, 0xb0]);
    change(&mut text);
    (story.with(at, &text), at)
}

/// Bytes between two texts are text if a chain of texts fills them and routines do not.
#[test]
fn what_is_between_texts_is_no_routine() {
    for version in VERSIONS.filter(|v| ![6, 7].contains(v)) {
        let (story, at) = between(version, |_| ());
        assert!(!story.lists(at), "version {version}");
        let found = story.audit();
        assert_eq!(kind(&found, at), Kind::Text);
        assert_eq!(found.stranded_texts[0].address, at);
        // The text has no end, or a character that is not defined.
        let (story, at) = between(version, |text| text[12] &= 0x7f);
        assert!(story.lists(at), "version {version}");
        let (story, at) = between(version, |text| {
            text[2..6].copy_from_slice(&[0x14, 0xc0, 0x04, 0xa5]);
        });
        assert!(story.lists(at), "version {version}");
        // add 32 6 -> sp, twice; inc g00; nop; ret 6
        let code = [0, 0x14, 32, 6, 0, 0x14, 32, 6, 0, 0x95, 16, 0xb4, 0x9b, 6];
        let (story, at) = between(version, |text| text.copy_from_slice(&code));
        assert!(story.lists(at), "version {version}");
        assert_eq!(story.story.text(at).unwrap().1, at + 14);
    }
}

/// Code calls what could be a text. Only that of a routine that something names counts.
#[test]
fn a_call_outranks_a_chain_of_texts() {
    for version in VERSIONS.filter(|v| ![6, 7].contains(v)) {
        let (story, at) = between(version, |_| ());
        let printers = story.lines();
        let printers = printers.filter(|(_, l)| l.text.as_deref() == Some(" 8 bats are here."));
        let [stranded, named] = printers.map(|(_, l)| l.insn.next).collect::<Vec<_>>()[..] else {
            panic!("version {version}")
        };
        let opcode: &[u8] = if version == 3 { &[0xe0, 0x3f] } else { &[0x88] };
        let packed = story.string(at).to_be_bytes();
        let call = [opcode, &packed, &[0, 0xb8]].concat();
        assert!(story.with(named, &call).lists(at), "version {version}");
        assert!(!story.with(stranded, &call).lists(at), "version {version}");
    }
}

/// Reached code jumps between two texts, where a routine could be as well.
#[test]
fn code_between_texts_stays() {
    for version in VERSIONS.filter(|v| ![6, 7].contains(v)) {
        // `rtrue` is after the routine.
        let (story, at) = between(version, |text| text[9] = 0xb0);
        assert!(!story.lists(at), "version {version}");
        let (_, print) = story.printer("Nothing special.");
        let next = story.story.decode(print).unwrap().next;
        let offset = (at + 9 - (next + 3) + 2) as u16;
        let story = story.with(next, &[&[0x8c][..], &offset.to_be_bytes()].concat());
        assert!(story.lines().any(|(_, line)| line.insn.pc == at + 9));
        assert!(story.lists(at), "version {version}");
        assert_eq!(kind(&story.audit(), at + 9), Kind::Routine);
    }
}

/// The named routine with a push or a call of the text that it prints in place of what follows the
/// print, and the addresses of the print, of the text and of the new instruction.
fn naming(version: u8, opcode: &[u8], rest: &[u8]) -> (Planted, u32, u32, u32) {
    let story = Planted::text(version);
    let (_, print) = story.printer(" 8 bats are here.");
    let text = story.printed(print);
    let next = story.story.decode(print).unwrap().next;
    let packed = story.string(text).to_be_bytes();
    let story = story.with(next, &[opcode, &packed, rest].concat());
    (story, print, text, next)
}

/// A constant that is neither called nor printed can be a number.
#[test]
fn a_print_outranks_another_constant() {
    for version in VERSIONS.filter(|v| ![6, 7].contains(v)) {
        let (story, _, text, next) = naming(version, &[0xe8, 0x3f], &[0xb8]);
        assert_eq!(story.story.decode(next).unwrap().op.name(), "push");
        assert!(!story.lists(text), "version {version}");
        let found = story.audit();
        assert_eq!(found.conflicts, [], "version {version}");
        assert_eq!(kind(&found, text), Kind::Text);
    }
}

/// The bytes are both a routine and a text. The routine is listed and the print is a hint.
#[test]
fn a_call_outranks_a_print() {
    for version in VERSIONS.filter(|v| ![6, 7].contains(v)) {
        let opcode: &[u8] = if version == 3 { &[0xe0, 0x3f] } else { &[0x88] };
        let (story, print, text, next) = naming(version, opcode, &[0, 0xb8]);
        assert!(story.lists(text), "version {version}");
        assert!(story.found.xrefs.routines[&text].contains(&next));
        let found = story.audit();
        let conflict = only(&found);
        assert_eq!(
            (conflict.conflict, conflict.at.address),
            (Clash::Overlap, text)
        );
        assert_eq!(
            (conflict.ground, &conflict.claims[..]),
            (Ground::Named, &[print][..])
        );
        assert!(!conflict.is_error());
        assert_eq!(kind(&found, text), Kind::Routine);
    }
}

/// A stranded routine that prints the bytes of a named or a reached one does not displace it.
#[test]
fn stronger_grounds_stay() {
    for version in VERSIONS.filter(|v| ![6, 7].contains(v)) {
        let story = Planted::text(version);
        let (_, pc) = story.printer("Nobody reads this.");
        for text in [" 8 bats are here.", "Nothing special."] {
            let (routine, _) = story.printer(text);
            let story = story.prints(pc, story.string(routine));
            assert!(story.lists(routine), "version {version}: {text}");
            let found = story.audit();
            let conflict = only(&found);
            assert_eq!(
                (conflict.conflict, conflict.at.address),
                (Clash::Overlap, routine)
            );
            assert_eq!(
                (conflict.ground, &conflict.claims[..]),
                (Ground::Stranded, &[pc][..])
            );
            assert_eq!(kind(&found, routine), Kind::Routine);
        }
    }
}

/// Of routines that print each other none is listed.
#[test]
fn claims_that_refute_each_other() {
    let story = Planted::text(5);
    let (routine, pc) = story.printer("Nobody reads this.");
    let story = story.prints(pc, story.string(routine));
    assert!(!story.lists(routine));
    let found = story.audit();
    assert_eq!(only(&found).at.address, routine);
}

#[test]
fn calls_to_what_is_no_routine() {
    let story = Planted::text(5);
    let (called, _) = story.printer("Nothing special.");
    let (_, line) = story.lines().find(|(_, l)| l.call == Some(called)).unwrap();
    let pc = line.insn.pc;
    let story = story.with(pc + 2, &[0xff, 0xf0]);
    let found = story.audit();
    let conflict = only(&found);
    assert_eq!(
        (conflict.conflict, conflict.ground),
        (Clash::Call, Ground::Reached)
    );
    assert_eq!(
        (conflict.at.address, &conflict.claims[..]),
        (0xfff0 * 4, &[pc][..])
    );
}

#[test]
fn prints_of_what_is_no_text() {
    let story = Planted::text(5);
    let (_, pc) = story.printer("Nothing special.");
    let found = story.prints(pc, 0xfff0).audit();
    let conflict = only(&found);
    assert_eq!(
        (conflict.conflict, conflict.ground),
        (Clash::Print, Ground::Reached)
    );
    assert_eq!(
        (conflict.at.address, &conflict.claims[..]),
        (0xfff0 * 4, &[pc][..])
    );
}

/// Code that is reached stays listed when other reached code prints it.
#[test]
fn reached_code_that_reached_code_prints() {
    let story = Planted::text(5);
    let (routine, pc) = story.printer("Nothing special.");
    let story = story.prints(pc, story.string(routine));
    assert!(story.lists(routine));
    let found = story.audit();
    let conflict = only(&found);
    assert_eq!(
        (conflict.conflict, conflict.ground),
        (Clash::Overlap, Ground::Reached)
    );
}

/// The constant 176 of `store` is the opcode of `rtrue`.
#[test]
fn jumps_into_an_instruction() {
    let story = Planted::text(5);
    let (_, line) = story
        .lines()
        .find(|(_, l)| l.insn.op.name() == "jz")
        .unwrap();
    let insn = line.insn;
    let branch = insn.next - 1;
    let offset = story.bytes[branch as usize];
    let found = story.with(branch, &[offset + 2]).audit();
    let conflict = only(&found);
    assert_eq!(
        (conflict.conflict, conflict.ground),
        (Clash::Jump, Ground::Reached)
    );
    let target = *line.successors.last().unwrap();
    assert_eq!((conflict.at.address, conflict.at.length), (target + 2, 1));
    assert_eq!(conflict.claims, [insn.pc]);
}

/// The header says that reached code is a dictionary, which has no separators and no words when it
/// starts with the bytes of a routine without locals and `add local0 #00`.
#[test]
fn code_that_meets_a_table() {
    let story = Planted::text(5);
    let (routine, _) = story.printer("Nothing special.");
    let story = story.with(routine, &[0, 0x54, 0x00, 0x00, 0x00, 0xb0]);
    let found = story.with(8, &(routine as u16).to_be_bytes()).audit();
    let conflict = only(&found);
    assert_eq!(
        (conflict.conflict, conflict.at.address),
        (Clash::Overlap, routine)
    );
    assert_eq!(
        (conflict.ground, kind(&found, routine)),
        (Ground::Reached, Kind::Routine)
    );
}

/// Bytes after the last text are unexplained, and zeros are padding.
#[test]
fn what_follows_the_texts() {
    let Planted {
        mut bytes, story, ..
    } = Planted::text(5);
    bytes.truncate(story.layout().length as usize);
    bytes.resize(bytes.len().next_multiple_of(4), 0);
    let end = bytes.len() as u32;
    bytes.extend([0x94, 0xa5, 0x94, 0xa5]);
    bytes.extend([0; 12]);
    let length = (bytes.len() / 4) as u16;
    bytes[0x1a..0x1c].copy_from_slice(&length.to_be_bytes());
    let found = Planted::new(bytes).audit();
    let [rest] = found.unexplained[..] else {
        panic!("{:x?}", found.unexplained)
    };
    assert_eq!((rest.address, rest.length), (end, 4));
    assert_eq!(kind(&found, end + 4), Kind::Padding);
}

fn run(bytes: &[u8], options: &[&str]) -> Output {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("story");
    std::fs::write(&path, bytes).unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_dezorkify"));
    command.arg("audit").arg(path).args(options);
    command.output().unwrap()
}

#[test]
fn command_line() {
    let story = Planted::text(5);
    let clean = run(&story.bytes, &[]);
    assert_eq!(clean.status.code(), Some(0));
    let text = String::from_utf8(clean.stdout).unwrap();
    assert!(text.contains("      64 header\n") && text.contains("stranded text "));
    assert!(!text.contains("conflict") && !text.contains("Nobody"));
    let (_, pc) = story.printer("Nothing special.");
    let planted = story.prints(pc, 0xfff0);
    let bad = run(&planted.bytes, &[]);
    assert_eq!((bad.status.code(), bad.stderr.len()), (Some(1), 0));
    let line = format!(
        "conflict print 3ffc0 length 0 named by 0 calls 1 prints 0 constants 0 words by reached code at {pc:05x}\n"
    );
    assert!(String::from_utf8(bad.stdout).unwrap().contains(&line));
    let (_, stranded) = story.printer("Nobody reads this.");
    let hint = run(&story.prints(stranded, 0xfff0).bytes, &[]);
    assert_eq!(hint.status.code(), Some(0));
    let text = String::from_utf8(hint.stdout).unwrap();
    assert!(text.contains("hint print 3ffc0 ") && !text.contains("conflict"));
    let bad = run(&planted.bytes, &["--json"]);
    assert_eq!(bad.status.code(), Some(1));
    let report: Value = serde_json::from_slice(&bad.stdout).unwrap();
    assert_eq!(report["schema"], 2);
    assert_eq!(report["bytes"]["header"], 64);
    assert_eq!(report["spans"][0]["kind"], "header");
    let conflict = &report["conflicts"][0];
    assert_eq!(
        (&conflict["conflict"], &conflict["ground"]),
        (&"print".into(), &"reached".into())
    );
    assert_eq!(
        (&conflict["claims"][0], &conflict["names"]["prints"]),
        (&pc.into(), &1.into())
    );
}
