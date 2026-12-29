//! The plugin with the dialect, and the verifier on the p-code of stories, also with slots promoted.
//!
//! `mlir/build.sh` makes the plugin, whose path is in `Z_PLUGIN`. `mlir-opt` and `FileCheck` of the same
//! LLVM have to be on the path.
#[path = "common/exits.rs"]
mod exits;
#[path = "common/grammar.rs"]
mod grammar;
#[path = "common/make.rs"]
mod make;
#[path = "common/play.rs"]
mod play;
#[path = "mlir/recovery.rs"]
mod recovery;
#[path = "mlir/relocation.rs"]
mod relocation;
#[path = "mlir/roles.rs"]
mod roles;
#[path = "common/shadow.rs"]
mod shadow;
#[path = "common/zap.rs"]
mod zap;
use dezorkify::{Object, Story, disassemble, lift};
use indicatif::{ParallelProgressIterator, ProgressIterator};
use rayon::prelude::*;
use shadow::{
    Lost, Module, agree_with,
    facts::{ASSUMPTIONS, Fact, Facts, Key, Known, Needed, PROVEN},
};
use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    fs::File,
    io::Write,
    path::Path,
    process::{Command, Output, Stdio},
    time::Instant,
};

const PROMOTE: &str = "--pass-pipeline=builtin.module(func.func(mem2reg))";

fn mlir_opt() -> Command {
    let plugin = std::env::var("Z_PLUGIN").expect("Z_PLUGIN is the path of the plugin");
    let mut command = Command::new("mlir-opt");
    command.arg(format!("--load-dialect-plugin={plugin}"));
    command.arg(format!("--load-pass-plugin={plugin}"));
    command
}

/// The output of a command that has to succeed.
fn output(command: &mut Command) -> Vec<u8> {
    let Output {
        status,
        stdout,
        stderr,
    } = command.output().expect("mlir-opt is required");
    // The note after an error repeats the whole module.
    let error = String::from_utf8_lossy(&stderr);
    let error: String = error
        .lines()
        .take(3)
        .flat_map(|l| l.chars().take(300))
        .collect();
    assert!(status.success(), "{error}");
    stdout
}

/// Give the output of `mlir-opt` to `FileCheck` with the comments of the file that have a prefix.
fn check(file: &str, prefix: &str, options: &[&str]) {
    let found = output(mlir_opt().arg(file).args(options));
    let mut check = Command::new("FileCheck")
        .args([file, "--check-prefix", prefix])
        .stdin(Stdio::piped())
        .spawn()
        .expect("FileCheck is required");
    check.stdin.take().unwrap().write_all(&found).unwrap();
    assert!(check.wait().unwrap().success(), "{file}");
}

#[test]
fn dialect_refuses_what_has_no_meaning() {
    let options = ["--split-input-file", "--verify-diagnostics"];
    output(mlir_opt().arg("mlir/tests/invalid.mlir").args(options));
}

#[test]
fn dialect_has_effects_and_ranges() {
    check("mlir/tests/effects.mlir", "CHECK", &["--cse"]);
    let options = ["--int-range-optimizations"];
    check("mlir/tests/ranges.mlir", "CHECK", &options);
    check("mlir/tests/folds.mlir", "CHECK", &["--canonicalize"]);
}

/// Exact facts of small examples, with different assumptions and in either order of visits.
#[test]
fn analysis_finds_what_can_be() {
    let others = "assume=TABLES,BOUNDS,NAMED,INTERRUPT,REFERRED,FOUND";
    for (file, prefix, options) in [
        ("analysis", "CHECK", others),
        ("analysis", "PROVEN", "assume=FOUND"),
        ("analysis", "GLOBALS", "globals=true"),
        ("ends", "CHECK", ""),
        ("ends", "WITHOUT", others),
        ("basis", "CHECK", "basis=true"),
        ("recovery", "CHECK", ""),
    ] {
        for reverse in [false, true] {
            let options = format!("{options} reverse={reverse} closed=true");
            let passes = format!("--pass-pipeline=builtin.module(z-analyze{{{options}}})");
            let options = ["--split-input-file", &passes];
            check(&format!("mlir/tests/{file}.mlir"), prefix, &options);
        }
    }
}

/// Each operation with the resources that it reads and those that it writes, by their first letters.
/// An access by an address can be one to globals `G`, attributes `A`, links `L` and properties `P`.
const EFFECTS: [(&str, &str, &str); 44] = [
    ("%r = z.div %a, %a", "", ""),
    ("%r = z.rem %a, %a", "", ""),
    ("%r = z.lsh %a, %a", "", ""),
    ("%r = z.ash %a, %a", "", ""),
    ("%r = z.loadb %a[%a]", "AGLMP", ""),
    ("%r = z.loadw %a[%a]", "AGLMP", ""),
    ("z.storeb %a, %a[%a]", "", "AGLMP"),
    ("z.storew %a, %a[%a]", "", "AGLMP"),
    ("%r = z.scan %a, %a, %a, %a", "AGLMP", ""),
    ("z.copy %a, %a, %a", "AGLMP", "AGLMP"),
    ("%r = z.get 16", "G", ""),
    ("z.set 16, %a", "", "G"),
    ("z.push %a", "F", "F"),
    ("%r = z.pop", "F", "F"),
    ("%r = z.getvar %a", "FG", ""),
    ("z.setvar %a, %a", "", "FG"),
    ("%r = z.attr %a[%a]", "A", ""),
    ("z.setattr %a[%a], true", "A", "A"),
    ("%r = z.parent %a", "L", ""),
    ("%r = z.sibling %a", "L", ""),
    ("%r = z.child %a", "L", ""),
    ("z.insert %a, %a", "L", "L"),
    ("z.remove %a", "L", "L"),
    ("%r = z.prop %a[%a]", "P", ""),
    ("%r = z.propaddr %a[%a]", "P", ""),
    ("%r = z.propnext %a[%a]", "P", ""),
    ("%r = z.proplen %a", "AGLMP", ""),
    ("z.setprop %a[%a], %a", "P", "P"),
    ("%r = z.dispatch %a(%a) []", "AGILMOPR", "AGILMOPR"),
    ("%r = z.arguments", "F", ""),
    ("%r = z.catch", "F", ""),
    ("%r, %l = z.line %a, %a, %a, %s", "AGILMP", "AGILMOP"),
    ("%r, %l = z.key %a, %s", "I", "IO"),
    ("%r = z.random %a", "R", "R"),
    ("z.print char(%a)", "AGLMP", "AGLMOP"),
    ("z.sys \"erase_window\"(%a)", "O", "O"),
    ("z.sys \"show_status\"() reads", "AGLMOP", "O"),
    ("%r = z.sys \"get_cursor\"(%a) writes -> i16", "O", "AGLMOP"),
    (
        "%r = z.sys \"save\"() reads writes -> i16",
        "AGLMOP",
        "AGLMOP",
    ),
    ("z.throw %a, %a", "", ""),
    ("z.jump 100[%a]", "", ""),
    ("z.stop quit", "", ""),
    ("z.stop restart", "", ""),
    ("z.stop fault", "", ""),
];

