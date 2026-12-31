//! What the analysis of p-code found, read from its file (docs/facts.md).
use crate::{Disassembly, Op, Story, pcode};
use serde::{Deserialize, Serialize, Serializer};
use serde_json::{Value as Json, from_slice};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    ops::Range,
    sync::Arc,
};
use thiserror::Error as ThisError;

/// The version of the format that is read. A file with another major version is refused.
const VERSION: [u32; 2] = [1, 5];
/// Variables from this one are globals.
const FIRST_GLOBAL: u8 = 16;
const GLOBALS: usize = 256 - FIRST_GLOBAL as usize;

/// Why a file of facts is refused.
#[derive(Debug, ThisError)]
pub enum FactsError {
    #[error("this is no file of facts: {0}")]
    Json(#[from] serde_json::Error),
    #[error("the facts have version {}.{}, and only {}.x is read", .0[0], .0[1], VERSION[0])]
    Version([u32; 2]),
    #[error("the facts are of another story, release {} serial {:?}", .0.release, .0.serial)]
    Story(Box<Identity>),
    #[error("the facts are damaged: {0}")]
    Damaged(String),
}

/// Attributes that this version does not know, by their names.
pub type Others = BTreeMap<String, Json>;

/// The story that the facts are of.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Identity {
    /// Of the whole file, in hexadecimal digits.
    pub sha256: String,
    pub release: u16,
    pub serial: String,
    /// That in the header.
    pub checksum: u16,
    #[serde(flatten)]
    pub others: Others,
}

/// What the analysis was told.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Told {
    /// The assumptions that it was free to make.
    pub assume: Vec<String>,
    /// The instructions of which nothing is assumed.
    pub open: Vec<u32>,
    /// Whether the file has the globals at each block, and what each fact needs.
    pub globals: bool,
    pub basis: bool,
    #[serde(flatten)]
    pub others: Others,
}

/// What a value can be.
#[derive(Clone, Debug, PartialEq)]
pub enum Known {
    Any,
    /// In order. In `Operation::from` and `Operation::apart`, `Known::DATA` plus a number is the
    /// data of the properties with that number.
    Numbers(Vec<i32>),
    /// The numbers from the least one in steps.
    Range {
        low: i16,
        high: i16,
        step: i32,
    },
}

impl Known {
    pub const DATA: i32 = 1 << 16;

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

impl fmt::Display for Known {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Known::Any => write!(f, "anything"),
            Known::Numbers(all) => {
                let names = all.iter().map(|n| match n - Known::DATA {
                    property @ 0.. => format!("data of property {property}"),
                    _ => n.to_string(),
                });
                write!(f, "{}", names.collect::<Vec<_>>().join(", "))
            }
            Known::Range { low, high, step: 1 } => write!(f, "{low} to {high}"),
            Known::Range { low, high, step } => write!(f, "{low} to {high} by {step}"),
        }
    }
}

/// The basis of one fact (docs/pcode.md).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Needs {
    /// The assumptions without which it is not found, in the names of the file.
    pub assumptions: Vec<String>,
    /// Whether it rests on nothing but `LEGAL` and those. If not, it can need one of several more.
    pub proven: bool,
    #[serde(flatten)]
    pub others: Others,
}

impl fmt::Display for Needs {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let mut all: Vec<&str> = self.assumptions.iter().map(String::as_str).collect();
        match (self.proven, all.is_empty()) {
            (true, true) => all.push("nothing"),
            (false, true) => all.push("one of several assumptions"),
            _ => {}
        }
        all.extend(self.others.keys().map(String::as_str));
        write!(f, "needs {}", all.join(", "))
    }
}

/// What a value can be, and what that needs. The needs are absent if the analysis did not look for
/// them, for what can be anything, and for the addresses that a base comes from.
#[derive(Clone, Debug, PartialEq)]
pub struct Value {
    pub known: Known,
    pub needs: Option<Arc<Needs>>,
}

impl Serialize for Value {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        struct Shown<'a> {
            #[serde(skip_serializing_if = "Option::is_none")]
            numbers: Option<&'a [i32]>,
            #[serde(skip_serializing_if = "Option::is_none")]
            range: Option<[i32; 3]>,
            #[serde(skip_serializing_if = "Option::is_none")]
            needs: Option<&'a Needs>,
        }
        let (numbers, range) = match &self.known {
            Known::Any => (None, None),
            Known::Numbers(all) => (Some(&all[..]), None),
            &Known::Range { low, high, step } => (None, Some([low.into(), high.into(), step])),
        };
        let needs = self.needs.as_deref();
        Shown {
            numbers,
            range,
            needs,
        }
        .serialize(s)
    }
}

impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{}", self.known)?;
        match &self.needs {
            Some(needs) => write!(f, " ({needs})"),
            None => Ok(()),
        }
    }
}

/// A table that an access is assumed to stay in, and why it ends where it does (docs/pcode.md).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TableEnd {
    /// `length`, `format`, `next` or `family`, or what a newer version has.
    pub why: String,
    pub start: u32,
    /// The address after the last byte, and the least and the most that it can be.
    pub end: u32,
    pub least: u32,
    pub most: u32,
    #[serde(flatten)]
    pub others: Others,
}

impl fmt::Display for TableEnd {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let Self {
            why,
            start,
            end,
            least,
            most,
            ..
        } = self;
        write!(f, "{start} to {end} by {why}, or {least} to {most}")
    }
}

/// A value in the file.
#[derive(Deserialize)]
struct Entry {
    numbers: Option<Vec<i32>>,
    range: Option<[i32; 3]>,
    needs: Option<usize>,
    #[serde(flatten)]
    others: Others,
}

/// What was found of an operation, by the numbers of the values.
#[derive(Deserialize)]
struct Fact {
    name: String,
    #[serde(default)]
    never: bool,
    #[serde(default, rename = "in")]
    operands: Vec<u32>,
    #[serde(default, rename = "out")]
    results: Vec<u32>,
    #[serde(default)]
    from: Vec<u32>,
    #[serde(default)]
    apart: Vec<u32>,
    #[serde(default)]
    ends: Vec<TableEnd>,
    start_address: Option<u16>,
    targets: Option<Vec<u32>>,
    needs: Option<usize>,
    #[serde(default)]
    assumes: Vec<String>,
    #[serde(flatten)]
    others: Others,
}

#[derive(Deserialize)]
struct Routine {
    address: Option<u32>,
    /// The address of each instruction, and the facts of its operations.
    code: Vec<Vec<u32>>,
    #[serde(default)]
    flow: Vec<Vec<u32>>,
    arity: Option<usize>,
    #[serde(default)]
    checked: usize,
    #[serde(default)]
    irreducible: bool,
    #[serde(default)]
    frame: Vec<FrameSite>,
    #[serde(default)]
    string_bounds: Vec<[u32; 3]>,
    #[serde(default)]
    checked_loads: Vec<[u32; 3]>,
    #[serde(default)]
    selects: Vec<[u32; 4]>,
    #[serde(default)]
    load_bases: Vec<u32>,
    #[serde(flatten)]
    others: Others,
}

#[derive(Default, Deserialize)]
struct Globals {
    /// The operations with globals before them.
    blocks: Vec<u32>,
    /// For each global, places in `blocks` with the value from there on, one after the other.
    columns: Vec<Vec<u32>>,
    #[serde(flatten)]
    others: Others,
}

/// The interpretation of a word at its original byte address.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Routine,
    Text,
    Table,
    Conflict,
}

/// Byte offsets of an initializer read. The high endpoint is inclusive.
#[derive(Debug, Deserialize, Serialize)]
pub struct ReadSpan {
    pub low: u32,
    pub high: u32,
    pub step: u32,
    pub width: u32,
}

impl ReadSpan {
    fn reads_word(&self, address: u32) -> bool {
        self.width == 2
            && self.high < u32::from(u16::MAX)
            && (self.low..=self.high).contains(&address)
            && if self.step == 0 {
                self.low == self.high
            } else {
                (address - self.low).is_multiple_of(self.step)
            }
    }
}

