//! Reports: `info`, the listing and the graph.
use crate::{
    Disassembly, Error, Insn, Object, Operand, Routine, Story, Target, Word,
    decode::Branch,
    descend::{Line, SCHEMA, message},
    layout::{HEADER, field},
};
use serde::Serialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::{self, Display},
    io::{self, Write},
};

/// What `info` prints.
#[derive(Debug, Serialize)]
pub struct Info {
    schema: u32,
    pub version: u8,
    pub release: u16,
    pub serial: String,
    pub length: u32,
    pub checksum: Checksum,
    pub initial_pc: u32,
    pub map: Map,
    pub objects: Option<Vec<Object>>,
    pub dictionary: Option<Vec<Word>>,
    /// The text of each entry of the table, or none for one that `errors` has.
    pub abbreviations: Vec<Option<String>>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub errors: Vec<Unread>,
}

#[derive(Debug, Serialize)]
pub struct Checksum {
    pub header: u16,
    pub computed: u16,
}

#[derive(Debug, Serialize)]
pub struct Map {
    pub high: u32,
    #[serde(rename = "static")]
    pub static_base: u32,
    pub dictionary: u32,
    pub objects: u32,
    pub globals: u32,
    pub abbreviations: u32,
}

/// A part that cannot be read.
#[derive(Debug, Serialize)]
pub struct Unread {
    pub part: &'static str,
    #[serde(serialize_with = "message")]
    pub error: Error,
}

impl Story {
    /// The checksum in the header and that of the bytes after the header.
    pub(crate) fn checksum(&self) -> Checksum {
        let body = &self.bytes()[HEADER as usize..self.layout().length as usize];
        Checksum {
            header: field(
                self.memory(),
                self.layout().version,
                retrochipmap::zmachine::HEADER_CHECKSUM,
            )
            .unwrap_or(0) as u16,
            computed: body.iter().map(|&b| u32::from(b)).sum::<u32>() as u16,
        }
    }
}

impl Info {
    pub fn new(story: &Story) -> Result<Info, Error> {
        let (layout, memory) = (story.layout(), story.memory());
        let mut errors = Vec::new();
        Ok(Info {
            schema: SCHEMA,
            version: layout.version,
            release: memory.word(retrochipmap::zmachine::HEADER_RELEASE)?,
            serial: memory
                .slice(retrochipmap::zmachine::HEADER_SERIAL, 6)?
                .iter()
                .map(|&b| char::from(b))
                .collect(),
            length: layout.length,
            checksum: story.checksum(),
            initial_pc: layout.initial_pc,
            map: Map {
                high: layout.high,
                static_base: layout.static_base,
                dictionary: layout.dictionary,
                objects: layout.objects,
                globals: layout.globals,
                abbreviations: layout.abbreviations,
            },
            objects: read("objects", story.objects(), &mut errors),
            dictionary: read("dictionary", story.dictionary(), &mut errors),
            abbreviations: story
                .abbreviations()
                .into_iter()
                .map(|text| read("abbreviations", text, &mut errors))
                .collect(),
            errors,
        })
    }

    pub fn listing(&self, out: &mut impl Write) -> io::Result<()> {
        let Checksum { header, computed } = self.checksum;
        writeln!(out, "version {}", self.version)?;
        writeln!(out, "release {} serial {:?}", self.release, self.serial)?;
        writeln!(out, "length {:x}", self.length)?;
        writeln!(out, "checksum {header:04x} computed {computed:04x}")?;
        for (name, address) in [
            ("initial pc", self.initial_pc),
            ("abbreviations", self.map.abbreviations),
            ("objects", self.map.objects),
            ("globals", self.map.globals),
            ("static", self.map.static_base),
            ("dictionary", self.map.dictionary),
            ("high", self.map.high),
        ] {
            writeln!(out, "{address:05x} {name}")?;
        }
        for object in self.objects.iter().flatten() {
            let (id, name) = (object.id, &object.name);
            let (parent, sibling, child) = (object.parent, object.sibling, object.child);
            writeln!(
                out,
                "\nobject {id} {name:?} parent {parent} sibling {sibling} child {child}"
            )?;
            writeln!(out, "  attributes {:?}", object.attributes)?;
            for p in &object.properties {
                writeln!(out, "  {:05x} property {}{}", p.address, p.id, Hex(&p.data))?;
            }
        }
        writeln!(out)?;
        for word in self.dictionary.iter().flatten() {
            let (address, text, data) = (word.address, &word.text, Hex(&word.data));
            writeln!(out, "{address:05x} word {text:?}{data}")?;
        }
        writeln!(out)?;
        for (n, text) in self.abbreviations.iter().enumerate() {
            if let Some(text) = text {
                writeln!(out, "abbreviation {n} {text:?}")?;
            }
        }
        for Unread { part, error } in &self.errors {
            writeln!(out, "error in {part}: {error}")?;
        }
        Ok(())
    }
}

fn read<T>(part: &'static str, found: Result<T, Error>, errors: &mut Vec<Unread>) -> Option<T> {
    found
        .map_err(|error| errors.push(Unread { part, error }))
        .ok()
}

/// Bytes in hexadecimal, with a space before each.
struct Hex<'a>(&'a [u8]);

