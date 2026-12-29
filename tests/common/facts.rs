//! The facts of a story as the tests use them, from the file of the plugin, or from its text.
#![allow(dead_code)]
pub use dezorkify::Known;
use dezorkify::{Needs, Operation, Story, TableEnd, Value};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    str::FromStr,
};

pub const DATA: u32 = Known::DATA as u32;

/// The assumptions that the analysis can go without, in the order of their bits in what a fact needs.
pub const ASSUMPTIONS: [&str; 7] = [
    "TABLES",
    "BOUNDS",
    "NAMED",
    "INTERRUPT",
    "REFERRED",
    "FOUND",
    "NEXT",
];
/// The bit of what is found without any of them but `FOUND`.
pub const PROVEN: u8 = 1 << ASSUMPTIONS.len();

/// What the facts of an operation need, if that was asked for. What can be anything has none.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Needed {
    pub operands: Vec<Option<u8>>,
    pub results: Vec<Option<u8>>,
    pub globals: Vec<Option<u8>>,
    /// Of `never`, or of the targets if they are known.
    pub own: Option<u8>,
}

/// What was found of an operation.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Fact {
    pub name: String,
    /// They are empty if all can be anything.
    pub operands: Vec<Known>,
    pub results: Vec<Known>,
    pub assumes: Vec<String>,
    /// The addresses of all routines that a dispatch can go to, if they are known.
    pub targets: Option<Vec<u32>>,
    /// For each operand that is the base of a table, the addresses that it comes from: of what the
    /// facts say is read there, and of what is written there without a known end.
    pub from: Vec<Known>,
    pub apart: Vec<Known>,
    /// The tables that an access goes to and can leave.
    pub ends: Vec<TableEnd>,
    pub start_address: Option<u16>,
    /// The globals before it, if it has them.
    pub globals: Vec<Known>,
    /// Whether no run comes to it.
    pub never: bool,
    pub needs: Needed,
}

/// The routine and the instruction of an operation, and its place there without constants.
pub type Key = (Option<u32>, u32, u32);

#[derive(Default)]
pub struct Facts {
    pub all: BTreeMap<Key, Fact>,
    /// All assumptions that any fact rests on.
    pub assumes: Vec<String>,
    /// Those that are left and used if one is left out, or all but `FOUND`.
    pub without: BTreeMap<String, Vec<String>>,
}

fn bits(needs: &Needs) -> u8 {
    let bit = |name: &String| 1 << ASSUMPTIONS.iter().position(|a| a == name).unwrap();
    let all: u8 = needs.assumptions.iter().map(bit).sum();
    all | if needs.proven { PROVEN } else { 0 }
}

impl From<Operation<'_>> for Fact {
    fn from(operation: Operation) -> Fact {
        let known = |all: &[&Value]| all.iter().map(|v| v.known.clone()).collect();
        let needs = |all: &[&Value]| all.iter().map(|v| v.needs.as_deref().map(bits)).collect();
        let (operands, results) = (operation.operands(), operation.results());
        let globals: Vec<_> = (16..=255).map_while(|n| operation.global(n)).collect();
        Fact {
            name: operation.name().into(),
            operands: known(&operands),
            results: known(&results),
            assumes: operation.assumes().to_vec(),
            targets: operation.targets().map(<[u32]>::to_vec),
            from: known(&operation.from()),
            apart: known(&operation.apart()),
            ends: operation.ends().to_vec(),
            start_address: operation.start_address(),
            globals: known(&globals),
            never: operation.never(),
            needs: Needed {
                operands: needs(&operands),
                results: needs(&results),
                globals: needs(&globals),
                own: operation.needs().map(bits),
            },
        }
    }
}

/// The text of an attribute that is a list.
fn list<'a>(line: &'a str, name: &str) -> &'a str {
    let found = line.split_once(&format!("{name} = ["));
    found.map_or("", |(_, rest)| rest.split_once(']').unwrap().0)
}