#[test]
fn operations_have_the_effects_of_their_instructions() {
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let path = dir.path().join("effects.mlir");
    let functions = EFFECTS.map(|(text, ..)| {
        let ends = ["z.throw", "z.jump", "z.stop"].map(|end| text.starts_with(end));
        let end = if ends.contains(&true) { "" } else { "return" };
        move |n: usize| format!("func.func @f{n}(%a: i16, %s: i1) {{ {text}\n{end} }}\n")
    });
    let functions = functions.iter().zip(0..).map(|(function, n)| function(n));
    std::fs::write(&path, functions.collect::<String>()).unwrap();
    let mut command = mlir_opt();
    command.args(["--test-side-effects", "-o", "/dev/null"]);
    let found = command.arg(&path).output().unwrap();
    let remarks = String::from_utf8(found.stderr).unwrap();
    assert!(found.status.success(), "{remarks}");
    let mut effects: BTreeMap<(usize, &str), BTreeSet<&str>> = BTreeMap::new();
    for remark in remarks.lines() {
        let Some((place, what)) = remark.split_once(": remark: found an instance of '") else {
            continue;
        };
        let line = place.rsplit(':').nth(1).unwrap().parse().unwrap();
        let (kind, resource) = what.split_once("' on resource '").unwrap();
        effects
            .entry((line, kind))
            .or_default()
            .insert(&resource[..1]);
    }
    for (n, (text, reads, writes)) in EFFECTS.iter().enumerate() {
        let mut of = |kind| effects.remove(&(2 * n + 1, kind)).unwrap_or_default();
        let found = ["read", "write"].map(|kind| of(kind).into_iter().collect::<String>());
        assert_eq!(found, [*reads, *writes], "{text}");
    }
    assert!(effects.is_empty(), "{effects:?}");

    let table = std::fs::read_to_string("mlir/Z.td").unwrap();
    let definitions = table.split("\ndef ").skip(1);
    let definitions = definitions.filter(|d| !d.contains("I32EnumAttr<"));
    let names = definitions.filter_map(|d| {
        let (_, class) = d.split_once(':')?;
        let (class, rest) = class.split_once('<')?;
        let name = rest.trim_start().strip_prefix('"')?.split('"').next()?;
        (class.trim() != "Resource").then_some(name)
    });
    let names: BTreeSet<&str> = names.collect();
    let tested = EFFECTS.map(|(text, ..)| {
        let (_, name) = text.split_once("z.").unwrap();
        name.split([' ', '(']).next().unwrap()
    });
    assert_eq!(names, tested.into(), "an operation has no row");
}

/// Lift a story, and verify it as it is, as it is printed again, and without slots.
fn verify(name: &str, story: &Story, sweep: bool) {
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let path = |name: &str| dir.path().join(name);
    let (lifted, printed) = (path("lifted.mlir"), path("printed.mlir"));
    let found = disassemble(story, &[], sweep);
    lift(story, &found, &mut File::create(&lifted).unwrap()).unwrap();
    let again = |from: &Path| output(mlir_opt().arg(from));
    let text = again(&lifted);
    std::fs::write(&printed, &text).unwrap();
    assert!(
        again(&printed) == text,
        "{name} is not read as it is printed"
    );
    let promoted = output(mlir_opt().arg(PROMOTE).arg(&lifted));
    let slots = promoted.windows(7).any(|w| w == b"memref.");
    assert!(!slots, "{name} still has slots");
}

#[test]
fn fixtures_and_random_stories_pass() {
    for version in 3..=8 {
        for name in ["all", "play", "text"] {
            let story = Story::new(play::compile(name, version)).unwrap();
            verify(&format!("{name} {version}"), &story, true);
        }
        for seed in 0..4 {
            let story = Story::new(make::random_story(version, seed)).unwrap();
            verify(&format!("{seed} {version}"), &story, true);
        }
    }
}

#[test]
#[ignore = "needs fixturecache fetch tests/stories.toml"]
fn published_stories_pass() {
    let manifest = std::fs::read_to_string("tests/stories.toml").unwrap();
    let ids = manifest.lines();
    let ids = ids.filter_map(|l| l.strip_prefix("[fixtures.")?.strip_suffix(']'));
    for id in ids.collect::<Vec<_>>().into_iter().progress() {
        let bytes = std::fs::read(play::cached(id)).unwrap();
        verify(id, &Story::new(bytes).unwrap(), true);
    }
}

/// A counter in a global, a property or a table goes to a constant that is far away, after many
/// blocks that depend on it. These are visited before the next step.
#[test]
fn the_time_does_not_depend_on_how_far_a_story_counts() {
    for (get, set) in [
        ("z.get 20", "z.set 20, %b"),
        ("z.prop %one[%five]", "z.setprop %one[%five], %b"),
        ("z.loadw %table[%one]", "z.storew %b, %table[%one]"),
        ("z.loadw %table[%some]", "z.storew %b, %table[%some]"),
        ("z.loadw %data[%one]", "z.setprop %one[%five], %b"),
    ] {
        counts(get, set, false);
    }
}

/// Values in memory whose addresses are not known have tests that say nothing of the counter.
#[test]
fn the_time_does_not_depend_on_the_tests_of_other_values() {
    counts("z.loadw %place[%one]", "z.storew %b, %place[%one]", true);
}

fn counts(get: &str, set: &str, tests: bool) {
    let blocks = 1000;
    // Object 1 has 0 as property 5, a word.
    let mut bytes = [0; 140];
    (bytes[0], bytes[11], bytes[12]) = (3, 64, 1);
    (bytes[134], bytes[136]) = (135, 37);
    let mut text = format!(
        "module attributes {{z.entry = @f, z.version = 3 : i32,
        z.bytes = dense<{bytes:?}> : tensor<140xi8>}} {{
        func.func @f() -> i16 {{
        %one = arith.constant 1 : i16
        %five = arith.constant 5 : i16
        %last = arith.constant 30000 : i16
        %table = arith.constant 1000 : i16
        %data = arith.constant 135 : i16
        %place = arith.addi %table, %one : i16
        %some = z.random %five
        cf.br ^b0
        ",
    );
    for n in 0..blocks {
        text += &format!("^b{n}:\n%n{n} = {get}\n");
        if tests {
            text += &format!(
                "%k{n} = arith.constant {} : i16
                %v{n} = z.loadw %n{n}[%five]
                %t{n} = arith.cmpi eq, %v{n}, %k{n} : i16\n",
                20 * n
            );
        }
        text += &format!("cf.br ^b{}\n", n + 1);
    }
    text += &format!(
        "^b{blocks}:
        %a = {get}
        %b = arith.addi %a, %one : i16
        {set}
        %c = arith.cmpi eq, %b, %last : i16
        cf.cond_br %c, ^end, ^b0
        ^end:
        return %b : i16
        }}
        }}
        ",
    );
    is_quick(&text);
}

/// Each routine has a counter that goes up to another, which grows each time that it does.
#[test]
fn the_time_does_not_depend_on_counters_that_bound_each_other() {
    let bytes = [3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0];
    let mut text = format!(
        "module attributes {{z.entry = @f0, z.version = 3 : i32,
        z.bytes = dense<{bytes:?}> : tensor<14xi8>}} {{\n",
    );
    let routines = 60;
    for n in 0..routines {
        let (one, other) = (16 + 2 * n, 17 + 2 * n);
        let next = match n + 1 < routines {
            true => format!("%next = func.call @f{}() : () -> i16", n + 1),
            false => String::new(),
        };
        text += &format!(
            "func.func @f{n}() -> i16 {{
            %one = arith.constant 1 : i16
            %five = arith.constant 5 : i16
            {next}
            cf.br ^step
            ^step:
            %a = z.get {one}
            %b = arith.addi %a, %one : i16
            z.set {one}, %b
            %last = z.get {other}
            %c = arith.cmpi sgt, %b, %last : i16
            cf.cond_br %c, ^more, ^step
            ^more:
            %d = arith.addi %last, %one : i16
            z.set {other}, %d
            z.set {one}, %one
            %some = z.random %five
            %e = arith.cmpi eq, %some, %one : i16
            cf.cond_br %e, ^step, ^end
            ^end:
            return %b : i16
            }}\n",
        );
    }
    is_quick(&(text + "}\n"));
}

/// Analyze some p-code in less time than counting takes.
fn is_quick(text: &str) {
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let path = dir.path().join("far.mlir");
    std::fs::write(&path, text).unwrap();
    let start = Instant::now();
    let passes = "--pass-pipeline=builtin.module(z-analyze)";
    output(mlir_opt().arg(passes).arg(&path));
    assert!(start.elapsed().as_secs() < 20, "{:?}", start.elapsed());
}

/// The options for facts with nothing assumed of some instructions.
fn without(open: &BTreeSet<u32>) -> String {
    let open: Vec<String> = open.iter().map(u32::to_string).collect();
    match open.is_empty() {
        true => "globals=true".into(),
        false => format!("globals=true open={}", open.join(",")),
    }
}

/// Analyze p-code with some options. Returns the text if it is asked for, and the file of facts.
fn run(text: &str, options: &str, print: bool) -> (String, Vec<u8>) {
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let path = |name: &str| dir.path().join(name);
    let (lifted, facts) = (path("lifted.mlir"), path("facts.json"));
    std::fs::write(&lifted, text).unwrap();
    let mut command = mlir_opt();
    command.arg(format!(
        "--pass-pipeline=builtin.module(func.func(mem2reg),z-analyze{{facts={} {options}}})",
        facts.display()
    ));
    match print {
        true => command.args(["--mlir-print-debuginfo", "--mlir-print-local-scope"]),
        false => command.args(["-o", "/dev/null"]),
    };
    let printed = String::from_utf8(output(command.arg(&lifted))).unwrap();
    (printed, std::fs::read(facts).unwrap())
}