impl Display for Hex<'_> {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        self.0.iter().try_for_each(|b| write!(f, " {b:02x}"))
    }
}

struct Variable(u8);

impl Display for Variable {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self.0 {
            0 => f.write_str("sp"),
            n @ 1..=15 => write!(f, "local{}", n - 1),
            n => write!(f, "g{:02x}", n - 16),
        }
    }
}

impl Display for Operand {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Operand::Large(n) => write!(f, "#{n:04x}"),
            Operand::Small(n) => write!(f, "#{n:02x}"),
            Operand::Variable(v) => Variable(*v).fmt(f),
        }
    }
}

impl Display for Branch {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(if self.when { "?" } else { "?~" })?;
        match self.to {
            Target::Return(value) => write!(f, "r{value}"),
            Target::Address(to) => write!(f, "{to:05x}"),
        }
    }
}

impl Display for Insn {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{:05x}  {}", self.pc, self.op.name())?;
        for operand in self.operands() {
            write!(f, " {operand}")?;
        }
        if let Some(v) = self.store {
            write!(f, " -> {}", Variable(v))?;
        }
        self.branch.map_or(Ok(()), |b| write!(f, " {b}"))
    }
}

impl Display for Line {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        self.insn.fmt(f)?;
        if let Some(to) = self.call {
            write!(f, " ; {to:05x}")?;
        } else if let (None, Some(to)) = (self.insn.branch, self.jump()) {
            write!(f, " ; {to:05x}")?;
        }
        self.text.as_ref().map_or(Ok(()), |t| write!(f, " {t:?}"))
    }
}

impl Line {
    /// The successor that is not the next instruction.
    fn jump(&self) -> Option<u32> {
        let mut successors = self.successors.iter().copied();
        successors.find(|&to| to != self.insn.next)
    }

    /// Whether a basic block ends here.
    fn ends_block(&self) -> bool {
        self.insn.branch.is_some() || self.successors != [self.insn.next]
    }
}

impl Display for Routine {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self.address {
            Some(address) => write!(f, "routine {address:05x}")?,
            None => write!(f, "start {:05x}", self.entry)?,
        }
        let basis = format!("{:?}", self.basis).to_lowercase();
        write!(f, " {basis} locals {:x?}", self.locals)
    }
}

impl Disassembly {
    pub fn listing(&self, out: &mut impl Write) -> io::Result<()> {
        writeln!(out, "version {} sha256 {}", self.version, self.sha256)?;
        for routine in &self.routines {
            writeln!(out, "\n{routine}")?;
            for line in &routine.code {
                writeln!(out, "  {line}")?;
            }
        }
        writeln!(out)?;
        for u in &self.unresolved {
            writeln!(out, "unresolved {:05x} {}", u.pc, u.op)?;
        }
        for e in &self.errors {
            writeln!(out, "error at {:05x}: {}", e.pc, e.error)?;
        }
        Ok(())
    }

    /// Print a graph of basic blocks in the DOT language.
    pub fn dot(&self, out: &mut impl Write) -> io::Result<()> {
        let code = || self.routines.iter().flat_map(|r| &r.code);
        let known: BTreeSet<u32> = code().map(|line| line.insn.pc).collect();
        let entries: BTreeMap<_, _> = self
            .routines
            .iter()
            .filter_map(|r| Some((r.address?, r.entry)))
            .collect();
        let jumps = code().filter(|line| line.ends_block());
        let mut leaders: BTreeSet<u32> = jumps.flat_map(|line| line.successors.clone()).collect();
        leaders.extend(self.routines.iter().map(|r| r.entry));
        writeln!(
            out,
            "digraph story {{\n  node [shape=box, fontname=monospace];"
        )?;
        for routine in &self.routines {
            let name = routine.address.unwrap_or(routine.entry);
            writeln!(
                out,
                "  subgraph cluster_{name:x} {{\n    label=\"{routine}\";"
            )?;
            let split = |a: &Line, b: &Line| {
                !a.ends_block() && a.insn.next == b.insn.pc && !leaders.contains(&b.insn.pc)
            };
            let blocks = || routine.code.chunk_by(split);
            for block in blocks() {
                write!(out, "    n{:x} [label=\"", block[0].insn.pc)?;
                for line in block {
                    let label = line.to_string().replace('\\', "\\\\").replace('"', "\\\"");
                    write!(out, "{label}\\l")?;
                }
                writeln!(out, "\"];")?;
            }
            writeln!(out, "  }}")?;
            for block in blocks() {
                let from = block[0].insn.pc;
                let last = block.iter().flat_map(|line| &line.successors);
                let edges = last.filter(|to| known.contains(to));
                for to in edges.filter(|&&to| block[1..].iter().all(|line| line.insn.pc != to)) {
                    writeln!(out, "  n{from:x} -> n{to:x};")?;
                }
                let calls: BTreeSet<_> = block.iter().filter_map(|line| line.call).collect();
                for to in calls.iter().filter_map(|to| entries.get(to)) {
                    if known.contains(to) {
                        writeln!(out, "  n{from:x} -> n{to:x} [style=dashed];")?;
                    }
                }
            }
        }
        writeln!(out, "}}")
    }
}
