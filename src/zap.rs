//! A story of version 3 as assembly for ZAPF, the assembler of ZILF (docs/zap.md).
pub(crate) mod names;
mod region;
mod shown;
pub(crate) mod trace;

use crate::{
    Basis, Disassembly, Facts, Insn, Operand, Routine, Story, Target,
    decode::text_end,
    descend::Line,
    layout::{Error, HEADER},
    map::{Kind, Map},
    opcode::flag,
    text::ABBREVIATIONS,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write,
    iter::once,
};
use thiserror::Error as ThisError;

/// Why a story is not written.
#[derive(Debug, ThisError)]
pub enum ZapError {
    #[error("only stories of version 3 are written as ZAP, and this one has version {0}")]
    Version(u8),
    #[error(transparent)]
    Story(#[from] Error),
    #[error("{0} of the header is at {1:x}, inside of something else")]
    Label(&'static str, u32),
    #[error("the bytes from {0:x} to {1:x} have no place in the assembly")]
    Order(u32, u32),
    #[error("the built story is not made from this assembly: it differs at {0:x}")]
    Built(u32),
}

#[derive(Clone, Copy, Default)]
pub struct ZapOptions<'a> {
    /// What the analysis found, to make labels of words that are packed addresses.
    pub facts: Option<&'a Facts>,
    /// What ZAPF made of the assembly with the same facts. What came back in another encoding is
    /// written as bytes, at fixed addresses.
    pub built: Option<&'a Story>,
    /// The bytes to put before the first routine.
    pub shift: u32,
}

/// A call or print whose address does not come only from words that are labels.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Open {
    pub pc: u32,
    pub op: &'static str,
    /// The instructions that give it what is not known, if the facts are there.
    pub from: Vec<u32>,
    /// The limitation at each source PC.
    pub reasons: BTreeMap<u32, String>,
}

/// A number that a routine or a text has as its packed address, although nothing shows that it is
/// used as one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Unshown {
    /// Where the word is, in data or in an instruction.
    pub at: u32,
    pub address: u32,
}

/// The assembly, and what it says of addresses.
#[derive(Clone, Debug)]
pub struct Zap {
    pub text: String,
    /// The words of data that are labels, and the operands and initial values of locals.
    pub words: Vec<u32>,
    pub operands: Vec<u32>,
    /// The routines that are written as bytes.
    pub bytes: Vec<u32>,
    pub open: Vec<Open>,
    pub unshown: Vec<Unshown>,
}

/// What a packed address stands for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Aim {
    Routine,
    Text,
}

/// The bit of the flags for a status line with the time (S 11.1).
const TIME: u8 = 2;

/// A part of what can move.
#[derive(Clone, Copy)]
struct Item<'a> {
    start: u32,
    end: u32,
    kind: Form<'a>,
}

#[derive(Clone, Copy)]
enum Form<'a> {
    Code(&'a Routine),
    /// A routine as bytes, whose header is written as one if it has one.
    Bytes(&'a Routine),
    Text,
}

/// Where the header of a routine is. The code at the initial PC can follow a byte that stands for
/// the header of a routine without locals.
fn top(story: &Story, routine: &Routine) -> u32 {
    let before = routine.entry.wrapping_sub(1);
    let is_header = routine.entry % 2 == 1 && story.memory().byte(before) == Ok(0);
    let named = routine.address.or(is_header.then_some(before));
    named.unwrap_or(routine.entry)
}

struct Writer<'a> {
    story: &'a Story,
    /// In order of address.
    routines: Vec<&'a Routine>,
    map: Map,
    items: Vec<Item<'a>>,
    /// The words that are labels, with the addresses that they stand for.
    sites: BTreeMap<u32, u32>,
    /// The names of the header by their addresses.
    labels: BTreeMap<u32, Vec<&'static str>>,
    /// The texts of the abbreviations with their ends.
    short: BTreeMap<u32, (String, u32)>,
    /// The number of globals that code uses.
    globals: u32,
    /// The end of what does not move.
    first: u32,
    lines: Vec<String>,
    /// Up to where all is written.
    at: u32,
}

/// Write a story as ZAP.
pub fn zap(story: &Story, found: &Disassembly, options: &ZapOptions) -> Result<Zap, ZapError> {
    witnessed(story, found, options, trace::Evidence::default())
}