fn analyze(story: &Story, text: &str, options: &str) -> Facts {
    Facts::read(&run(text, options, false).1, story)
}

/// Analyze p-code, and look whether the file has the same facts as the text. Also returns the
/// operations that no run comes to because of one before them.
fn analyze_twice(name: &str, story: &Story, text: &str, options: &str) -> (Facts, HashSet<Key>) {
    let (printed, file) = run(text, options, true);
    let (expected, after) = Facts::read_text(&printed);
    let facts = Facts::read(&file, story);
    assert!(facts.all.keys().eq(expected.all.keys()), "{name}");
    for ((key, fact), expected) in facts.all.iter().zip(expected.all.values()) {
        assert_eq!(fact, expected, "{name}: {key:x?}");
    }
    assert_eq!(facts.assumes, expected.assumes, "{name}");
    assert_eq!(facts.without, expected.without, "{name}");
    (facts, after)
}

/// The routine, the instruction and the place there of each operation follow from the lift alone.
/// `attach` takes the facts by these, and refuses others and any that are left.
#[test]
fn operations_are_named_by_the_lift() {
    let fixtures = ["all", "explore", "keys", "play", "repeat", "search", "text"];
    let versions = |name| (3..=8).filter(move |v| name != "keys" || [5, 6, 8].contains(v));
    let fixtures = fixtures
        .iter()
        .flat_map(|name| versions(*name).map(move |v| (name, v)));
    let fixtures = fixtures.map(|(name, version)| play::compile(name, version));
    let random = (0..60).map(|seed| make::random_story(3 + (seed % 6) as u8, seed));
    let all: Vec<_> = fixtures.chain(random).collect();
    all.into_par_iter().progress().for_each(|bytes| {
        let story = Story::new(bytes).unwrap();
        let mut module = Module::new(&story, &[], true);
        let facts = analyze(&story, &module.text, "");
        assert!(!facts.all.is_empty());
        module.attach(&story, facts);
    });
}

/// A routine jumps into another one after it has called it. What each knows of the locals is its own.
#[test]
fn routines_that_share_an_instruction_have_facts_of_their_own() {
    let mut bytes = room_for_code();
    let (start, shared) = (make::SINGLE + 1, make::CALLED + 1);
    let [high, low] = make::called(5).to_be_bytes();
    // From the address after the instruction less 2.
    let [far, near] = ((shared - (start + 9 - 2)) as u16).to_be_bytes();
    // call_1n called; store l1 9; jump
    let code = [0x8f, high, low, 0x0d, 1, 9, 0x8c, far, near];
    bytes[start..start + code.len()].copy_from_slice(&code);
    let story = Story::new(bytes).unwrap();
    let text = Module::new(&story, &[], true).text;
    let facts = analyze(&story, &text, "").all;
    let of = |routine: usize| &facts[&(Some(routine as u32), shared as u32, 0)];
    assert_eq!(of(make::CALLED).operands[0], Known::Numbers(vec![0]));
    assert_eq!(of(make::SINGLE).operands[0], Known::Numbers(vec![9]));
    let (held, open) = hold("a shared instruction", &story, true, 100, &LINES);
    assert!(held > 0 && open.is_empty());
}

/// The plugin writes no file whose facts have no story or no address.
#[test]
fn a_file_needs_what_names_its_facts() {
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let path = |name: &str| dir.path().join(name);
    let head = "module attributes {z.version = 3 : i32, z.entry = @f,
        z.bytes = dense<0> : tensor<64xi8>";
    let sha256 = ", z.sha256 = \"00\"";
    let body = "func.func @f() -> i16 { %a = z.random %a0 LOC return %a : i16 LOC }";
    let body = body.replace("%a = ", "%a0 = arith.constant 7 : i16\n%a = ");
    let location = "loc(\"story\":70:0)\n";
    let slot = body.replace("%a = ", "%s = memref.alloca() : memref<i16> LOC %a = ");
    let target = body.replace("z.random %a0", "z.dispatch %a0() []");
    let target = format!(
        "{target} func.func @g() -> i16 attributes {{z.address = 14 : i32}} {{ %b = arith.constant 1 : i16\nreturn %b : i16 LOC }}"
    );
    for (story, body, location, file, wrong) in [
        (sha256, &body, location, "facts", ""),
        (sha256, &target, location, "facts", ""),
        (
            "",
            &body,
            location,
            "facts",
            "needs the story of the module",
        ),
        (
            sha256,
            &body,
            "\n",
            "facts",
            "needs the address of each instruction",
        ),
        (
            sha256,
            &slot,
            location,
            "facts",
            "needs p-code without slots",
        ),
        (
            sha256,
            &body,
            location,
            "none/facts",
            "cannot write the facts",
        ),
    ] {
        let text = format!("{head}{story}}} {{ {} }}", body.replace("LOC", location));
        std::fs::write(path("module"), text).unwrap();
        let mut command = mlir_opt();
        let facts = path(file);
        command.arg(format!(
            "--pass-pipeline=builtin.module(z-analyze{{facts={}}})",
            facts.display()
        ));
        command.args(["--mlir-print-debuginfo", "-o", "/dev/null"]);
        let run = command.arg(path("module")).output().unwrap();
        let errors = String::from_utf8_lossy(&run.stderr);
        assert_eq!(run.status.success(), wrong.is_empty(), "{errors}");
        assert!(errors.contains(wrong), "{errors}");
        assert_eq!(facts.exists(), wrong.is_empty());
        let _ = std::fs::remove_file(facts);
    }
}

/// Play a story with its facts. All values that the machine has have to be in them. An instruction
/// that breaks what is assumed of it is analyzed again without that. Returns how many facts held and
/// those instructions.
fn hold(
    name: &str,
    story: &Story,
    sweep: bool,
    steps: u64,
    lines: &[&str],
) -> (u64, BTreeSet<u32>) {
    hold_with(name, story, sweep, steps, lines, "")
}

/// The same with some more options.
fn hold_with(
    name: &str,
    story: &Story,
    sweep: bool,
    steps: u64,
    lines: &[&str],
    more: &str,
) -> (u64, BTreeSet<u32>) {
    let (mut roots, mut open) = (Vec::new(), BTreeSet::new());
    loop {
        let mut module = Module::new(story, &roots, sweep);
        let options = format!("{} {more}", without(&open));
        let facts = match open.is_empty() {
            true => analyze_twice(name, story, &module.text, &options).0,
            false => analyze(story, &module.text, &options),
        };
        module.attach(story, facts);
        match agree_with(&module, story, 1, steps, lines, false) {
            Ok((_, held)) => return (held, open),
            Err(Lost::Routine(address)) => roots.push(address),
            Err(Lost::Broken(pc)) => {
                assert!(open.insert(pc), "{name}: nothing is assumed of {pc}");
            }
            Err(lost) => panic!("{name}: {lost:?}"),
        }
    }
}

const LINES: [&str; 8] = ["ball foo ball", "c", "r", "n", "m", "f", "z", "look"];

/// Stories that are made for tests, by names.
fn made() -> Vec<(String, Vec<u8>)> {
    let fixtures = (3..=8)
        .map(|v| ("play", v))
        .chain([5, 6, 8].map(|v| ("keys", v)));
    let fixtures = fixtures.map(|(name, v)| (format!("{name} {v}"), play::compile(name, v)));
    let random = (0..100u64).map(|seed| {
        let version = 3 + (seed % 6) as u8;
        (
            format!("{seed} {version}"),
            make::random_story(version, seed),
        )
    });
    fixtures.chain(random).collect()
}

/// The order of visits is a matter of time only.
#[test]
fn facts_do_not_depend_on_the_order_of_visits() {
    made().into_par_iter().progress().for_each(|(name, bytes)| {
        let story = Story::new(bytes).unwrap();
        let text = Module::new(&story, &[], true).text;
        let [one, other] = ["false", "true"].map(|reverse| {
            run(
                &text,
                &format!("globals=true reverse={reverse} closed=true"),
                false,
            )
            .1
        });
        assert!(one == other, "{name}");
    });
}