#[derive(Debug, Deserialize, Serialize)]
pub struct Origin {
    pub routine: Option<u32>,
    pub pc: u32,
    pub ordinal: u32,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub span: Option<ReadSpan>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub demand: Option<u32>,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct Initializer {
    pub address: u32,
    pub word: u16,
    pub role: Role,
    pub sources: Vec<Origin>,
    #[serde(default)]
    pub reasons: Vec<String>,
    needs: Option<usize>,
}

#[derive(Deserialize)]
pub(crate) struct Callback {
    pub sites: Vec<(u32, usize, u16)>,
    pub witnesses: Vec<u16>,
}

#[derive(Deserialize)]
struct File {
    #[serde(rename = "version")]
    _version: [u32; 2],
    dezorkify: String,
    story: Identity,
    options: Told,
    assumes: Vec<String>,
    #[serde(default)]
    without: BTreeMap<String, Vec<String>>,
    needs: Vec<Needs>,
    values: Vec<Entry>,
    facts: Vec<Fact>,
    routines: Vec<Routine>,
    #[serde(default)]
    roles: Vec<Initializer>,
    #[serde(default)]
    callbacks: Vec<Callback>,
    #[serde(default)]
    types: Vec<(String, u32, i32, u8)>,
    #[serde(default)]
    globals: Globals,
    #[serde(flatten)]
    others: Others,
}

/// An instruction in one routine.
struct Place {
    pc: u32,
    routine: Option<u32>,
    operations: Range<u32>,
}

/// What all facts of a file have in common.
#[derive(Clone, Debug, Serialize)]
pub struct About {
    pub version: [u32; 2],
    /// The version of dezorkify that lifted the story.
    pub dezorkify: String,
    pub story: Identity,
    pub options: Told,
    /// All assumptions that any fact rests on. Nothing is known if there are none.
    pub assumes: Vec<String>,
    /// What a run rests on that left out one assumption, or with `ALL` all but `FOUND`. A fact that
    /// does not need an assumption rests on what is here for it.
    pub without: BTreeMap<String, Vec<String>>,
    /// The attributes of a newer minor version that are not read, by where they are. All other facts
    /// hold without them.
    pub unknown: Vec<String>,
}

#[derive(Deserialize)]
pub(crate) struct FrameSite {
    pc: u32,
    pub live: u16,
    pub ordered: bool,
    pub unused_result: bool,
    pub pops: usize,
    pub alternatives: u8,
    pub inputs: Vec<u32>,
    pub required: bool,
    pub explicit_stack: bool,
    pub users: Vec<u32>,
}

pub(crate) struct Frame {
    pub checked: usize,
    pub irreducible: bool,
    pub sites: BTreeMap<u32, FrameSite>,
    pub checked_loads: Vec<[u32; 3]>,
    pub selects: Vec<[u32; 4]>,
    pub load_bases: Vec<u32>,
}

/// The facts of a story.
pub struct Facts {
    pub about: About,
    /// Instruction ranges in file order for routines with operations.
    pub(crate) routines: BTreeMap<Option<u32>, Range<usize>>,
    pub(crate) callbacks: Vec<Callback>,
    pub(crate) types: Vec<(String, u32, i32, u8)>,
    pub(crate) flow: BTreeMap<Option<u32>, Vec<Vec<u32>>>,
    pub(crate) frames: BTreeMap<Option<u32>, Frame>,
    pub(crate) string_bounds: Vec<[u32; 3]>,
    pub(crate) arities: BTreeMap<u32, usize>,
    roles: Vec<Initializer>,
    values: Vec<Value>,
    needs: Vec<Arc<Needs>>,
    facts: Vec<Fact>,
    /// In the order of the file.
    places: Vec<Place>,
    /// The places in order of address.
    by_address: Vec<u32>,
    /// The fact of each operation.
    operations: Vec<u32>,
    blocks: Vec<u32>,
    columns: Vec<Vec<[u32; 2]>>,
}

/// An error unless something holds.
fn check(good: bool, wrong: impl FnOnce() -> String) -> Result<(), FactsError> {
    match good {
        true => Ok(()),
        false => Err(FactsError::Damaged(wrong())),
    }
}

/// Whether each is greater than the one before.
fn ascends<T: Ord>(all: impl Iterator<Item = T> + Clone) -> bool {
    let next = all.clone().skip(1);
    all.zip(next).all(|(a, b)| a < b)
}

/// Whether what is known can be of a value, and not only of the addresses that one comes from.
fn is_value(value: &Value) -> bool {
    match &value.known {
        Known::Numbers(all) => all[all.len() - 1] <= i16::MAX.into(),
        _ => true,
    }
}

impl Entry {
    fn value(self, number: usize, needs: &[Arc<Needs>]) -> Result<Value, FactsError> {
        let wrong = || format!("value {number} is none");
        let known = match (self.numbers, self.range) {
            (None, None) => Known::Any,
            (Some(all), None) => {
                let ends = i32::from(i16::MIN)..=Known::DATA + 0xffff;
                let good = !all.is_empty() && all.iter().all(|n| ends.contains(n));
                check(good && ascends(all.iter()), wrong)?;
                Known::Numbers(all)
            }
            (None, Some([low, high, step])) => {
                let (Ok(low), Ok(high)) = (low.try_into(), high.try_into()) else {
                    return Err(FactsError::Damaged(wrong()));
                };
                check(low <= high && step > 0, wrong)?;
                Known::Range { low, high, step }
            }
            _ => return Err(FactsError::Damaged(wrong())),
        };
        let needs = self.needs.map(|n| needs.get(n).cloned().ok_or(n));
        let needs = needs.transpose();
        let needs = needs.map_err(|n| FactsError::Damaged(format!("there are no needs {n}")))?;
        Ok(Value { known, needs })
    }
}

impl Fact {
    fn check(&self, number: usize, values: &[Value], needs: usize) -> Result<(), FactsError> {
        let in_table = |&n: &u32| values.get(n as usize);
        let mut own = self.operands.iter().chain(&self.results);
        let mut bases = self.from.iter().chain(&self.apart);
        let good = own.all(|n| in_table(n).is_some_and(is_value))
            && bases.all(|n| in_table(n).is_some())
            && self.needs.is_none_or(|n| n < needs)
            && self.start_address.is_none_or(|at| {
                !self.never
                    && match self.name.as_str() {
                        "z.loadw" | "z.storew" => at < u16::MAX,
                        "z.loadb" | "z.storeb" => true,
                        _ => false,
                    }
            })
            && self.ends.iter().all(|table| table.start < table.end)
            && self.targets.as_ref().is_none_or(|all| ascends(all.iter()));
        check(good, || format!("fact {number} is none"))
    }
}

impl Facts {
    /// Read a file of facts, which has to be of the story.
    pub fn read(bytes: &[u8], story: &Story) -> Result<Facts, FactsError> {
        #[derive(Deserialize)]
        struct Head {
            version: [u32; 2],
        }
        let Head { version } = from_slice(bytes)?;
        if version[0] != VERSION[0] {
            return Err(FactsError::Version(version));
        }
        let file: File = from_slice(bytes)?;
        if file.story.sha256 != story.sha256() {
            return Err(FactsError::Story(Box::new(file.story)));
        }
        let unknown = file.unknown();
        check(version[1] > VERSION[1] || unknown.is_empty(), || {
            format!(
                "version {}.{} has no {}",
                version[0], version[1], unknown[0]
            )
        })?;

        let needs: Vec<_> = file.needs.into_iter().map(Arc::new).collect();
        let values = file.values.into_iter().enumerate();
        let values: Vec<_> = values
            .map(|(n, entry)| entry.value(n, &needs))
            .collect::<Result<_, _>>()?;
        for (number, fact) in file.facts.iter().enumerate() {
            fact.check(number, &values, needs.len())?;
        }

        let (mut places, mut operations) = (Vec::new(), Vec::new());
        let mut routines = BTreeMap::new();
        let mut flow = BTreeMap::new();
        let mut arities = BTreeMap::new();
        let mut frames = BTreeMap::new();
        let mut string_bounds = Vec::new();
        for Routine {
            address,
            code,
            flow: rows,
            arity,
            checked,
            irreducible,
            frame,
            string_bounds: bounds,
            checked_loads,
            selects,
            load_bases,
            ..
        } in file.routines
        {
            if !rows.is_empty() {
                check(rows.iter().all(|row| (2..=4).contains(&row.len())), || {
                    "invalid source control flow".into()
                })?;
                if version >= [1, 4] {
                    let count = frame.len();
                    let sites: BTreeMap<_, _> =
                        frame.into_iter().map(|site| (site.pc, site)).collect();
                    check(
                        checked <= 7
                            && count == sites.len()
                            && sites.len() == rows.len()
                            && selects.iter().all(|row| {
                                row.iter().all(|pc| sites.contains_key(pc))
                                    && row[1] < row[2].min(row[3])
                                    && row[2].max(row[3]) < row[0]
                            })
                            && checked_loads
                                .iter()
                                .all(|[pc, _, width]| sites.contains_key(pc) && *width <= 2)
                            && sites.iter().all(|(pc, s)| {
                                s.alternatives <= 3
                                    && s.pops <= 9
                                    && s.inputs.len() <= s.pops
                                    && s.inputs.iter().all(|p| p < pc && sites.contains_key(p))
                            })
                            && rows.iter().all(|row| sites.contains_key(&row[0]))
                            && bounds.iter().all(|b| sites.contains_key(&b[0])),
                        || "invalid MLIR source frame".into(),
                    )?;
                    frames.insert(
                        address,
                        Frame {
                            checked,
                            irreducible,
                            sites,
                            checked_loads,
                            selects,
                            load_bases,
                        },
                    );
                    string_bounds.extend(bounds);
                }
                flow.insert(address, rows);
            }
            if let (Some(target), Some(count)) = (address, arity) {
                check(count <= 7, || "invalid direct call arity".into())?;
                arities.insert(target, count);
            }
            let name = || address.map_or("the start".into(), |a| format!("routine {a:x}"));
            let range = places.len()..places.len() + code.len();
            check(routines.insert(address, range).is_none(), || {
                format!("{} is twice there", name())
            })?;
            let end = story.bytes().len() as u32;
            // The lifter gives a fault block the PC of the attempted fetch.
            let good = code.iter().all(|row| match row.as_slice() {
                [pc, _, ..] if *pc < end => true,
                [_, n] => file
                    .facts
                    .get(*n as usize)
                    .is_some_and(|f| f.name == "z.stop"),
                _ => false,
            });
            check(good && ascends(code.iter().map(|all| all[0])), || {
                format!("{} has wrong addresses", name())
            })?;
            for all in code {
                let from = operations.len() as u32;
                let good = all[1..].iter().all(|&n| (n as usize) < file.facts.len());
                check(good, || format!("there is no such fact at {:x}", all[0]))?;
                operations.extend(&all[1..]);
                places.push(Place {
                    pc: all[0],
                    routine: address,
                    operations: from..operations.len() as u32,
                });
            }
        }
        routines.retain(|_, range| range.start < range.end);
        let mut by_address: Vec<u32> = (0..places.len() as u32).collect();
        by_address.sort_by_key(|&n| places[n as usize].pc);

        let Globals {
            blocks, columns, ..
        } = file.globals;
        let count = if blocks.is_empty() { 0 } else { GLOBALS };
        let last = blocks
            .last()
            .is_none_or(|&n| (n as usize) < operations.len());
        check(
            columns.len() == count && last && ascends(blocks.iter()),
            || "the blocks of the globals are wrong".into(),
        )?;
        let columns = columns.into_iter().enumerate().map(|(global, column)| {
            let (pairs, rest) = column.as_chunks::<2>();
            let good = rest.is_empty()
                && pairs.first().is_some_and(|pair| pair[0] == 0)
                && pairs
                    .last()
                    .is_some_and(|pair| (pair[0] as usize) < blocks.len())
                && ascends(pairs.iter().map(|pair| pair[0]))
                && pairs
                    .iter()
                    .all(|pair| values.get(pair[1] as usize).is_some_and(is_value));
            check(good, || format!("global {global} is wrong"))?;
            Ok(pairs.to_vec())
        });
        let columns = columns.collect::<Result<_, FactsError>>()?;
        let about = About {
            version,
            dezorkify: file.dezorkify,
            story: file.story,
            options: file.options,
            assumes: file.assumes,
            without: file.without,
            unknown,
        };
        let mut roles = file.roles;
        roles.sort_unstable_by_key(|i| i.address);
        check(
            roles.windows(2).all(|pair| {
                pair[1].address > pair[0].address.saturating_add(1)
                    || pair[0].address != pair[1].address
                        && pair.iter().all(|i| i.role == Role::Conflict)
            }),
            || "overlapping initializer evidence".into(),
        )?;
        let facts = Facts {
            about,
            callbacks: file.callbacks,
            types: file.types,
            routines,
            flow,
            frames,
            string_bounds,
            arities,
            roles,
            values,
            needs,
            facts: file.facts,
            places,
            by_address,
            operations,
            blocks,
            columns,
        };
        for init in &facts.roles {
            let at = init.address;
            check(
                story.memory().word(at).ok() == Some(init.word)
                    && init.needs.is_none_or(|n| n < facts.needs.len())
                    && !init.sources.is_empty()
                    && (init.reasons.is_empty() || init.role == Role::Conflict)
                    && init.sources.iter().all(|source| {
                        source.span.as_ref().is_none_or(|span| span.reads_word(at))
                            && facts
                                .source(source)
                                .is_some_and(|op| op.name() == source.name && !op.never())
                    }),
                || format!("invalid initializer evidence at {at:x}"),
            )?;
        }
        Ok(facts)
    }

