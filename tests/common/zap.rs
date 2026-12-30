//! Stories that go to ZAP and back through ZILF and ZAPF.
#![allow(dead_code)]
#[path = "../../src/cli/roundtrip/cache.rs"]
mod cache;
use dezorkify::{Config, Input, Machine, Op, Operand, Program, Routine, Stop, Story, Target};
use std::{
    collections::BTreeMap,
    path::Path,
    process::{Command, Output},
};

pub const LAMP: &str = include_str!("../fixtures/lamp.in");

/// Run a program of ZILF, which has to succeed.
pub fn tool(name: &str, arguments: &[&str], dir: &Path) -> String {
    let mut args = arguments.to_vec();
    let cache = if name == "zilf" && args.len() == 1 && std::fs::read_dir(dir).unwrap().count() == 1
    {
        args.push("--asm-options=-s,000000");
        cache::Entry::open(dir, &args, |_| true)
    } else {
        None
    };
    let log_path = dir.join("build.log");
    if let Some(c) = &cache
        && c.restore(dir).unwrap()
    {
        return std::fs::read_to_string(log_path).unwrap();
    }
    let run = Command::new(name)
        .args(args)
        .env("DOTNET_SYSTEM_GLOBALIZATION_INVARIANT", "1")
        .current_dir(dir)
        .output();
    let run = run.expect("ZILF is required");
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
    let log = text(&run.stdout) + &text(&run.stderr);
    assert!(run.status.success() && !log.contains("error"), "{log}");
    if let Some(c) = cache {
        std::fs::write(log_path, &log).unwrap();
        c.save(dir).unwrap();
    }
    log
}

/// Compile a game of `tests/fixtures`.
pub fn compile(name: &str) -> Vec<u8> {
    let source = format!("{name}.zil");
    let from = Path::new("tests/fixtures").join(&source);
    if let Some(root) = std::env::var_os("DEZORKIFY_ZIL_FIXTURES") {
        let root = Path::new(&root);
        if std::fs::read(root.join(&source)).ok() == Some(std::fs::read(&from).unwrap()) {
            return std::fs::read(root.join(format!("{name}.z3"))).unwrap();
        }
    }
    let dir = tempfile::tempdir().unwrap();
    std::fs::copy(from, dir.path().join(&source)).unwrap();
    tool("zilf", &[&source], dir.path());
    let assembly = format!("{name}.zap");
    if !dir.path().join(format!("{name}.z3")).exists() {
        tool(
            "zapf",
            &["-q", &assembly, &format!("{name}.z3")],
            dir.path(),
        );
    }
    std::fs::read(dir.path().join(format!("{name}.z3"))).unwrap()
}

/// The command `zap` for a story, with files by the names of their options.
pub fn command(story: &[u8], files: &[(&str, &[u8])], options: &[&str]) -> Output {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("story");
    std::fs::write(&path, story).unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_dezorkify"));
    command.arg("zap").arg(path).args(options);
    for (name, bytes) in files {
        let path = dir.path().join(name);
        std::fs::write(&path, bytes).unwrap();
        command.arg(format!("--{name}={}", path.display()));
    }
    command.output().unwrap()
}

pub fn assembly(story: &[u8], files: &[(&str, &[u8])], options: &[&str]) -> String {
    let run = command(story, files, options);
    let error = String::from_utf8_lossy(&run.stderr);
    assert!(run.status.success(), "{error}");
    String::from_utf8(run.stdout).unwrap()
}

/// What ZAPF makes of assembly, and where the names in it are.
pub struct Built {
    pub bytes: Vec<u8>,
    pub places: BTreeMap<String, u32>,
}

/// Assemble what the command wrote for a story.
pub fn build(story: &[u8], assembly: &str) -> Built {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.zap"), assembly).unwrap();
    let text = |at: usize, size: usize| {
        let bytes = story[at..at + size].iter().filter(|&&b| b != 0);
        bytes.map(|&b| char::from(b)).collect::<String>()
    };
    let (serial, creator) = (text(0x12, 6), text(0x38, 8));
    let mut arguments = vec!["-q", "-L", "-s", &serial];
    match creator.as_str() {
        "" => arguments.push("-N"),
        _ => arguments.extend(["-C", &creator]),
    }
    arguments.extend(["a.zap", "a.z3"]);
    let list = tool("zapf", &arguments, dir.path());
    let place = |line: &str| {
        let mut fields = line.split_whitespace();
        let (name, at) = (fields.next()?, fields.next()?.strip_prefix('$')?);
        Some((name.to_string(), u32::from_str_radix(at, 16).ok()?))
    };
    Built {
        bytes: std::fs::read(dir.path().join("a.z3")).unwrap(),
        places: list.lines().filter_map(place).collect(),
    }
}

/// The text of a session.
pub fn play(story: &[u8], lines: &str) -> String {
    let program = Program::new(Story::new(story.to_vec()).unwrap());
    let mut machine = Machine::new(program, Config::default());
    let mut stop = machine.run(&mut (), 1_000_000);
    for line in lines.lines() {
        assert!(matches!(stop, Stop::Line { .. }), "{stop:?}");
        machine.give(&Input::Line(line.into())).unwrap();
        stop = machine.run(&mut (), 1_000_000);
    }
    assert_eq!(stop, Stop::Quit);
    machine.take_output().text
}

/// The address in a name.
fn address(name: &str) -> u32 {
    u32::from_str_radix(&name[1..], 16).unwrap()
}