#[test]
fn facts_hold_in_fixtures_and_random_stories() {
    let all = made().into_par_iter().progress().map(|(name, bytes)| {
        let story = Story::new(bytes).unwrap();
        let (held, open) = hold(&name, &story, true, 100_000, &LINES);
        println!("{name}: {held} facts held, nothing assumed of {open:?}");
        held
    });
    let held: u64 = all.sum();
    assert!(held > 5_000_000, "{held}");
}

/// Globals that calls, throws and unknown addresses share. Nothing is found by another visit, and
/// play agrees, also if no write is assumed to miss.
#[test]
fn facts_hold_where_routines_share_globals() {
    let all: Vec<_> = (0..120u64).collect();
    let all = all.into_par_iter().progress().map(|seed| {
        let version = 4 + (seed % 5) as u8;
        let story = Story::new(make::sharing_story(version, seed)).unwrap();
        let of = |assume: &str| {
            let more = format!("closed=true reverse={} {assume}", seed % 2 == 0);
            hold_with(&format!("{seed}"), &story, true, 10_000, &LINES, &more).0
        };
        of("") + of("assume=TABLES,REFERRED,FOUND,NEXT,INTERRUPT")
    });
    let held: u64 = all.sum();
    assert!(held > 5_000_000, "{held}");
}

/// Play a story of version 5 whose first routine has some code. Returns the instructions of which
/// nothing is assumed after that, by their places in the code.
fn opened(name: &str, story: &[u8], code: &[&[u8]]) -> Vec<usize> {
    let (code, start) = (code.concat(), make::SINGLE + 1);
    let mut bytes = story.to_vec();
    bytes[start..start + code.len()].copy_from_slice(&code);
    let story = Story::new(bytes).unwrap();
    let (_, open) = hold(name, &story, true, 100, &LINES);
    open.into_iter().map(|pc| pc as usize - start).collect()
}

/// A story of version 5 with room for some code.
fn room_for_code() -> Vec<u8> {
    make::single(5, make::forms(5)[0], 2, make::Way::Locals, 0, true).0
}

/// Derive an opaque address from the release word in the header.
fn opaque_address(bytes: &[u8], address: u16) -> [u8; 10] {
    let release = u16::from_be_bytes([bytes[2], bytes[3]]);
    let [high, low] = release.wrapping_sub(address).to_be_bytes();
    // loadw 0 1 -> sp; sub sp displacement -> sp
    [0x0f, 0, 1, 0, 0xd5, 0x8f, 0, high, low, 0]
}

#[test]
fn legal_accesses_keep_wrapped_word_indices_and_aligned_bases() {
    let mut bytes = room_for_code();
    let code = [
        0x0f, 0, 1, 1, // loadw 0 1 -> l1
        0xcf, 0x2f, 0x80, 0, 1, 2, // loadw -32768 l1 -> l2
        0x56, 1, 2, 3, // mul l1 2 -> l3
        0xe1, 0x97, 3, 2, 7,    // storew l3 2 7
        0xb0, // rtrue
    ];
    let start = make::SINGLE + 1;
    bytes[start..start + code.len()].copy_from_slice(&code);
    for size in [bytes.len(), 0x9000] {
        bytes.resize(size, 0);
        let story = Story::new(bytes.clone()).unwrap();
        let text = Module::new(&story, &[], false).text;
        let facts = analyze(&story, &text, "assume=FOUND closed=true");
        let at =
            |offset: usize| &facts.all[&(Some(make::SINGLE as u32), (start + offset) as u32, 0)];
        let index = &at(4).operands[1];
        let base = &at(14).operands[1];
        for n in 0..=u16::MAX {
            let read = 0x8000u16.wrapping_add(n.wrapping_mul(2));
            if usize::from(read) + 1 < size {
                assert!(index.has(n), "{size:#x}: {n:#x} missing from {index}");
            }
            let write = n.wrapping_add(4);
            let fits = usize::from(write) + 1 < make::STATIC;
            assert_eq!(base.has(n), fits && n % 2 == 0, "{n:#x} in {base}");
        }
        if size < 0x8000 {
            assert!(!index.has(0x8000));
        }
    }
}

/// The routine that the story starts with is a target like others if data names it.
#[test]
fn a_main_routine_can_be_dispatched_to() {
    for version in [3, 4, 5, 8] {
        let story = Story::new(make::main_that_calls_itself(version)).unwrap();
        let text = Module::new(&story, &[], false).text;
        let facts = analyze(&story, &text, "globals=true");
        let mut targets = facts.all.values().filter_map(|f| f.targets.as_deref());
        assert_eq!(targets.next(), Some(&[make::CODE as u32][..]));
        let (held, open) = hold("main", &story, false, 1000, &LINES);
        assert!(held > 0 && open.is_empty());
    }
}

/// A store through an unknown address writes to a global of which more is known. So nothing is
/// assumed of it any more, and all facts hold.
#[test]
fn an_assumption_that_is_broken_is_named() {
    let mut story = room_for_code();
    let global = make::GLOBALS + 10;
    story[global..global + 2].copy_from_slice(&[0, 5]);
    let code = [
        // store g05 5
        &[0x0d, 21, 5][..],
        &opaque_address(&story, global as u16),
        // storew sp 0 7; inc g05; rtrue
        &[0xe1, 0x97, 0, 0, 7, 0x95, 21, 0xb0],
    ];
    assert_eq!(opened("a store", &story, &code), [13]);
}

/// A store from the address of a global can go to that one, and is assumed to go to no other. Nor is
/// one to a variable of an unknown number.
#[test]
fn a_global_that_is_written_from_elsewhere_is_named() {
    let mut story = room_for_code();
    let (own, other) = (make::GLOBALS as u16 + 10, make::GLOBALS as u16 + 12);
    story[own.into()..][..4].copy_from_slice(&[40, 5, 41, 6]);
    let less = |by: u16| [0xd5, 0x8f, 0, by.to_be_bytes()[0], by.to_be_bytes()[1], 0];
    // add g05 g06 -> g07; rtrue
    let read = [0x74, 21, 22, 23, 0xb0];
    // storeb own sp 7
    let store = [0xe2, 0x27, own.to_be_bytes()[0], own.to_be_bytes()[1], 0, 7];
    for (to, open) in [(own, vec![]), (other, vec![16])] {
        let code = [&opaque_address(&story, to)[..], &less(own), &store, &read];
        assert_eq!(opened("a store", &story, &code), open);
    }
    // store [sp] 7, to g06
    let code = [
        &opaque_address(&story, other)[..],
        &less(other - 22),
        &[0xcd, 0x9f, 0, 7],
        &read,
    ];
    assert_eq!(opened("a number", &story, &code), [16]);
}

/// A store through an unknown address writes to a property that is read by its number.
#[test]
fn a_property_that_is_written_by_an_address_is_named() {
    let story = room_for_code();
    let objects = Story::new(story.clone()).unwrap().objects().unwrap();
    let property = &objects[0].properties[0];
    let code = [
        &opaque_address(&story, property.address as u16)[..],
        // storeb sp 0 77; get_prop 1 property -> g05; rtrue
        &[0xe2, 0x97, 0, 0, 77, 0x11, 1, property.id, 21, 0xb0],
    ];
    assert_eq!(opened("a property", &story, &code), [10]);
    // The same, but loadb or loadw reads the property by its address.
    let [high, low] = (property.address as u16).to_be_bytes();
    let load = if property.data.len() == 1 { 0xd0 } else { 0xcf };
    let code = [
        &opaque_address(&story, property.address as u16)[..],
        &[0xe2, 0x97, 0, 0, 77, load, 0x1f, high, low, 0, 21, 0xb0],
    ];
    assert_eq!(opened("a property by its address", &story, &code), [10]);
}

/// An access through the address of a property is assumed to stay in its data.
#[test]
fn an_access_that_leaves_the_data_of_a_property_is_named() {
    let story = room_for_code();
    let objects = Story::new(story.clone()).unwrap().objects().unwrap();
    let mut all = objects
        .iter()
        .zip(1..)
        .flat_map(|(o, n)| o.properties.iter().map(move |p| (n, p)));
    let (object, property) = all.find(|(_, p)| p.data.len() >= 4).unwrap();
    let last = (property.data.len() / 2) as u8 - 1;
    for (index, open) in [(last, vec![]), (last + 1, vec![4])] {
        // get_prop_addr object property -> sp
        let at = [0x12, object, property.id, 0];
        // loadw sp index -> g05; rtrue
        let read = [&at[..], &[0xcf, 0x9f, 0, index, 21, 0xb0]];
        assert_eq!(opened("a load", &story, &read), open);
        // storew sp index 7; rtrue
        let write = [&at[..], &[0xe1, 0x97, 0, index, 7, 0xb0]];
        assert_eq!(opened("a store", &story, &write), open);
    }
}