pub(crate) fn witnessed(
    story: &Story,
    found: &Disassembly,
    options: &ZapOptions,
    mut evidence: trace::Evidence,
) -> Result<Zap, ZapError> {
    let packed = options.shift != 0 && (options.facts.is_some() || !evidence.sites.is_empty());
    let mut writer = Writer::new(story, found, packed)?;
    let mut open: Vec<Open> = shown::indirect(found)
        .into_iter()
        .map(|(pc, op)| Open {
            pc,
            op,
            from: Vec::new(),
            reasons: BTreeMap::new(),
        })
        .collect();
    let starts = writer.starts()?;
    let routines: BTreeSet<u32> = writer.routines.iter().filter_map(|r| r.address).collect();
    writer.direct(&routines);
    let aim = |kind, word| {
        let (address, all) = match kind {
            Aim::Routine => (story.layout().routine(word), &routines),
            Aim::Text => (story.layout().string(word), &starts),
        };
        all.contains(&address).then_some(address)
    };
    if let Some(facts) = options.facts {
        let shown = shown::find(story, found, facts, writer.first, aim);
        writer.sites.extend(shown.sites);
        open = shown.open;
    }
    evidence
        .sites
        .retain(|_, to| *to >= writer.first && (routines.contains(to) || story.text(*to).is_ok()));
    evidence.apply(&mut writer.sites);
    writer.texts()?;
    if let Some(built) = options.built {
        writer.compare(built)?;
    }
    let unshown = writer.unshown(|word| aim(Aim::Routine, word).or(aim(Aim::Text, word)));
    writer.write(options.shift)?;
    writer.report(&open, &unshown);
    let first = writer.first;
    let (words, operands) = writer.sites.keys().partition(|&&at| at < first);
    let as_bytes = |item: &Item| matches!(item.kind, Form::Bytes(_)).then_some(item.start);
    Ok(Zap {
        text: writer.lines.join("\n") + "\n",
        words,
        operands,
        bytes: writer.items.iter().filter_map(as_bytes).collect(),
        open,
        unshown,
    })
}

fn quoted(text: &str) -> String {
    format!("\"{}\"", text.replace('"', "\"\""))
}