    /// Multiple routines can reach the same instruction with different values.
    fn source(&self, origin: &Origin) -> Option<Operation<'_>> {
        let places = &self.places[self.routines.get(&origin.routine)?.clone()];
        let at = places
            .binary_search_by_key(&origin.pc, |place| place.pc)
            .ok()?;
        self.of(&places[at]).nth(origin.ordinal as usize)
    }

    pub(crate) fn roots(&self) -> Vec<u32> {
        self.routines.keys().flatten().copied().collect()
    }

    /// A dispatch without a basis rests on the assumptions of the whole solve.
    pub(crate) fn proven(&self, needs: Option<&Needs>) -> bool {
        if !self.about.unknown.is_empty() || !self.about.options.open.is_empty() {
            return false;
        }
        let assumptions = match needs {
            Some(n) if n.proven && n.others.is_empty() => &n.assumptions,
            Some(_) => return false,
            None => &self.about.assumes,
        };
        assumptions
            .iter()
            .all(|a| matches!(a.as_str(), "LEGAL" | "FOUND"))
    }

    /// Check the lift backing each initializer and return the extra parameter
    /// slots required by proven indirect calls. Shared tails belong to every
    /// routine that can reach them.
    pub(crate) fn checked_arities(
        &self,
        found: &Disassembly,
    ) -> Result<BTreeMap<u32, usize>, String> {
        let routines: BTreeMap<_, _> = found.routines.iter().map(|r| (r.address, r)).collect();
        if self.about.dezorkify != env!("CARGO_PKG_VERSION")
            || self.about.story.sha256 != found.sha256
            || routines.keys().ne(self.routines.keys())
        {
            return Err("facts do not match this lift".into());
        }
        let code = pcode::instructions(found);
        if routines.keys().ne(self.flow.keys()) {
            return Err("missing MLIR instruction graph".into());
        }
        let instruction = |routine: Option<u32>, pc| {
            let places = &self.places[self.routines.get(&routine)?.clone()];
            places.binary_search_by_key(&pc, |p| p.pc).ok()?;
            code.get(&pc)
        };
        for src in self.roles.iter().flat_map(|init| &init.sources) {
            if !matches!(
                (
                    src.name.as_str(),
                    instruction(src.routine, src.pc).map(|i| i.op)
                ),
                (
                    "z.loadw",
                    Some(Op::Loadw | Op::Pull | Op::PushStack | Op::PopStack)
                ) | ("z.prop", Some(Op::GetProp))
                    | ("z.get", Some(_))
            ) {
                return Err(format!("invalid role source at {:x}", src.pc));
            }
        }
        let mut arity = BTreeMap::<u32, usize>::new();
        for op in self
            .operations()
            .filter(|op| op.name() == "z.dispatch" && !op.never())
        {
            let Some(targets) = op.targets().filter(|_| self.proven(op.needs())) else {
                continue;
            };
            let Some(call) = instruction(op.routine, op.pc) else {
                return Err(format!("invalid dispatch at {:x}", op.pc));
            };
            // Timed input dispatches its interrupt routine without arguments.
            if call.routine_place() != Some(0) {
                continue;
            }
            let arguments = call.operands().len().saturating_sub(1);
            for &target in targets {
                if let Some(routine) = routines.get(&Some(target))
                    && routine.entry != found.initial_pc
                    && arguments > routine.locals.len()
                {
                    let count = arity.entry(target).or_default();
                    *count = (*count).max(arguments);
                }
            }
        }
        Ok(arity)
    }