/// An access is assumed to stay in the table that its base is in. If it leaves that, nothing is assumed
/// of the end any more, also for other accesses to the table.
#[test]
fn an_access_that_leaves_its_table_is_named() {
    let mut story = room_for_code();
    let (table, next) = (make::TABLES as u16, make::TABLES as u16 + 4);
    story[table.into()..][..6].copy_from_slice(&[40, 1, 41, 2, 42, 3]);
    let ([h, l], [nh, nl]) = (table.to_be_bytes(), next.to_be_bytes());
    // What is left of the address is an index that the analysis does not know.
    let index = |n: u16| {
        let [h, l] = (table - n).to_be_bytes();
        [
            &opaque_address(&story, table)[..],
            &[0xd5, 0x8f, 0, h, l, 0],
        ]
        .concat()
    };
    // loadw next 0 -> g06; rtrue
    let rest = [0xcf, 0x1f, nh, nl, 0, 22, 0xb0];
    // loadw table sp -> g05
    let load = [0xcf, 0x2f, h, l, 0, 21];
    // storew table sp 7
    let store = [0xe1, 0x27, h, l, 0, 7];
    // scan_table 9 table sp -> sp, which goes on over the branch
    let scan = [0xf7, 0x4b, 9, h, l, 0, 0, 0xc2];
    for (name, access) in [
        ("a load", &load[..]),
        ("a store", &store),
        ("a search", &scan),
    ] {
        for (n, count, open) in [(1, 2, vec![]), (2, 3, vec![16])] {
            let n = if name == "a search" { count } else { n };
            let code = [&index(n), access, &rest];
            assert_eq!(opened(name, &story, &code), open, "{name}");
        }
    }

    let start = make::SINGLE + 1;
    let code = [&index(0), &load[..], &index(0), &store, &rest].concat();
    story[start..start + code.len()].copy_from_slice(&code);
    let story = Story::new(story).unwrap();
    let text = Module::new(&story, &[], true).text;
    let ends = |open: &[u32]| {
        let facts = analyze(&story, &text, &without(&open.iter().copied().collect()));
        let all = facts.all.into_values();
        let all = all.filter(|fact| fact.operands.contains(&Known::Numbers(vec![table.into()])));
        all.flat_map(|fact| fact.ends)
            .map(|end| (end.why, end.end))
            .collect::<Vec<_>>()
    };
    let end = ("next".to_owned(), u32::from(next));
    assert_eq!(ends(&[]), [end.clone(), end]);
    let all = ("format".to_owned(), make::STATIC as u32);
    assert_eq!(ends(&[start as u32 + 16]), [all]);
}

/// What is read from a table is written through something that is assumed to be apart from it: an
/// unknown address, another table, a table for what is printed, and a buffer for a line.
#[test]
fn a_table_that_is_written_from_elsewhere_is_named() {
    let mut story = room_for_code();
    let (other, table) = (make::TABLES as u16, make::TABLES as u16 + 2);
    story[make::TABLES..make::TABLES + 4].copy_from_slice(&[40, 0, 1, 2]);
    let ([h, l], [oh, ol]) = (table.to_be_bytes(), other.to_be_bytes());
    let find = opaque_address(&story, table);
    // loadw table 0 -> g05; rtrue
    let read = [0xcf, 0x1f, h, l, 0, 21, 0xb0];
    // sub sp address -> sp
    let less = |by: u16| [0xd5, 0x8f, 0, by.to_be_bytes()[0], by.to_be_bytes()[1], 0];
    // storew sp 0 7
    let code = [&find[..], &[0xe1, 0x97, 0, 0, 7], &read];
    assert_eq!(opened("an address", &story, &code), [10]);
    // storeb other sp 7
    let store = [0xe2, 0x27, oh, ol, 0, 7];
    let code = [&find[..], &less(other), &store, &read];
    assert_eq!(opened("a table", &story, &code), [16]);
    // output_stream 3 other; print_char 'x'; output_stream -3
    let print = [
        0xf3, 0x4f, 3, oh, ol, 0xe5, 0x7f, b'x', 0xf3, 0x3f, 0xff, 0xfd,
    ];
    assert_eq!(opened("a stream", &story, &[&print, &read]), [0]);
    // storeb other sp 40, which leaves the size of the buffer; aread other 0 -> g06
    let store = [0xe2, 0x27, oh, ol, 0, 40];
    let line = [0xe4, 0x1f, oh, ol, 0, 22];
    let code = [&find[..], &less(table), &store, &line, &read];
    assert!(opened("a known size", &story, &code).is_empty());
    // Read the release byte as an unknown size, then store it at the buffer head.
    story[3] = 40;
    let size = [0x10, 0, 3, 0];
    let set_size = [0xe2, 0x1b, oh, ol, 0, 0];
    let code = [&size[..], &set_size, &line, &read];
    assert_eq!(
        opened("a line", &story, &code),
        [size.len() + set_size.len()]
    );
}

/// A pointer that is stepped through one of some tables is at one of their entries, if they cannot
/// change. All facts hold, there or in dynamic memory.
#[test]
fn a_pointer_stays_in_the_tables_that_it_is_stepped_through() {
    let all: Vec<_> = (0..40u64).flat_map(|n| [(n, true), (n, false)]).collect();
    all.into_par_iter().progress().for_each(|(seed, fixed)| {
        let version = 3 + (seed % 6) as u8;
        let (bytes, addresses, words) = make::tables(version, seed, fixed);
        let story = Story::new(bytes).unwrap();
        let (held, open) = hold("tables", &story, false, 10_000, &LINES);
        assert!(held > 400 && open.is_empty(), "{seed}: {held}");
        let facts = analyze(&story, &Module::new(&story, &[], false).text, "").all;
        let single = facts
            .iter()
            .filter(|(key, _)| key.0 == Some(make::SINGLE as u32));
        let load = single.map(|(_, fact)| fact).rfind(|f| f.name == "z.loadw");
        let load = load.unwrap();
        if fixed {
            let found = [&load.operands[0], &load.results[0]];
            let found = found.map(|known| BTreeSet::from_iter(known.values()));
            assert_eq!(found, [addresses, words], "{seed}");
        }
    });
}

/// A test of a property tells which objects the parent is, also when it is read again, but not after
/// something is moved.
#[test]
fn a_test_of_a_property_tells_which_objects_can_be() {
    let story = room_for_code();
    let base = Story::new(story.clone()).unwrap();
    let objects = base.objects().unwrap();
    let leaf = objects.iter().find(|object| object.child == 0).unwrap().id;
    let others: Vec<_> = objects.iter().filter(|object| object.id != leaf).collect();
    let (start, mut exact) = (make::SINGLE + 1, 0);
    for (parent, next) in others.iter().zip(others.iter().skip(1)) {
        let of = parent.properties.iter().filter(|p| p.data.len() <= 2);
        for (number, moves) in of.flat_map(|p| [(p.id, false), (p.id, true)]) {
            let value = |object: &Object| {
                let own = object.properties.iter().find(|p| p.id == number);
                let default = base.layout().objects as usize + 2 * usize::from(number) - 2;
                let data = own.map_or(&story[default..default + 2], |p| {
                    &p.data[..p.data.len().min(2)]
                });
                data.iter()
                    .fold(0u16, |all, &byte| all << 8 | u16::from(byte))
            };
            let wanted = value(parent);
            let [high, low] = wanted.to_be_bytes();
            let ids = [leaf, parent.id, next.id].map(|id| id as u8);
            let code = [
                // insert_obj leaf parent; get_parent leaf -> l1; get_prop l1 number -> l2
                &[0x0e, ids[0], ids[1], 0x93, ids[0], 1, 0x51, 1, number, 2][..],
                // je l2 wanted ?~rtrue
                &[0xc1, 0x8f, 2, high, low, 0x41],
                // insert_obj leaf next
                &[0x0e, ids[0], ids[2]][..if moves { 3 } else { 0 }],
                // get_parent leaf -> l3; add l3 1 -> g05; rtrue
                &[0x93, ids[0], 3, 0x54, 3, 1, 21, 0xb0],
            ]
            .concat();
            let mut bytes = story.clone();
            bytes[start..start + code.len()].copy_from_slice(&code);
            let story = Story::new(bytes).unwrap();
            let (_, open) = hold("a test", &story, false, 100, &LINES);
            assert!(open.is_empty());
            let facts = analyze(&story, &Module::new(&story, &[], false).text, "").all;
            let mut single = facts
                .iter()
                .filter(|(key, _)| key.0 == Some(make::SINGLE as u32));
            let known = single.find(|(_, fact)| fact.name == "arith.addi");
            let known = &known.unwrap().1.operands[0];
            let can = objects.iter().filter(|&object| value(object) == wanted);
            let can: BTreeSet<_> = can
                .map(|o| o.id)
                .chain((wanted == 0).then_some(0))
                .collect();
            if !moves && can.len() <= 16 {
                assert_eq!(BTreeSet::from_iter(known.values()), can, "{number}");
                exact += 1;
            } else if moves {
                assert!(known.has(next.id), "{number}");
            }
        }
    }
    assert!(exact > 10, "{exact}");
}