impl<'a> Writer<'a> {
    fn new(story: &'a Story, found: &'a Disassembly, packed: bool) -> Result<Writer<'a>, ZapError> {
        let (layout, memory) = (*story.layout(), story.memory());
        if layout.version != 3 {
            return Err(ZapError::Version(layout.version));
        }
        let mut labels: BTreeMap<u32, Vec<&str>> = BTreeMap::new();
        for (name, at) in [
            ("ENDLOD", layout.high),
            ("START", layout.initial_pc),
            ("VOCAB", layout.dictionary),
            ("OBJECT", layout.objects),
            ("GLOBAL", layout.globals),
            ("IMPURE", layout.static_base),
            ("WORDS", layout.abbreviations),
        ] {
            labels.entry(at).or_default().push(name);
        }
        let entry = |n| memory.word(layout.abbreviations + 2 * n);
        let entries = (0..ABBREVIATIONS).map(|n| entry(n).map(|at| layout.string(at)));
        let entries = entries.collect::<Result<Vec<u32>, _>>()?;
        // An entry that no text uses can lead anywhere.
        let read = |&at: &u32| Some((at, story.text(at).ok()?));
        let short: BTreeMap<u32, (String, u32)> = entries.iter().filter_map(read).collect();
        // The globals end where the next thing starts that has a name.
        let used = found.xrefs.globals.keys().next_back();
        let named = labels.keys().chain(short.keys());
        let next = named.filter(|&&at| at > layout.globals).min();
        let room = next.map_or(240, |at| (at - layout.globals) / 2);
        // What only the sweep found in a table of the Standard is no code.
        let map = Map::new(story);
        let is_code = |routine: &&Routine| {
            let kinds = map.kinds.get(top(story, routine) as usize..);
            let mut kinds = kinds.into_iter().flatten().take(routine.size() as usize);
            !routine.code.is_empty()
                && (routine.basis == Basis::Decoded || kinds.all(|kind| *kind == Kind::Data))
        };
        let code = if packed && let Some(range) = region::packed_code(story, found) {
            &found.routines[range]
        } else {
            &found.routines[..]
        };
        let mut routines: Vec<_> = code.iter().filter(is_code).collect();
        routines.sort_by_key(|r| top(story, r));
        let mut writer = Writer {
            story,
            routines,
            map,
            items: Vec::new(),
            sites: BTreeMap::new(),
            labels,
            short,
            globals: used.map_or(0, |&n| u32::from(n) - 15).min(room),
            first: layout.length,
            lines: Vec::new(),
            at: HEADER,
        };
        writer.place();
        let first = writer.first;
        // ZAPF gives them numbers in the order of their places.
        let (mut names, mut reached) = (entries.iter(), HEADER);
        writer.short.retain(|&at, &mut (_, end)| {
            let keeps = at >= reached && end <= first && names.as_slice().first() == Some(&at);
            if keeps {
                (reached, _) = (end, names.next());
            }
            keeps
        });
        Ok(writer)
    }

    /// Place the routines. Those with bytes between their instructions, and those that share bytes,
    /// are none that ZAP has a form for.
    fn place(&mut self) {
        let mut reached = 0;
        for routine in self.routines.clone() {
            let start = top(self.story, routine);
            let last = routine.code.iter().map(|line| line.insn.next).max();
            let mut end = last.unwrap_or(routine.entry);
            let mut kind = match self.is_code(routine) {
                true => Form::Code(routine),
                false => Form::Bytes(routine),
            };
            if start < reached
                && let Some(before) = self.items.last_mut()
            {
                if let Form::Code(other) | Form::Bytes(other) = before.kind {
                    before.kind = Form::Bytes(other);
                    if start < other.entry {
                        continue;
                    }
                }
                (before.end, end) = (start, end.max(before.end));
                kind = Form::Bytes(routine);
            }
            reached = end;
            self.items.push(Item { start, end, kind });
        }
        self.first = self.items.first().map_or(self.first, |item| item.start);
    }

    /// Whether ZAP can say a routine with instructions.
    fn is_code(&self, routine: &Routine) -> bool {
        let lines = &routine.code;
        let pcs: BTreeSet<u32> = lines.iter().map(|line| line.insn.pc).collect();
        let is_known = |variable: u8| self.is_variable(routine, variable);
        let can_be_said = |line: &Line| {
            let insn = &line.insn;
            let variables = insn.operands().iter().filter_map(|o| match o {
                Operand::Variable(n) => Some(*n),
                _ => None,
            });
            variables.chain(insn.store).all(is_known)
                && line.successors.iter().all(|to| pcs.contains(to))
                && !(insn.has(flag::J) && line.successors.is_empty())
        };
        top(self.story, routine) < routine.entry
            && lines[0].insn.pc == routine.entry
            && lines.windows(2).all(|w| w[0].insn.next == w[1].insn.pc)
            && lines.iter().all(can_be_said)
    }

    fn is_variable(&self, routine: &Routine, variable: u8) -> bool {
        match variable {
            0..=15 => usize::from(variable) <= routine.locals.len(),
            _ => u32::from(variable - 16) < self.globals,
        }
    }

    /// Where a text starts of those that follow each other between the routines.
    fn starts(&self) -> Result<BTreeSet<u32>, ZapError> {
        let (memory, length) = (self.story.memory(), self.story.layout().length);
        let mut found = BTreeSet::new();
        let ends = self.items.iter().map(|item| item.end);
        let starts = self.items.iter().skip(1).map(|item| item.start);
        for (from, to) in ends.zip(starts.chain(once(length))) {
            let mut at = from.next_multiple_of(2);
            while let Ok(end) = text_end(memory, at)
                && end <= to
            {
                if self.story.text(at).is_ok() {
                    found.insert(at);
                }
                at = end;
            }
        }
        Ok(found)
    }

    /// Make labels of the packed addresses that calls and prints have as constants.
    fn direct(&mut self, routines: &BTreeSet<u32>) {
        for insn in self.routines.iter().flat_map(|r| &r.code).map(|l| l.insn) {
            let Some((at, Operand::Large(word))) = insn.places().next() else {
                continue;
            };
            let to = self.story.layout().routine(word);
            let is_text = insn.has(flag::Z) && to >= self.first && self.story.text(to).is_ok();
            if insn.has(flag::R0) && routines.contains(&to) || is_text {
                self.sites.insert(at, to);
            }
        }
    }

    /// Place the texts that have labels, and drop the labels of what gets no place.
    fn texts(&mut self) -> Result<(), ZapError> {
        let mut places: BTreeSet<u32> = self.items.iter().map(|item| item.start).collect();
        let targets: BTreeSet<u32> = self.sites.values().copied().collect();
        let mut texts: Vec<Item> = Vec::new();
        for &start in targets.difference(&places) {
            let end = text_end(self.story.memory(), start)?;
            let next = self.items.partition_point(|item| item.start < start);
            let after = next == 0 || self.items[next - 1].end <= start;
            let before = self.items.get(next).is_none_or(|item| end <= item.start);
            if after && before && texts.last().is_none_or(|text| text.end <= start) {
                let kind = Form::Text;
                texts.push(Item { start, end, kind });
            }
        }
        places.extend(texts.iter().map(|text| text.start));
        self.items.extend(texts);
        self.items.sort_by_key(|item| item.start);
        let mut end = 0;
        self.sites.retain(|&at, to| {
            let keeps = places.contains(to) && at >= end;
            end = if keeps { at + 2 } else { end };
            keeps
        });
        Ok(())
    }

    /// Whether ZAPF writes the byte before something by itself, to give it an even address.
    fn is_pad(&self, from: u32, item: &Item) -> bool {
        let has_header = match item.kind {
            Form::Code(routine) | Form::Bytes(routine) => item.start < routine.entry,
            Form::Text => true,
        };
        has_header
            && item.start == from + 1
            && !self.labels.contains_key(&item.start)
            && self.story.memory().byte(from) == Ok(0)
    }

    /// Find what came back in another encoding, and write it as bytes.
    fn compare(&mut self, built: &Story) -> Result<(), ZapError> {
        let (old, new) = (self.story.memory(), built.memory());
        let sites = &self.sites;
        // Whether some bytes are the same but for what stands for labels.
        let same = |from: u32, to: u32, at: u32| {
            let is_label = |n: &u32| sites.range(n.saturating_sub(1)..=*n).next().is_some();
            let mut all = (from..to).filter(|n| !is_label(n));
            all.all(|n| old.byte(n).ok() == new.byte(at + n - from).ok())
        };
        if !same(HEADER, self.first, HEADER) {
            return Err(ZapError::Built(HEADER));
        }
        let (mut from, mut at) = (self.first, self.first);
        let mut kept = Vec::new();
        for item in &self.items {
            let has_header = !matches!(item.kind, Form::Bytes(r) if r.entry == item.start);
            if !self.is_pad(from, item) {
                at += item.start - from;
            }
            if has_header {
                at = at.next_multiple_of(2);
            }
            from = item.end;
            let mut is_same = true;
            let mut item = *item;
            match item.kind {
                Form::Bytes(_) => at += item.end - item.start,
                Form::Text => {
                    let end = text_end(new, at).map_err(|_| ZapError::Built(at))?;
                    is_same = end - at == item.end - item.start && same(item.start, item.end, at);
                    at = end;
                }
                Form::Code(routine) => {
                    at += routine.entry - item.start;
                    for old in routine.code.iter().map(|line| &line.insn) {
                        let new = built.decode(at).ok().filter(|new| new.op == old.op);
                        let new = new.ok_or(ZapError::Built(at))?;
                        let size = old.next - old.pc;
                        is_same &= new.next - at == size && same(old.pc, old.next, at);
                        at = new.next;
                    }
                    if !is_same {
                        item.kind = Form::Bytes(routine);
                    }
                }
            }
            if is_same || !matches!(item.kind, Form::Text) {
                kept.push(item);
            }
        }
        self.items = kept;
        Ok(())
    }

    /// The words that equal the packed address of something, and are no labels.
    fn unshown(&self, aim: impl Fn(u16) -> Option<u32>) -> Vec<Unshown> {
        let code = self.routines.iter().flat_map(|r| &r.code);
        let in_code = code.flat_map(|line| line.insn.places());
        let in_code = in_code.filter(|(_, o)| matches!(o, Operand::Large(_)));
        let mut all: BTreeSet<u32> = in_code.map(|(at, _)| at).collect();
        for routine in self.routines.iter().filter(|r| r.address.is_some()) {
            all.extend((routine.start() + 1..routine.entry).step_by(2));
        }
        all.extend(self.map.places(self.first));
        let number = |at: u32| {
            let near = self.sites.range(at.saturating_sub(1)..=at + 1);
            let word = self.story.memory().word(at).ok()?;
            let address = aim(word).filter(|_| near.count() == 0)?;
            Some(Unshown { at, address })
        };
        all.into_iter().filter_map(number).collect()
    }

    /// The name of what is at an address.
    fn name(&self, address: u32) -> String {
        let place = self.items.binary_search_by_key(&address, |item| item.start);
        let kind = place.ok().map(|n| self.items[n].kind);
        let letter = match kind {
            Some(Form::Code(_) | Form::Bytes(_)) => 'R',
            _ => 'S',
        };
        format!("{letter}{address:x}")
    }

    /// A word of the file, or its label.
    fn word(&self, at: u32) -> Result<String, ZapError> {
        Ok(match self.sites.get(&at) {
            Some(&address) => self.name(address),
            None => self.story.memory().word(at)?.to_string(),
        })
    }

    fn line(&mut self, line: impl Into<String>) {
        self.lines.push(line.into());
    }

    /// Go on to an address after what starts at another one.
    fn pass(&mut self, from: u32, to: u32) -> Result<(), ZapError> {
        if self.at != from || to < from {
            return Err(ZapError::Order(self.at, from));
        }
        self.at = to;
        Ok(())
    }

    /// Write the names of the header that are here.
    fn labels(&mut self) {
        for name in self.labels.remove(&self.at).into_iter().flatten() {
            self.line(format!("{name}::"));
        }
    }

    /// Write all up to an address as data.
    fn data(&mut self, to: u32) -> Result<(), ZapError> {
        while self.at < to {
            let at = self.at;
            let is_globals = at == self.story.layout().globals && self.globals > 0;
            self.labels();
            if is_globals {
                for n in 0..self.globals {
                    let value = self.word(at + 2 * n)?;
                    self.line(format!("\t.GVAR G{n}={value}"));
                }
                self.pass(at, at + 2 * self.globals)?;
            } else if let Some((text, end)) = self.short.remove(&at) {
                let name = format!("A{at:x}");
                self.line(format!("\t.FSTR {name},{}", quoted(&text)));
                self.pass(at, end)?;
            } else if self.sites.contains_key(&at) {
                let name = self.word(at)?;
                self.line(format!("\t.WORD {name}"));
                self.pass(at, at + 2)?;
            } else {
                let next = [
                    self.labels.keys().find(|&&n| n > at),
                    self.short.keys().find(|&&n| n > at),
                    self.sites.range(at + 1..).next().map(|(n, _)| n),
                ];
                let end = next
                    .into_iter()
                    .flatten()
                    .fold(to.min(at + 16), |a, &b| a.min(b));
                let bytes = self.story.memory().slice(at, end - at)?;
                let bytes: Vec<String> = bytes.iter().map(u8::to_string).collect();
                self.line(format!("\t.BYTE {}", bytes.join(",")));
                self.pass(at, end)?;
            }
        }
        Ok(())
    }

    fn write(&mut self, shift: u32) -> Result<(), ZapError> {
        let memory = self.story.memory();
        let release = memory.word(2)?;
        let text = |at, size| {
            let bytes = memory.slice(at, size)?;
            let all = bytes.iter().filter(|b| (0x20..0x7f).contains(*b));
            Ok::<String, Error>(all.map(|&b| char::from(b)).collect())
        };
        let creator = match text(0x38, 8)? {
            creator if creator.trim().is_empty() => "-N".to_string(),
            creator => format!("-C {}", quoted(&creator)),
        };
        let serial = quoted(&text(0x12, 6)?);
        self.line(format!("; zapf -s {serial} {creator}"));
        self.line("\t.NEW 3");
        let flags = memory.byte(1)?;
        if flags & TIME != 0 {
            self.line("\t.TIME");
        }
        // What the header has beside what ZAPF writes there.
        let mut others = vec![(1, flags & !TIME)];
        for at in (0x10..0x12).chain(0x1e..0x38) {
            others.push((at, memory.byte(at)?));
        }
        for (at, byte) in others.into_iter().filter(|(_, byte)| *byte != 0) {
            self.line(format!(
                "; not written by ZAPF: byte {at:02x} of the header is {byte}"
            ));
        }
        self.line(format!("\tRELEASEID={release}"));
        let items = std::mem::take(&mut self.items);
        let places: BTreeSet<u32> = items.iter().map(|item| item.start).collect();
        let targets: BTreeSet<u32> = self.sites.values().copied().collect();
        for address in targets.difference(&places) {
            self.line(format!("\tS{address:x}={}", address / 2));
        }
        self.items = items.clone();
        self.data(self.first)?;
        if shift > 0 {
            self.labels();
            for from in (0..shift).step_by(16) {
                let zeros = vec!["0"; 16.min(shift - from) as usize];
                self.line(format!("\t.BYTE {}", zeros.join(",")));
            }
        }
        for item in &items {
            if self.is_pad(self.at, item) {
                self.labels();
                self.pass(item.start - 1, item.start)?;
            }
            self.data(item.start)?;
            self.labels();
            match item.kind {
                Form::Text => {
                    let (text, end) = self.story.text(item.start)?;
                    let name = self.name(item.start);
                    self.line(format!("\t.GSTR {name},{}", quoted(&text)));
                    self.pass(item.start, end)?;
                }
                Form::Code(routine) => {
                    self.header(item.start, routine)?;
                    self.code(routine)?;
                }
                Form::Bytes(routine) => {
                    if item.start < routine.entry {
                        self.header(item.start, routine)?;
                    }
                    self.data(item.end)?;
                }
            }
        }
        self.data(self.story.layout().length)?;
        self.labels();
        match self.labels.first_key_value() {
            Some((&at, names)) => Err(ZapError::Label(names[0], at)),
            None => Ok(()),
        }
    }

    fn header(&mut self, start: u32, routine: &Routine) -> Result<(), ZapError> {
        let mut line = format!("\t.FUNCT {}", self.name(start));
        for n in 1..=routine.locals.len() as u32 {
            line += &format!(",L{n}={}", self.word(start + 2 * n - 1)?);
        }
        self.line(line);
        self.pass(start, routine.entry)
    }

    fn code(&mut self, routine: &Routine) -> Result<(), ZapError> {
        let target = |line: &Line| match line.insn.branch.map(|branch| branch.to) {
            Some(Target::Address(to)) => Some(to),
            _ => line
                .successors
                .first()
                .copied()
                .filter(|_| line.insn.has(flag::J)),
        };
        let targets: BTreeSet<u32> = routine.code.iter().filter_map(target).collect();
        for line in &routine.code {
            let insn = &line.insn;
            self.labels();
            if targets.contains(&insn.pc) {
                self.line(format!("X{:x}:", insn.pc));
            }
            let text = self.instruction(routine, line)?;
            self.line(text);
            self.pass(insn.pc, insn.next)?;
        }
        Ok(())
    }

    fn instruction(&self, routine: &Routine, line: &Line) -> Result<String, ZapError> {
        let insn: &Insn = &line.insn;
        let variable = |n: u8| match n {
            0 => "STACK".to_string(),
            1..=15 => format!("L{n}"),
            _ => format!("G{}", n - 16),
        };
        let mut operands = Vec::new();
        for (at, operand) in insn.places() {
            let names = operands.is_empty() && insn.has(flag::G | flag::P);
            operands.push(match operand {
                Operand::Variable(n) => variable(n),
                Operand::Small(n) if names && self.is_variable(routine, n) => {
                    format!("'{}", variable(n))
                }
                Operand::Small(n) => n.to_string(),
                Operand::Large(_) if insn.has(flag::J) => format!("X{:x}", line.successors[0]),
                Operand::Large(_) => self.word(at)?,
            });
        }
        if let Some(at) = insn.text {
            operands.push(quoted(&self.story.text(at)?.0));
        }
        let name = insn.op.name();
        let mut text = format!(
            "\t{} {}",
            names::name(name).unwrap_or(name),
            operands.join(",")
        );
        if let Some(to) = insn.store {
            text += &format!(" >{}", variable(to));
        }
        if let Some(branch) = insn.branch {
            let side = if branch.when { '/' } else { '\\' };
            text += &match branch.to {
                Target::Return(true) => format!(" {side}TRUE"),
                Target::Return(false) => format!(" {side}FALSE"),
                Target::Address(to) => format!(" {side}X{to:x}"),
            };
        }
        Ok(text.trim_end().to_string())
    }

    /// Write what no label was made for.
    fn report(&mut self, open: &[Open], unshown: &[Unshown]) {
        let mut text = String::new();
        if !unshown.is_empty() {
            let count = unshown.len();
            text += &format!("; {count} words can be packed addresses, and nothing shows it:\n");
            for Unshown { at, address } in unshown {
                let _ = writeln!(text, ";   {at:05x} {address:05x}");
            }
        }
        if !open.is_empty() {
            let count = open.len();
            text +=
                &format!("; {count} instructions get packed addresses that are not all known:\n");
            for Open {
                pc,
                op,
                from,
                reasons,
            } in open
            {
                let from: Vec<String> = from.iter().map(|pc| format!(" {pc:05x}")).collect();
                let by = if from.is_empty() { "" } else { " from" };
                let _ = writeln!(text, ";   {pc:05x} {op}{by}{}", from.concat());
                for (source, reason) in reasons {
                    let _ = writeln!(text, ";     {source:05x} {reason}");
                }
            }
        }
        self.lines.extend(text.lines().map(str::to_string));
        self.line("\t.END");
    }
}