fn names(list: &str) -> Vec<String> {
    let all = list.split(", ").filter(|w| !w.is_empty());
    all.map(|word| word.trim_matches('"').into()).collect()
}

fn words(line: &str) -> Vec<String> {
    names(list(line, "z.assumes"))
}

fn without(line: &str) -> BTreeMap<String, Vec<String>> {
    let found = line.split_once("z.without = {");
    let all = found.map_or("", |(_, rest)| rest.split_once('}').unwrap().0);
    let all = all.split("], ").filter(|one| !one.is_empty());
    all.map(|one| {
        let (name, used) = one.split_once(" = [").unwrap();
        (name.into(), names(used.trim_end_matches(']')))
    })
    .collect()
}

/// A row of bytes.
fn bytes(line: &str, name: &str) -> Vec<u8> {
    let found = line.split_once(&format!("{name} = array<i8: "));
    let all = found.map_or("", |(_, rest)| rest.split_once('>').unwrap().0);
    let all = all.split(", ").filter(|one| !one.is_empty());
    all.map(|one| one.parse::<i8>().unwrap() as u8).collect()
}

fn ends(line: &str) -> Vec<TableEnd> {
    let all = list(line, "z.ends").split("#z.end<").skip(1);
    all.map(|one| {
        let (why, rest) = one.split_once(' ').unwrap();
        let numbers = rest.split(|c: char| !c.is_ascii_digit());
        let mut numbers = numbers.filter_map(|n| n.parse().ok());
        let [start, end, least, most] = std::array::from_fn(|_| numbers.next().unwrap());
        let why = why.into();
        TableEnd {
            why,
            start,
            end,
            least,
            most,
            others: Default::default(),
        }
    })
    .collect()
}

/// The addresses of the routines of a dispatch that has all of them.
fn targets(line: &str) -> Option<Vec<u32>> {
    let (_, rest) = line.split_once("z.dispatch ")?.1.split_once(") [")?;
    let all = rest.split_once("] complete")?.0.split(", ");
    let all = all.filter_map(|name| address(name.strip_prefix('@')?));
    let mut all: Vec<u32> = all.collect();
    all.sort_unstable();
    Some(all)
}

/// The address of a routine by its name. The code that a story starts with has none.
fn address(name: &str) -> Option<u32> {
    u32::from_str_radix(name.strip_prefix('r')?, 16).ok()
}

/// The needs of some values. What can be anything has the bit of what needs nothing.
fn needed(all: &[Known], bytes: &[u8]) -> Vec<Option<u8>> {
    let of = |(known, &byte): (&Known, &u8)| {
        assert!(*known != Known::Any || byte == PROVEN);
        (*known != Known::Any).then_some(byte)
    };
    match bytes.is_empty() {
        true => vec![None; all.len()],
        false => all.iter().zip(bytes).map(of).collect(),
    }
}

fn known(line: &str, name: &str) -> Vec<Known> {
    fn number<T: FromStr>(text: &str) -> T {
        text.parse().ok().unwrap()
    }
    let mut rest = list(line, name);
    let mut all = Vec::new();
    while !rest.is_empty() {
        let (one, after) = match rest.strip_prefix("unit") {
            Some(after) => (Known::Any, after),
            None => {
                let (text, after) = rest.split_once('>').unwrap();
                let one = match text.split_once('<').unwrap() {
                    ("#z.numbers", all) => Known::Numbers(all.split(", ").map(number).collect()),
                    ("#z.range", range) => {
                        let (low, range) = range.split_once(" to ").unwrap();
                        let (high, step) = range.split_once(" by ").unwrap();
                        let (low, high, step) = (number(low), number(high), number(step));
                        Known::Range { low, high, step }
                    }
                    (other, _) => panic!("{other} is no fact"),
                };
                (one, after)
            }
        };
        all.push(one);
        rest = after.strip_prefix(", ").unwrap_or(after);
    }
    all
}