/// An attribute of what is no object is in a property, as the address of an entry wraps. No fact holds
/// after that, so there is nothing to compare.
#[test]
fn nothing_is_known_after_what_is_no_object() {
    let form = make::forms(5)[0];
    let (mut bytes, _) = make::single(5, form, 2, make::Way::Locals, 0, true);
    let story = Story::new(bytes.clone()).unwrap();
    let objects = story.objects().unwrap();
    let property = &objects[0].properties[0];
    let entry = |object: u16| story.layout().objects + 126 + (u32::from(object) - 1) * 14;
    let numbers = objects.len() as u16 + 1..=u16::MAX;
    let mut places = numbers.flat_map(|object| (0..6).map(move |byte| (object, byte)));
    let there = |&(object, byte): &(u16, u8)| {
        (entry(object) + u32::from(byte)) % (1 << 16) == property.address
    };
    let (object, byte) = places.find(there).unwrap();
    let attribute = 8 * byte + property.data[0].leading_ones() as u8;
    let [high, low] = object.to_be_bytes();
    // set_attr object attribute; get_prop 1 property -> g05; rtrue
    let mut code = vec![0xcb, 0x1f, high, low, attribute];
    code.extend([0x11, 1, property.id, 21, 0xb0]);
    let start = make::SINGLE + 1;
    bytes[start..start + code.len()].copy_from_slice(&code);
    let story = Story::new(bytes).unwrap();
    let (_, open) = hold("no object", &story, true, 100, &LINES);
    assert!(open.is_empty());
}

/// The stories of the manifest, and those whose paths are in `Z_STORIES`.
#[test]
#[ignore = "needs fixturecache fetch tests/stories.toml"]
fn facts_hold_in_published_stories() {
    let manifest = std::fs::read_to_string("tests/stories.toml").unwrap();
    let ids = manifest.lines();
    let ids = ids.filter_map(|l| l.strip_prefix("[fixtures.")?.strip_suffix(']'));
    let words = [
        "look",
        "inventory",
        "take",
        "uniform",
        "take all",
        "north",
        "yes",
        "wait",
        "open door",
        "all",
        "undo",
    ];
    let others = std::env::var("Z_STORIES").unwrap_or_default();
    let others = others.split(':').filter(|path| !path.is_empty());
    let all: Vec<_> = ids.map(|id| (id, play::cached(id))).collect();
    let all = others.map(|path| (path, path.into())).chain(all);
    let all: Vec<_> = all.collect();
    all.into_par_iter().progress().for_each(|(id, path)| {
        let story = Story::new(std::fs::read(path).unwrap()).unwrap();
        let (held, open) = hold(id, &story, true, 1_500_000, &words);
        println!("{id}: {held} facts held, nothing assumed of {open:?}");
        assert!(held > 5_000, "{id}: {held}");
    });
}

/// Exits that are derived with the facts of the analysis, against play.
#[test]
#[ignore = "needs fixturecache fetch tests/stories.toml"]
fn idioms_hold_in_published_stories() {
    // The story, the lines before play, and the least number of exits and of forms of lines that
    // play shows.
    let all: [(&str, &[&str], usize, usize); 6] = [
        ("arthur", &["#13", "#110"], 1, 1),
        ("zork2", &[], 150, 200),
        ("trinity", &[], 600, 500),
        ("sherlock", &["knock on door"], 200, 500),
        (
            "beyondzork",
            &["no", "begin", "#13", "#13", "#13", "#13"],
            0,
            500,
        ),
        ("journey", &[], 0, 0),
    ];
    all.into_par_iter().for_each(|(id, lines, least, forms)| {
        let story = Story::new(std::fs::read(play::cached(id)).unwrap()).unwrap();
        let text = Module::new(&story, &[], true).text;
        let (_, file) = run(&text, "globals=true basis=true", false);
        let facts = dezorkify::Facts::read(&file, &story).unwrap();
        let found = dezorkify::interpret(&story, &facts).unwrap();
        let exits = found.exits;
        let played = exits::play(story.bytes(), &exits, lines, &exits::words(&exits));
        println!("{id}: {}", exits::row(&exits, &played));
        assert_eq!(played.wrong, [""; 0], "{id}");
        assert!(played.exits.len() >= least, "{id}");
        assert_eq!(exits::silent(&exits), least == 0, "{id}");
        let played = grammar::play(story.bytes(), &found.grammar, lines);
        println!("{id}: {}", grammar::row(&found.grammar, &played));
        assert_eq!(played.wrong, [""; 0], "{id}");
        assert!(played.forms.0 >= forms, "{id}");
        if id == "arthur" {
            assert_eq!(played.forms.0, played.forms.1);
            for line in found.grammar.verbs.iter().flat_map(|verb| &verb.lines) {
                for index in 0..u32::from(line.objects.unwrap()) {
                    let at = line.at + 4 * (index + 1);
                    let number = u16::from(story.bytes()[at as usize]);
                    if number != 0 {
                        assert!(
                            line.attributes.iter().any(|a| {
                                a.at == at
                                    && a.place == Some(index as usize + 1)
                                    && a.number == number
                            }),
                            "{line:?}"
                        );
                    }
                }
            }
        }
        let wants = grammar::wants(story.bytes(), &found.grammar, lines, &played.nouns);
        println!("{id}: {wants}");
        assert_eq!(wants.wrong, Default::default(), "{id}");
        assert_eq!(wants.seen.is_empty(), forms == 0, "{id}");
        assert_eq!(found.grammar.missing.is_empty(), forms > 0, "{id}");
    });
}

/// Write a game as ZAP with its facts and other code before its first routine, and assemble it.
/// Returns the story, the assembly, and what ZAPF makes of it.
fn moved(name: &str, bytes: u32) -> (Vec<u8>, String, zap::Built) {
    let story = zap::compile(name);
    let read = Story::new(story.clone()).unwrap();
    let text = Module::new(&read, &[], true).text;
    let (_, facts) = run(&text, "globals=true basis=true", false);
    let fixed = zap::assembly(&story, &[("facts", &facts)], &[]);
    zap::covers(&story, &fixed, &[]);
    let option = format!("--move-code={bytes}");
    let written = zap::assembly(&story, &[("facts", &facts)], &[&option]);
    let built = zap::build(&story, &written);
    assert!(zap::compare(&story, &written, &built, &[]) > 0);
    (story, written, built)
}

/// The texts that `wait` prints are in a table, and only the facts tell that.
#[test]
fn a_game_plays_the_same_after_its_code_moved() {
    for bytes in [100, 1001] {
        let (story, written, built) = moved("lamp", bytes);
        let played = zap::play(&story, zap::LAMP);
        for text in ["Something drips.", "A mouse squeaks."] {
            assert!(played.contains(text));
        }
        assert_eq!(zap::play(&built.bytes, zap::LAMP), played);
        assert_eq!(built.places["R5e4"], (0x5e4 + bytes).next_multiple_of(2));
        assert_eq!(written.matches("\t.WORD S").count(), 3);
        assert!(!written.contains("packed addresses"));
    }
}