    /// Original words with their use sites and optional assumption basis.
    pub fn initializers(&self) -> impl Iterator<Item = (&Initializer, Option<&Needs>)> {
        self.roles
            .iter()
            .map(|i| (i, i.needs.map(|n| self.needs[n].as_ref())))
    }

    /// All operations, routine by routine, and there by the address of the instruction.
    pub fn operations(&self) -> impl Iterator<Item = Operation<'_>> {
        self.places.iter().flat_map(|place| self.of(place))
    }

    /// The addresses of all instructions, in order.
    pub fn pcs(&self) -> Vec<u32> {
        let all = self.by_address.iter();
        let mut all: Vec<u32> = all.map(|&n| self.places[n as usize].pc).collect();
        all.dedup();
        all
    }

    /// The operations of the instruction at an address, in each routine that has it.
    pub fn at(&self, pc: u32) -> impl Iterator<Item = Operation<'_>> {
        let place = |&n: &u32| &self.places[n as usize];
        let first = self.by_address.partition_point(|n| place(n).pc < pc);
        let rest = self.by_address[first..].iter().map(place);
        rest.take_while(move |place| place.pc == pc)
            .flat_map(|place| self.of(place))
    }

    fn of<'a>(&'a self, place: &'a Place) -> impl Iterator<Item = Operation<'a>> {
        let operations = place.operations.clone();
        operations.zip(0..).map(|(operation, number)| Operation {
            facts: self,
            fact: &self.facts[self.operations[operation as usize] as usize],
            operation,
            routine: place.routine,
            pc: place.pc,
            number,
        })
    }
}