impl Facts {
    /// Read the file of the plugin.
    pub fn read(file: &[u8], story: &Story) -> Facts {
        let facts = dezorkify::Facts::read(file, story).unwrap();
        assert!(facts.about.unknown.is_empty());
        let key = |o: &Operation| (o.routine, o.pc, o.number);
        let all: BTreeMap<Key, Fact> = facts.operations().map(|o| (key(&o), o.into())).collect();
        assert_eq!(
            all.len(),
            facts.operations().count(),
            "a key is twice there"
        );
        Facts {
            all,
            assumes: facts.about.assumes,
            without: facts.about.without,
        }
    }

    /// Read text that was printed with `--mlir-print-local-scope`. Also returns the operations that
    /// no run comes to because of one before them in their block.
    pub fn read_text(text: &str) -> (Facts, HashSet<Key>) {
        let mut lines = text.lines();
        let first = lines.next().unwrap();
        let mut facts = Facts {
            assumes: words(first),
            without: without(first),
            ..Facts::default()
        };
        let mut after = HashSet::new();
        let mut numbers: HashMap<u32, u32> = HashMap::new();
        let (mut routine, mut never, mut own) = (None, false, None);
        // The globals at a constant are those at the operation after it.
        let (mut globals, mut needs_globals) = (Vec::new(), Vec::new());
        for line in lines.map(str::trim_start) {
            if let Some(rest) = line.strip_prefix("func.func @") {
                routine = address(rest.split_once('(').unwrap().0);
                numbers.clear();
            }
            // A block has a label, except for the first one.
            if line.starts_with('^') || line.starts_with("func.func") {
                (never, own) = (false, None);
                continue;
            }
            let operation = match line.split_once(" = ") {
                Some((_, operation)) if line.starts_with('%') => operation,
                _ => line,
            };
            let name = operation.split(' ').next().unwrap();
            if name.is_empty() || name.starts_with('}') {
                continue;
            }
            if line.contains("z.globals = ") {
                globals = known(line, "z.globals");
                needs_globals = needed(&globals, &bytes(line, "z.needs_globals"));
            }
            let mut needs = bytes(line, "z.needs");
            let follows = never;
            if line.contains("{z.never") || line.contains(", z.never") {
                (never, own) = (true, needs.pop());
            }
            if ["arith.constant", "ub.poison"].contains(&name) {
                continue;
            }
            let targets = targets(line);
            let of_targets = needs.pop_if(|_| name == "z.dispatch");
            let (operands, results) = (known(line, "z.in"), known(line, "z.out"));
            // A list is absent if all of it can be anything.
            let all = needs.len();
            let first = &needs[..operands.len().min(all)];
            let last = &needs[all - results.len().min(all)..];
            assert!(operands.is_empty() || results.is_empty() || first.len() + last.len() == all);
            let needs = Needed {
                operands: needed(&operands, first),
                results: needed(&results, last),
                globals: std::mem::take(&mut needs_globals),
                own: match never {
                    true => own,
                    false => of_targets.filter(|_| targets.is_some()),
                },
            };
            let (_, location) = line.rsplit_once(" loc(\"story\":").unwrap();
            let pc = location.split_once(':').unwrap().0.parse().unwrap();
            let number = numbers.entry(pc).or_default();
            let key = (routine, pc, *number);
            *number += 1;
            let func = if name.contains('.') { "" } else { "func." };
            let fact = Fact {
                name: format!("{func}{name}"),
                operands,
                results,
                assumes: words(line),
                targets,
                from: known(line, "z.from"),
                apart: known(line, "z.apart"),
                ends: ends(line),
                start_address: line
                    .split_once("z.start_address = ")
                    .map(|(_, value)| value.split_whitespace().next().unwrap().parse().unwrap()),
                globals: std::mem::take(&mut globals),
                never,
                needs,
            };
            if follows {
                after.insert(key);
            }
            facts.all.insert(key, fact);
        }
        (facts, after)
    }
}