#[test]
fn shuffled_packed_strings_move_without_the_count_or_cursor() {
    let (mut story, written, built) = moved("shuffle", 100);
    assert_eq!(written.matches("\t.WORD S").count(), 5);
    assert!(!written.contains("unresolved table base or index"));
    let played = zap::play(&story, "");
    for color in ["red", "green", "blue"] {
        assert_eq!(played.lines().filter(|&line| line == color).count(), 1);
    }
    assert_eq!(zap::play(&built.bytes, ""), played);

    let word = |at| usize::from(u16::from_be_bytes([story[at], story[at + 1]]));
    let table = word(word(12) + 6);
    let count = word(table);
    story[table + 2..table + 4].copy_from_slice(&(count as u16).to_be_bytes());
    let changed = Story::new(story.clone()).unwrap();
    let text = Module::new(&changed, &[], true).text;
    let (_, facts) = run(&text, "globals=true basis=true", false);
    let written = zap::assembly(&story, &[("facts", &facts)], &["--move-code=100"]);
    assert_eq!(written.matches("\t.WORD S").count(), 2);
    assert!(written.contains("unresolved table base or index"));
}

/// Texts and routines that go through globals, tables, properties, their defaults and arguments
/// become labels. The addresses of routines that are only numbers, a text whose bytes are read too,
/// one that nothing reads, and one that is read by what also reads a number stay and are listed.
#[test]
fn only_what_is_used_as_an_address_moves() {
    let (story, written, built) = moved("moved", 100);
    assert_eq!(zap::play(&built.bytes, ""), zap::play(&story, ""));
    let count = |what: &str| written.lines().filter(|line| line.contains(what)).count();
    // The table of many texts, two notes and that of all others, and three routines.
    assert_eq!((count(".WORD S"), count(".WORD R")), (18 + 3, 3));
    assert_eq!(count(".GVAR G3=S"), 1);
    let listed = written
        .lines()
        .skip_while(|line| !line.contains("nothing shows"));
    let listed: Vec<&str> = listed.take_while(|line| *line != "\t.END").collect();
    let word = |at: usize| usize::from(story[at]) << 8 | usize::from(story[at + 1]);
    let globals = word(0x0c);
    for (global, index) in [(6, 0), (6, 1), (7, 0), (7, 1), (8, 0)] {
        let at = word(globals + 2 * global) + 2 * index;
        let line = format!(";   {at:05x} {:05x}", 2 * word(at));
        assert!(listed.contains(&line.as_str()), "{line} {listed:?}");
    }
}

const FOUND: u8 = 1 << 5;

/// What each fact of an operation needs, and whether it is not in another run. That is not said of
/// `never`, if the operation comes after the first one in its block that has it.
fn lacks(whole: &Fact, part: &Fact, after: bool, known: bool) -> Vec<(u8, bool)> {
    if whole.never {
        let own = whole.needs.own.unwrap();
        return if after {
            vec![]
        } else {
            vec![(own, !part.never)]
        };
    }
    let holds = |whole: &Known, part: Option<&Known>| match (whole, part) {
        (_, None | Some(Known::Any)) => false,
        (whole, Some(part)) => whole == part || part.values().into_iter().all(|n| whole.has(n)),
    };
    let mut all = Vec::new();
    // A list is absent if all of it can be anything.
    for (facts, others, needs) in [
        (&whole.operands, &part.operands, &whole.needs.operands),
        (&whole.results, &part.results, &whole.needs.results),
        (&whole.globals, &part.globals, &whole.needs.globals),
    ] {
        for (n, (fact, needs)) in facts.iter().zip(needs).enumerate() {
            assert_eq!(*fact == Known::Any, needs.is_none(), "{whole:?}");
            let other = others.get(n).filter(|_| known);
            all.extend(needs.map(|needs| (needs, !part.never && !holds(fact, other))));
        }
    }
    if let Some(targets) = &whole.targets {
        let others = part.targets.as_ref();
        let held = others.is_some_and(|all| all.iter().all(|one| targets.contains(one)));
        all.push((whole.needs.own.unwrap(), !part.never && !held));
    }
    all
}

/// Analyze a story with the needs of its facts, and look whether they are what no longer holds when
/// the finished run goes on without each assumption. It fails if one more visit then finds more, so
/// a fact that does not need an assumption holds without it. `only` picks one of these runs. Returns
/// the number of facts, and of those that `FOUND` is not enough for.
fn needs_hold(name: &str, story: &Story, options: &str, only: Option<usize>) -> (usize, usize) {
    let text = Module::new(story, &[], true).text;
    let options_of_all = format!("basis=true closed=true {options}");
    let (whole, after) = analyze_twice(name, story, &text, &options_of_all);
    let used = ASSUMPTIONS
        .iter()
        .filter(|a| whole.assumes.iter().any(|b| b == *a));
    let mut names: Vec<&str> = used.copied().chain(["ALL"]).collect();
    names.sort_unstable();
    let runs: Vec<&str> = whole.without.keys().map(String::as_str).collect();
    assert_eq!(runs, names, "{name}");
    let least = if whole.without["ALL"].iter().any(|a| a == "FOUND") {
        FOUND
    } else {
        0
    };
    for (n, (without, used)) in whole.without.iter().enumerate() {
        if only.is_some_and(|only| only % runs.len() != n) {
            continue;
        }
        let place = ASSUMPTIONS.iter().position(|a| a == without);
        let options = format!("{options} without={without} closed=true");
        let part = analyze(story, &text, &options);
        assert_eq!(&part.assumes, used, "{name} without {without}");
        let known = !part.assumes.is_empty();
        for (key, fact) in &whole.all {
            for (needs, lacks) in lacks(fact, &part.all[key], after.contains(key), known) {
                let bit = place.map_or(PROVEN, |place| 1 << place);
                let expected = match place {
                    None => !lacks,
                    Some(_) if needs & PROVEN != 0 => lacks && bit & least != 0,
                    Some(_) => lacks,
                };
                assert_eq!(
                    needs & bit != 0,
                    expected,
                    "{name} without {without}: {key:x?} {}",
                    fact.name
                );
            }
        }
    }
    let needs = whole.all.values().flat_map(|fact| {
        let Needed {
            operands,
            results,
            globals,
            own,
        } = &fact.needs;
        let values = operands.iter().chain(results).chain(globals);
        values.chain([own]).flatten()
    });
    let more = needs.clone().filter(|&needs| needs & PROVEN == 0).count();
    (needs.count(), more)
}

#[test]
fn needs_are_what_goes_without_the_assumption() {
    let fixtures = (3..=8).map(|v| (format!("play {v}"), play::compile("play", v)));
    let random = (0..90u64).map(|seed| {
        let version = 3 + (seed % 6) as u8;
        (
            format!("{seed} {version}"),
            make::random_story(version, seed),
        )
    });
    let tables = (0..12u64).map(|seed| {
        let version = 3 + (seed % 6) as u8;
        (
            format!("tables {seed} {version}"),
            make::tables(version, seed, seed < 6).0,
        )
    });
    let sharing = (0..60u64).map(|seed| {
        let version = 4 + (seed % 5) as u8;
        (
            format!("sharing {seed} {version}"),
            make::sharing_story(version, seed),
        )
    });
    let all = fixtures.chain(random).chain(tables).chain(sharing);
    let all: Vec<_> = all.collect();
    let all = all.into_par_iter().progress().map(|(name, bytes)| {
        let found = needs_hold(&name, &Story::new(bytes).unwrap(), "globals=true", None);
        println!("{name}: {found:?}");
        found
    });
    let (count, more) = all.reduce(|| (0, 0), |a, b| (a.0 + b.0, a.1 + b.1));
    assert!(0 < more && more < count, "{more} of {count}");
}

/// Nothing is assumed of an open instruction in all of the runs. Here that is a store through an unknown
/// address, before one from the address of a global.
#[test]
fn what_is_open_is_open_in_all_runs() {
    let mut story = room_for_code();
    let (own, start) = (make::GLOBALS as u16 + 10, make::SINGLE + 1);
    let [high, low] = own.to_be_bytes();
    let code = [
        &opaque_address(&story, own)[..],
        // storew sp 0 7
        &[0xe1, 0x97, 0, 0, 7],
        &opaque_address(&story, own),
        // store g06 5; storeb own sp 7; add g05 g06 -> g07; rtrue
        &[
            0x0d, 22, 5, 0xe2, 0x27, high, low, 0, 7, 0x74, 21, 22, 23, 0xb0,
        ],
    ];
    let code = code.concat();
    story[start..start + code.len()].copy_from_slice(&code);
    let story = Story::new(story).unwrap();
    let options = format!("globals=true open={}", start + 10);
    let (_, more) = needs_hold("two stores", &story, &options, None);
    assert!(more > 0);
}