impl fmt::Display for About {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let Identity {
            release,
            serial,
            sha256,
            ..
        } = &self.story;
        let Told {
            assume,
            open,
            globals,
            basis,
            ..
        } = &self.options;
        let [major, minor] = self.version;
        writeln!(f, "facts {major}.{minor} by dezorkify {}", self.dezorkify)?;
        writeln!(f, "release {release} serial {serial:?} sha256 {sha256}")?;
        writeln!(f, "free to assume {}", assume.join(", "))?;
        if !open.is_empty() {
            let open: Vec<_> = open.iter().map(|pc| format!("{pc:x}")).collect();
            writeln!(f, "nothing assumed of {}", open.join(", "))?;
        }
        writeln!(f, "globals {globals} basis {basis}")?;
        write!(f, "assumes {}", self.assumes.join(", "))?;
        for (name, used) in &self.without {
            write!(f, "\nwithout {name} assumes {}", used.join(", "))?;
        }
        Ok(())
    }
}

impl File {
    /// Where there are attributes that are not known.
    fn unknown(&self) -> Vec<String> {
        fn names<'a>(
            place: &'a str,
            all: impl Iterator<Item = &'a Others> + 'a,
        ) -> impl Iterator<Item = String> + 'a {
            let names = all.flat_map(BTreeMap::keys).collect::<BTreeSet<_>>();
            names.into_iter().map(move |name| format!("{place}{name}"))
        }
        let ends = self.facts.iter().flat_map(|f| &f.ends);
        names("", [&self.others].into_iter())
            .chain(names("story.", [&self.story.others].into_iter()))
            .chain(names("options.", [&self.options.others].into_iter()))
            .chain(names("needs.", self.needs.iter().map(|n| &n.others)))
            .chain(names("values.", self.values.iter().map(|v| &v.others)))
            .chain(names("facts.", self.facts.iter().map(|f| &f.others)))
            .chain(names("facts.ends.", ends.map(|end| &end.others)))
            .chain(names("routines.", self.routines.iter().map(|r| &r.others)))
            .chain(names("globals.", [&self.globals.others].into_iter()))
            .collect()
    }
}