/// The routines that the assembly has as instructions, with the names of the others.
pub fn routines(assembly: &str) -> (Vec<u32>, Vec<u32>) {
    let mut lines = assembly.lines().filter(|line| !line.ends_with(':'));
    let (mut code, mut bytes) = (Vec::new(), Vec::new());
    while let Some(line) = lines.next() {
        if let Some(rest) = line.strip_prefix("\t.FUNCT ") {
            let name = rest.split(',').next().unwrap();
            let next = lines.clone().next().unwrap_or("");
            match next.starts_with("\t.") {
                true => bytes.push(address(name)),
                false => code.push(address(name)),
            }
        }
    }
    (code, bytes)
}

fn header(routine: &Routine) -> u32 {
    routine.address.unwrap_or(routine.entry - 1)
}

/// Compare each routine that is written as instructions with what ZAPF made of it. Returns the
/// number of instructions.
pub fn compare(story: &[u8], assembly: &str, built: &Built, roots: &[u32]) -> usize {
    let (old, new) = [story, &built.bytes]
        .map(|b| Story::new(b.to_vec()).unwrap())
        .into();
    let found = dezorkify::disassemble(&old, roots, true);
    let moved = |word: u16| {
        let at = old.layout().routine(word);
        let place = |letter| built.places.get(&format!("{letter}{at:x}"));
        place('R').or(place('S')).map(|at| (at / 2) as u16)
    };
    let mut count = 0;
    for start in routines(assembly).0 {
        let of = |r: &&Routine| header(r) == start;
        let routine = found.routines.iter().find(of).unwrap();
        let mut at = built.places[&format!("R{start:x}")];
        assert_eq!(built.bytes[at as usize], routine.locals.len() as u8);
        at += routine.entry - start;
        let mut places = BTreeMap::new();
        let mut both = Vec::new();
        for line in &routine.code {
            let insn = new.decode(at).unwrap();
            places.insert(line.insn.pc, at);
            at = insn.next;
            both.push((line.insn, insn));
        }
        for (a, b) in both {
            let what = format!("{:x}: {a:?} {b:?}", a.pc);
            assert_eq!((a.op, a.store), (b.op, b.store), "{what}");
            let text = |story: &Story, at: Option<u32>| at.map(|at| story.text(at).unwrap().0);
            assert_eq!(text(&old, a.text), text(&new, b.text), "{what}");
            let to = a.branch.map(|branch| match branch.to {
                Target::Address(to) => (branch.when, Target::Address(places[&to])),
                to => (branch.when, to),
            });
            assert_eq!(
                to,
                b.branch.map(|branch| (branch.when, branch.to)),
                "{what}"
            );
            assert_eq!(a.operands().len(), b.operands().len(), "{what}");
            for (n, (x, y)) in a.operands().iter().zip(b.operands()).enumerate() {
                let (Some(p), Some(q)) = (x.constant(), y.constant()) else {
                    assert_eq!(x, y, "{what}");
                    continue;
                };
                let is_direct = n == 0 && matches!(a.op, Op::Call | Op::PrintPaddr);
                match moved(p).filter(|_| matches!(x, Operand::Large(_))) {
                    _ if a.op == Op::Jump => {
                        let to = |i: &dezorkify::Insn| i.successors().next().unwrap();
                        assert_eq!(places[&to(&a)], to(&b), "{what}");
                    }
                    Some(to) if is_direct => assert_eq!(q, to, "{what}"),
                    to => assert!(p == q || to == Some(q), "{what}"),
                }
            }
            count += 1;
        }
    }
    count
}

/// Follow the assembly over the bytes of the story that it was written from: each name with an
/// address has to be there, and all has to end at the end of the story.
pub fn covers(story: &[u8], assembly: &str, roots: &[u32]) {
    let story = Story::new(story.to_vec()).unwrap();
    let found = dezorkify::disassemble(&story, roots, true);
    let code = found.routines.iter().flat_map(|r| &r.code);
    let ends: BTreeMap<u32, u32> = code.map(|l| (l.insn.pc, l.insn.next)).collect();
    let word = |at: u32| {
        let at = at as usize;
        u16::from_be_bytes([story.bytes()[at], story.bytes()[at + 1]])
    };
    let end = |at| story.text(at).unwrap().1;
    // Text refers to an abbreviation by its number, which ZAPF counts.
    let (mut at, mut short) = (64, 0);
    for line in assembly.lines() {
        let items = 1 + line.matches(',').count() as u32;
        let mut words = line.split_whitespace();
        let (first, second) = (words.next().unwrap_or(""), words.next().unwrap_or(""));
        let name = second.split([',', '=']).next().unwrap();
        if let Some(label) = line.strip_suffix(':').filter(|l| l.starts_with('X')) {
            assert_eq!(address(label), at);
        }
        let is_other = !line.starts_with('\t') || first.contains('=');
        at = match first {
            _ if is_other => at,
            ".NEW" | ".TIME" | ".END" => at,
            ".BYTE" => {
                let bytes = second.split(',').map(|n| n.parse::<u8>().unwrap());
                let from = at as usize;
                assert!(bytes.eq(story.bytes()[from..][..items as usize].iter().copied()));
                at + items
            }
            ".WORD" | ".GVAR" => at + 2,
            ".FSTR" => {
                assert_eq!(at, address(name));
                assert_eq!(
                    at,
                    2 * u32::from(word(story.layout().abbreviations + 2 * short))
                );
                short += 1;
                end(at)
            }
            ".GSTR" => {
                assert_eq!(at.next_multiple_of(2), address(name));
                end(address(name))
            }
            ".FUNCT" => {
                assert_eq!(at.next_multiple_of(2), address(name));
                address(name) + 1 + 2 * (items - 1)
            }
            _ => ends[&at],
        };
    }
    assert_eq!(at, story.layout().length);
}