/// The same with one of the runs of each story, and without the globals of its blocks.
#[test]
#[ignore = "needs fixturecache fetch tests/stories.toml"]
fn needs_are_what_goes_without_the_assumption_in_published_stories() {
    let manifest = std::fs::read_to_string("tests/stories.toml").unwrap();
    let ids = manifest.lines();
    let ids = ids.filter_map(|l| l.strip_prefix("[fixtures.")?.strip_suffix(']'));
    let all: Vec<_> = ids.enumerate().collect();
    all.into_par_iter().progress().for_each(|(n, id)| {
        let story = Story::new(std::fs::read(play::cached(id)).unwrap()).unwrap();
        println!("{id}: {:?}", needs_hold(id, &story, "", Some(n)));
    });
}

#[test]
fn facts_for_faulting_targets() {
    for seed in [775, 1099, 1205] {
        let story = Story::new(make::random_story(3 + (seed % 6) as u8, seed)).unwrap();
        let text = Module::new(&story, &[], true).text;
        let file = run(&text, "globals=true", false).1;
        dezorkify::Facts::read(&file, &story).unwrap();
    }
}

#[test]
fn versions_through_a_deep_dominator_tree() {
    let mut program = String::from(
        "module attributes {z.version = 3 : i32, z.entry = @start,
          z.bytes = dense<[3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0]> : tensor<14xi8>} {
         func.func @start() -> i16 {
           %x0 = arith.constant 7 : i16
           z.set 16, %x0\n",
    );
    let blocks = 8000;
    for i in 1..=blocks {
        program.push_str(&format!(
            "cf.br ^b{i}(%x{} : i16)\n^b{i}(%x{i}: i16):\n",
            i - 1
        ));
    }
    program.push_str(&format!(
        "%g = z.get 16\n%r = arith.addi %x{blocks}, %g : i16\nreturn %r : i16\n}}\n}}\n"
    ));
    let mut file = tempfile::NamedTempFile::new_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    file.write_all(program.as_bytes()).unwrap();
    let result = output(
        mlir_opt()
            .arg(file.path())
            .arg("--pass-pipeline=builtin.module(z-analyze{globals=true})"),
    );
    let text = String::from_utf8(result).unwrap();
    assert!(
        text.lines()
            .any(|line| line.contains("return") && line.contains("z.in = [#z.numbers<14>]"))
    );
}

#[test]
fn counted_records_from_property_tables() {
    let mut bytes = vec![0u8; 512];
    (bytes[0], bytes[11]) = (3, 64);
    bytes[12..14].copy_from_slice(&416u16.to_be_bytes());
    bytes[14..16].copy_from_slice(&512u16.to_be_bytes());
    let mut values = Vec::new();
    for i in 0..20 {
        let field = 126 + i * 9 + 7;
        let properties = 126 + 20 * 9 + i * 5;
        bytes[field..field + 2].copy_from_slice(&(properties as u16).to_be_bytes());
        if i == 9 {
            bytes[properties + 1] = 38;
            continue;
        }
        let base = bytes.len() as u16;
        bytes[properties + 1] = 37;
        bytes[properties + 2..properties + 4].copy_from_slice(&base.to_be_bytes());
        let count = 1 + i as u16;
        bytes.extend(count.to_be_bytes());
        for _ in 0..count {
            let value = 3 * values.len() as u16 + 1;
            values.push(value.to_string());
            bytes.extend([0, 0]);
            bytes.extend(value.to_be_bytes());
        }
    }
    let text = format!(
        "module attributes {{z.entry = @start, z.version = 3 : i32,
          z.dynamic_end = 512 : i32,
          z.bytes = dense<{bytes:?}> : tensor<{}xi8>}} {{
         func.func @start() -> i16 {{
           %zero = arith.constant 0 : i16
           %target = arith.constant 10 : i16
           %action = arith.constant 6 : i16
           %frame = arith.constant 450 : i16
           %five = arith.constant 5 : i16
           %n = arith.constant 20 : i16
           %object = z.random %n
           %probe = z.prop %object[%five]
           %has = arith.cmpi ne, %probe, %zero : i16
           cf.cond_br %has, ^begin, ^missing
         ^begin:
           %direct = func.call @walk(%object, %frame) : (i16, i16) -> i16
           cf.br ^missing
         ^missing:
           %other = func.call @walk(%target, %zero) : (i16, i16) -> i16
           %result = z.prop %target[%action]
           return %result : i16
         }}
         func.func @walk(%object: i16, %frame: i16) -> i16 {{
           %zero = arith.constant 0 : i16
           %one = arith.constant 1 : i16
           %two = arith.constant 2 : i16
           %four = arith.constant 4 : i16
           %five = arith.constant 5 : i16
           %action = arith.constant 6 : i16
           %offset = arith.constant 7 : i16
           %target = arith.constant 10 : i16
           %base = z.prop %object[%five]
           %size = z.loadw %base[%zero]
           %first = arith.addi %base, %two : i16
           cf.br ^head(%size, %first : i16, i16)
         ^head(%left: i16, %ptr: i16):
           %mode = z.loadw %frame[%offset]
           %change = arith.cmpi eq, %mode, %zero : i16
           cf.cond_br %change, ^write, ^same
         ^same:
           %previous = z.get 16
           %sameObject = arith.cmpi eq, %previous, %object : i16
           cf.cond_br %sameObject, ^compare, ^step
         ^compare:
           %old = z.prop %target[%action]
           %candidate = z.loadw %ptr[%one]
           %equal = arith.cmpi eq, %old, %candidate : i16
           cf.cond_br %equal, ^write, ^step
         ^write:
           z.set 16, %object
           %value = z.loadw %ptr[%one]
           z.setprop %target[%action], %value
           cf.br ^step
         ^step:
           %advance = arith.addi %ptr, %four : i16
           %decr = arith.subi %left, %one : i16
           %more = arith.cmpi sgt, %decr, %zero : i16
           cf.cond_br %more, ^head(%decr, %advance : i16, i16), ^end
         ^end:
           return %zero : i16
         }}
         }}",
        bytes.len()
    );
    let expected = format!("z.in = [#z.numbers<0, {}>]", values.join(", "));
    let check = |source: &str, reverse, guarded| {
        let mut file = tempfile::NamedTempFile::new_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
        file.write_all(source.as_bytes()).unwrap();
        let pass =
            format!("--pass-pipeline=builtin.module(z-analyze{{reverse={reverse} closed=true}})");
        let result = output(mlir_opt().arg(file.path()).arg(pass));
        let text = String::from_utf8(result).unwrap();
        let last = text.lines().find(|line| line.contains("return")).unwrap();
        if guarded {
            assert!(last.contains(&expected), "{last}");
        } else {
            assert!(!last.contains("z.in"), "{last}");
        }
    };
    check(&text, false, true);
    check(&text, true, true);
    let bridge = text.replace(
        "cf.cond_br %more, ^head(%decr, %advance : i16, i16), ^end",
        "cf.cond_br %more, ^again, ^end\n^again:\ncf.br ^head(%decr, %advance : i16, i16)",
    );
    check(&bridge, false, true);
    let direct = text
        .replace(
            "%other = func.call @walk(%target, %zero) : (i16, i16) -> i16",
            "",
        )
        .replace("z.set 16, %object", "z.set 16, %zero");
    check(&direct, false, true);
    check(
        &text.replace("z.set 16, %object", "z.set 16, %zero"),
        false,
        false,
    );
    check(
        &text.replace("@walk(%target, %zero)", "@walk(%target, %frame)"),
        false,
        false,
    );
    check(
        &text.replace("eq, %old, %candidate", "ne, %old, %candidate"),
        false,
        false,
    );
    check(
        &text.replace("cf.cond_br %has, ^begin, ^missing", "cf.br ^begin"),
        false,
        false,
    );
}
