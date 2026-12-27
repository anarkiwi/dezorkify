//! The facts that the analysis of the plugin writes to p-code, read back from its text.
#![allow(dead_code)]
use std::{
    collections::{HashMap, HashSet},
    str::FromStr,
};

pub const DATA: u32 = 1 << 16;

/// What a value can be.
#[derive(Clone, Debug, PartialEq)]
pub enum Known {
    Any,
    /// In order. As an address that a base comes from, one that is `DATA` plus a number is the data
    /// of the properties with that number.
    Numbers(Vec<i32>),
    Range {
        low: i16,
        high: i16,
        step: i32,
    },
}

impl Known {
    pub fn has(&self, value: u16) -> bool {
        let value = value as i16;
        match self {
            Known::Any => true,
            Known::Numbers(all) => all.binary_search(&value.into()).is_ok(),
            &Known::Range { low, high, step } => {
                (low..=high).contains(&value) && (i32::from(value) - i32::from(low)) % step == 0
            }
        }
    }

    /// Whether all values of another fact are in this one.
    pub fn holds(&self, other: &Known) -> bool {
        match (self, other) {
            (Known::Any, _) => true,
            (_, Known::Any) => false,
            _ => self == other || other.values().into_iter().all(|value| self.has(value)),
        }
    }

    /// All values.
    pub fn values(&self) -> Vec<u16> {
        match self {
            Known::Any => (0..=u16::MAX).collect(),
            Known::Numbers(all) => all.iter().map(|&n| n as u16).collect(),
            &Known::Range { low, high, step } => (low.into()..=i32::from(high))
                .step_by(step as usize)
                .map(|n| n as u16)
                .collect(),
        }
    }
}

/// What was found of an operation.
#[derive(Clone, Debug, Default)]
pub struct Fact {
    /// The operation without its dialect if that is `func`.
    pub name: String,
    /// The number of a constant or of a global.
    pub number: Option<i64>,
    /// Its operands and results. Those at the end can be missing, and can be anything.
    pub operands: Vec<Known>,
    pub results: Vec<Known>,
    pub assumes: Vec<String>,
    /// All routines that a dispatch can go to, if they are known.
    pub targets: Option<HashSet<String>>,
    /// For each operand that is the base of a table, the addresses that it comes from: of what the
    /// facts say is read there, and of what is written there without a known end.
    pub from: Vec<Known>,
    pub apart: Vec<Known>,
    /// The globals before it, if the text has them there.
    pub globals: Vec<Known>,
    /// Whether no run comes to it.
    pub never: bool,
    /// Which assumptions the facts of the operands and results need, and then those of the targets, or
    /// only that of `never`. The same of the globals.
    pub needs: Vec<u8>,
    pub needs_globals: Vec<u8>,
}

#[derive(Default)]
pub struct Facts {
    /// The operations of each routine in order.
    pub routines: HashMap<String, Vec<Fact>>,
    /// All assumptions that any fact rests on.
    pub assumes: Vec<String>,
    /// Those that are left and used if one is left out, or all but `FOUND`.
    pub without: Vec<(String, Vec<String>)>,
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

fn without(line: &str) -> Vec<(String, Vec<String>)> {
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
    all.map(|one| one.parse().unwrap()).collect()
}

/// The routines of a dispatch that has all of them.
fn targets(line: &str) -> Option<HashSet<String>> {
    let (_, rest) = line.split_once("z.dispatch ")?.1.split_once(") [")?;
    let all = rest.split_once("] complete")?.0.split(", ");
    let all = all.filter_map(|name| name.strip_prefix('@'));
    Some(all.map(String::from).collect())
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
    /// Read text that was printed with `--mlir-print-local-scope`.
    pub fn read(text: &str) -> Facts {
        let mut lines = text.lines();
        let first = lines.next().unwrap();
        let mut facts = Facts {
            assumes: words(first),
            without: without(first),
            ..Facts::default()
        };
        let (mut routine, mut never) = (String::new(), false);
        for line in lines.map(str::trim_start) {
            if let Some(rest) = line.strip_prefix("func.func @") {
                routine = rest.split_once('(').unwrap().0.into();
                facts.routines.insert(routine.clone(), Vec::new());
            }
            // A block has a label, except for the first one.
            if line.starts_with('^') || line.starts_with("func.func") {
                never = false;
                continue;
            }
            let operation = match line.split_once(" = ") {
                Some((_, operation)) if line.starts_with('%') => operation,
                _ => line,
            };
            let (name, rest) = operation.split_once(' ').unwrap_or((operation, ""));
            if name.is_empty() || name.starts_with('}') {
                continue;
            }
            // No run comes to the rest of the block.
            never |= line.contains("{z.never") || line.contains(", z.never");
            // A constant has its attributes first.
            let after = rest.split_once("} ").filter(|_| rest.starts_with('{'));
            let first = after.map_or(rest, |(_, number)| number);
            let first = first.split([' ', ',']).next().unwrap();
            let fact = Fact {
                name: name.trim_start_matches("func.").into(),
                number: first.parse().ok(),
                operands: known(line, "z.in"),
                results: known(line, "z.out"),
                assumes: words(line),
                targets: targets(line),
                from: known(line, "z.from"),
                apart: known(line, "z.apart"),
                globals: known(line, "z.globals"),
                never,
                needs: bytes(line, "z.needs"),
                needs_globals: bytes(line, "z.needs_globals"),
            };
            facts.routines.get_mut(&routine).unwrap().push(fact);
        }
        facts
    }
}