/// An operation of an instruction, and what was found of it.
#[derive(Clone, Copy)]
pub struct Operation<'a> {
    facts: &'a Facts,
    fact: &'a Fact,
    /// Its place among all of the file.
    operation: u32,
    /// The address of the routine, or none for the code that a story starts with.
    pub routine: Option<u32>,
    /// The address of the instruction. What sets up the locals of a routine has that of the routine,
    /// or 0.
    pub pc: u32,
    /// Its place among the operations of this instruction in this routine.
    pub number: u32,
}

impl<'a> Operation<'a> {
    fn all(self, numbers: &'a [u32]) -> Vec<&'a Value> {
        let all = numbers.iter().map(|&n| &self.facts.values[n as usize]);
        all.collect()
    }

    /// Its name with its dialect.
    pub fn name(self) -> &'a str {
        &self.fact.name
    }

    /// Effective byte address on the first visit from the initial story image.
    pub fn start_address(self) -> Option<u16> {
        self.fact.start_address
    }

    /// What each operand can be. It is empty if nothing is known of any.
    pub fn operands(self) -> Vec<&'a Value> {
        self.all(&self.fact.operands)
    }

    /// What each result can be. It is empty if nothing is known of any.
    pub fn results(self) -> Vec<&'a Value> {
        self.all(&self.fact.results)
    }

    /// Whether no run comes to it.
    pub fn never(self) -> bool {
        self.fact.never
    }

    /// The addresses of all routines that a dispatch can go to, if they are known.
    pub fn targets(self) -> Option<&'a [u32]> {
        self.fact.targets.as_deref()
    }

    /// What `never` needs, or what the targets do.
    pub fn needs(self) -> Option<&'a Needs> {
        self.fact.needs.map(|n| &*self.facts.needs[n])
    }

    /// For each operand that is the base of a table, the addresses that it comes from, if what is
    /// known of the result rests on what is there.
    pub fn from(self) -> Vec<&'a Value> {
        self.all(&self.fact.from)
    }

    /// The same for a write without a known end, which is assumed to miss other tables.
    pub fn apart(self) -> Vec<&'a Value> {
        self.all(&self.fact.apart)
    }

    /// The tables that an access is assumed to stay in, if its operands can be such that it does not.
    pub fn ends(self) -> &'a [TableEnd] {
        &self.fact.ends
    }

    /// Unsigned index intervals allowed by the table ends for a given base.
    /// Intersect these with the index operand. No table constraint gives None.
    pub fn table_indices(self, base: u16) -> Option<Vec<Range<u32>>> {
        let width = match self.name() {
            "z.loadb" | "z.storeb" => 1,
            "z.loadw" | "z.storew" => 2,
            _ => return None,
        };
        let base = u32::from(base);
        let tables = self.ends();
        if tables.is_empty() {
            return None;
        }
        let own = tables.iter().find(|t| (t.start..t.end).contains(&base));
        let tables = own.map_or(tables, std::slice::from_ref);
        let mut ranges = Vec::new();
        // Lift each byte interval into the unwrapped base + width * index domain.
        const SPACE: u32 = 1 << 16;
        for wrap in 0..=width {
            for table in tables {
                let offset = |at: u32| (at.min(SPACE) + wrap * SPACE).saturating_sub(base);
                let start = offset(table.start).div_ceil(width);
                let end = (offset(table.end) / width).min(SPACE);
                if start < end {
                    ranges.push(start..end);
                }
            }
        }
        Some(ranges)
    }

    /// What was assumed of it.
    pub fn assumes(self) -> &'a [String] {
        &self.fact.assumes
    }

    /// Attributes of a newer minor version.
    pub fn others(self) -> &'a Others {
        &self.fact.others
    }

    /// What a global can be before it, by the number of the variable from 16. There is an answer at
    /// the first operation of each block that a run can come to, if the file has globals.
    pub fn global(self, variable: u8) -> Option<&'a Value> {
        let column = variable.checked_sub(FIRST_GLOBAL)?;
        let block = self.facts.blocks.binary_search(&self.operation).ok()? as u32;
        let column = &self.facts.columns[usize::from(column)];
        let after = column.partition_point(|pair| pair[0] <= block);
        Some(&self.facts.values[column[after - 1][1] as usize])
    }

    /// The globals before it of which something is known, by the numbers of their variables.
    pub fn globals(self) -> impl Iterator<Item = (u8, &'a Value)> {
        let all = (FIRST_GLOBAL..=u8::MAX).map_while(move |n| Some((n, self.global(n)?)));
        all.filter(|(_, value)| value.known != Known::Any)
    }
}

impl Serialize for Operation<'_> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        struct Shown<'a> {
            routine: Option<u32>,
            pc: u32,
            number: u32,
            name: &'a str,
            never: bool,
            #[serde(rename = "in")]
            operands: Vec<&'a Value>,
            #[serde(rename = "out")]
            results: Vec<&'a Value>,
            from: Vec<&'a Value>,
            apart: Vec<&'a Value>,
            ends: &'a [TableEnd],
            #[serde(skip_serializing_if = "Option::is_none")]
            start_address: Option<u16>,
            targets: Option<&'a [u32]>,
            needs: Option<&'a Needs>,
            assumes: &'a [String],
            globals: BTreeMap<u8, &'a Value>,
            #[serde(flatten)]
            others: &'a Others,
        }
        Shown {
            routine: self.routine,
            pc: self.pc,
            number: self.number,
            name: self.name(),
            never: self.never(),
            operands: self.operands(),
            results: self.results(),
            from: self.from(),
            apart: self.apart(),
            ends: self.ends(),
            start_address: self.start_address(),
            targets: self.targets(),
            needs: self.needs(),
            assumes: self.assumes(),
            globals: self.globals().collect(),
            others: self.others(),
        }
        .serialize(s)
    }
}

impl fmt::Display for Operation<'_> {
    /// A line for the operation, and one for each fact of it.
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let routine = self.routine.map_or("start".into(), |a| format!("r{a:x}"));
        write!(f, "{routine} {:x}.{} {}", self.pc, self.number, self.name())?;
        let needs = self.needs().map(|n| format!(" ({n})")).unwrap_or_default();
        if self.never() {
            return write!(f, "\n  never{needs}");
        }
        for (what, all) in [
            ("in", self.operands()),
            ("out", self.results()),
            ("from", self.from()),
            ("apart", self.apart()),
        ] {
            for (n, value) in all.iter().enumerate() {
                write!(f, "\n  {what} {n}: {value}")?;
            }
        }
        if let Some(address) = self.start_address() {
            write!(f, "\n  first access at {address:#x}")?;
        }
        for (n, end) in self.ends().iter().enumerate() {
            write!(f, "\n  table {n}: {end}")?;
        }
        if let Some(targets) = self.targets() {
            let names: Vec<_> = targets.iter().map(|a| format!("r{a:x}")).collect();
            write!(f, "\n  targets: {}{needs}", names.join(", "))?;
        }
        if !self.assumes().is_empty() {
            write!(f, "\n  assumes {}", self.assumes().join(", "))?;
        }
        for (name, other) in self.others() {
            write!(f, "\n  {name}: {other}")?;
        }
        for (variable, value) in self.globals() {
            write!(f, "\n  g{:02x}: {value}", variable - FIRST_GLOBAL)?;
        }
        Ok(())
    }
}
