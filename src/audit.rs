//! What every byte of a story is, and what does not fit together.
use crate::{
    Disassembly, Routine, Story,
    claims::{Ground, constants},
    descend::{Decoder, SCHEMA, find},
    map::{Kind, Map, Span},
};
use serde::Serialize;
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fmt::{self, Display},
    io::{self, Write},
};

#[derive(Debug, Serialize)]
pub struct Audit {
    schema: u32,
    pub version: u8,
    pub sha256: String,
    pub length: u32,
    /// The number of bytes of each kind.
    pub bytes: BTreeMap<Kind, u32>,
    /// Consecutive bytes of one kind, in order of address.
    pub spans: Vec<Span>,
    pub conflicts: Vec<Conflict>,
    pub stranded_routines: Vec<Finding>,
    pub stranded_texts: Vec<Finding>,
    pub unexplained: Vec<Finding>,
}

/// How often an address is named. A word that equals its packed address can be a plain number.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Names {
    /// Instructions that call it.
    pub calls: u32,
    /// Instructions that print it.
    pub prints: u32,
    /// Other constants in code.
    pub constants: u32,
    /// Words of data.
    pub data: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Finding {
    pub address: u32,
    pub length: u32,
    pub names: Names,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Clash {
    /// Two claims for the same bytes.
    Overlap,
    /// A constant call to what is not a routine.
    Call,
    /// A constant print of what is not text.
    Print,
    /// A jump into the middle of an instruction.
    Jump,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Conflict {
    #[serde(flatten)]
    pub at: Finding,
    pub conflict: Clash,
    /// The strongest ground of the instructions that make the claims.
    pub ground: Ground,
    pub claims: Vec<u32>,
}

impl Conflict {
    /// Whether it rests on code that is reached from a root. The code that makes another claim can
    /// be none.
    pub fn is_error(&self) -> bool {
        self.ground == Ground::Reached
    }
}

/// Account for every byte of a story.
pub fn audit(story: &Story) -> Audit {
    audit_with(story, |_, _| ())
}

/// Audit, and report the bytes that the sweep has passed and their total.
pub fn audit_with(story: &Story, progress: impl FnMut(u32, u32)) -> Audit {
    let decoder = Decoder::new(story);
    let map = Map::new(story);
    let found = find(story, &decoder, &map, &[], true, progress);
    Auditor::new(story, &decoder.ends, &found, map).run()
}

/// The texts where the listing has routines that are none.
///
/// Between two texts, a chain of texts can fill all bytes that routines and padding do not. Then
/// nothing there is a routine, unless used code from elsewhere calls it.
pub(crate) fn misread(
    story: &Story,
    ends: &[u32],
    found: &Disassembly,
    map: Map,
) -> Vec<(u32, u32)> {
    let mut auditor = Auditor::new(story, ends, found, map);
    auditor.fill();
    let spans = auditor.map.spans();
    let between = spans.split(|s| s.kind == Kind::Text);
    // Those before the first text and after the last are not between two.
    let inner = between.skip(1).filter(|gap| {
        gap.last()
            .is_some_and(|last| last.address + last.length < story.layout().length)
    });
    inner
        .filter_map(|gap| auditor.chain(gap))
        .flatten()
        .collect()
}

/// The number of bytes that have a property before each address.
struct Tally(Vec<u32>);

impl Tally {
    fn new(kinds: &[Kind], has: impl Fn(Kind) -> bool) -> Tally {
        let mut count = 0;
        let counts = kinds.iter().map(|&kind| {
            let before = count;
            count += u32::from(has(kind));
            before
        });
        let mut counts: Vec<u32> = counts.collect();
        counts.push(count);
        Tally(counts)
    }

    fn any(&self, from: u32, to: u32) -> bool {
        let count = |at: u32| self.0[self.0.len().min(at as usize + 1) - 1];
        count(from) < count(to)
    }
}

/// The parts of `parts`, in order of their start, without the bytes that an earlier one has.
fn apart(parts: impl Iterator<Item = (u32, u32)>) -> impl Iterator<Item = (u32, u32)> {
    parts.scan(0, |last, (from, to)| {
        let part = (from.max(*last), to);
        *last = to.max(*last);
        Some(part)
    })
}

struct Auditor<'a> {
    story: &'a Story,
    ends: &'a [u32],
    found: &'a Disassembly,
    map: Map,
    /// The ground of each instruction.
    grounds: HashMap<u32, Ground>,
    /// How many constants in code have each value, and those that are not in stranded code.
    constants: Vec<u32>,
    used: Vec<bool>,
    data: Vec<u32>,
    conflicts: Vec<Conflict>,
}

impl<'a> Auditor<'a> {
    fn new(story: &'a Story, ends: &'a [u32], found: &'a Disassembly, map: Map) -> Self {
        let data = map.words(story.memory(), found.start);
        let mut auditor = Auditor {
            story,
            ends,
            found,
            map,
            grounds: HashMap::new(),
            constants: vec![0; 1 << 16],
            used: data.iter().map(|&n| n != 0).collect(),
            data,
            conflicts: Vec::new(),
        };
        for routine in &found.routines {
            for line in &routine.code {
                auditor.grounds.insert(line.insn.pc, routine.ground);
                for value in constants(&line.insn).map(usize::from) {
                    auditor.constants[value] += 1;
                    auditor.used[value] |= routine.ground != Ground::Stranded;
                }
            }
        }
        auditor
    }

    /// The strongest ground of some instructions.
    fn ground(&self, claims: &[u32]) -> Ground {
        let grounds = claims.iter().filter_map(|pc| self.grounds.get(pc));
        grounds.min().copied().unwrap_or(Ground::Stranded)
    }

    fn finding(&self, address: u32, length: u32, text: bool) -> Finding {
        let (layout, xrefs) = (self.story.layout(), &self.found.xrefs);
        let packed = match text {
            true => layout.packed_string(address),
            false => layout.packed_routine(address),
        };
        let count = |list: Option<&Vec<u32>>| list.map_or(0, |pcs| pcs.len() as u32);
        let words = |counts: &[u32]| packed.map_or(0, |n| counts[usize::from(n)]);
        let names = Names {
            calls: count(xrefs.routines.get(&address)),
            prints: count(xrefs.strings.get(&address)),
            constants: words(&self.constants),
            data: words(&self.data),
        };
        Finding {
            address,
            length,
            names,
        }
    }

    fn conflict(&mut self, conflict: Clash, at: Finding, claims: Vec<u32>) {
        let ground = self.ground(&claims);
        self.conflicts.push(Conflict {
            at,
            conflict,
            ground,
            claims,
        });
    }

    /// Give all bytes a kind, and return the texts that nothing used names.
    fn fill(&mut self) -> Vec<Finding> {
        let kinds = &mut self.map.kinds;
        let high = kinds.len().min(self.found.start as usize);
        for kind in kinds[high..].iter_mut().filter(|k| **k == Kind::Data) {
            *kind = Kind::Unexplained;
        }
        self.contests();
        self.routines();
        self.calls();
        self.prints();
        let stranded_texts = self.gaps();
        self.pad();
        stranded_texts
    }

    /// The texts from the start to the end of a gap between two others, if the gap has a routine
    /// and unexplained bytes, but nothing that used code from outside calls and no other code.
    fn chain(&self, gap: &[Span]) -> Option<Vec<(u32, u32)>> {
        let has = |kind| gap.iter().any(|s| s.kind == kind);
        let known = |s: &Span| matches!(s.kind, Kind::Routine | Kind::Unexplained | Kind::Padding);
        if !(has(Kind::Routine) && has(Kind::Unexplained) && gap.iter().all(known)) {
            return None;
        }
        let last = gap.last()?;
        let (mut at, limit) = (gap[0].address, last.address + last.length);
        let gap = at..limit;
        let routines = &self.found.routines;
        let first = routines.partition_point(|r| r.start() < at);
        let inside = first..routines.partition_point(|r| r.start() < limit);
        let is_used = |pc: &u32| !gap.contains(pc) && self.ground(&[*pc]) != Ground::Stranded;
        let is_called = |r: &Routine| {
            let calls = self.found.xrefs.routines.get(&r.start());
            r.ground == Ground::Reached || calls.is_some_and(|pcs| pcs.iter().any(is_used))
        };
        // What starts before the gap can have a part of it.
        let goes_in = |r: &Routine| r.entry.max(r.code.last().map_or(0, |l| l.insn.next)) > at;
        if routines[inside].iter().any(is_called) || routines[..first].iter().any(goes_in) {
            return None;
        }
        let mut texts = Vec::new();
        loop {
            let (from, _) = self.story.layout().string_from(at)?;
            if from >= limit {
                return (from == limit).then_some(texts);
            }
            at = self
                .ends
                .get(from as usize)
                .copied()
                .filter(|&end| end != 0)?;
            if !self.is_text(from) {
                return None;
            }
            texts.push((from, at));
        }
    }

    fn run(mut self) -> Audit {
        let stranded_texts = self.fill();
        let spans = self.map.spans();
        let mut bytes: BTreeMap<Kind, u32> = Kind::ALL.into_iter().map(|kind| (kind, 0)).collect();
        for span in &spans {
            *bytes.entry(span.kind).or_default() += span.length;
        }
        let stranded = self.found.routines.iter();
        let stranded = stranded.filter(|r| r.ground == Ground::Stranded);
        let unexplained = spans.iter().filter(|s| s.kind == Kind::Unexplained);
        let mut conflicts = std::mem::take(&mut self.conflicts);
        conflicts.sort_by_key(|c| (c.at.address, c.conflict));
        Audit {
            schema: SCHEMA,
            version: self.found.version,
            sha256: self.found.sha256.clone(),
            length: self.story.layout().length,
            bytes,
            conflicts,
            stranded_routines: stranded
                .map(|r| self.finding(r.start(), r.size(), false))
                .collect(),
            stranded_texts,
            unexplained: unexplained
                .map(|s| self.finding(s.address, s.length, true))
                .collect(),
            spans,
        }
    }

    /// Routines whose claims refute each other.
    fn contests(&mut self) {
        let mut contests: BTreeMap<(u32, u32, Ground), Vec<u32>> = BTreeMap::new();
        for c in &self.found.contests {
            let key = (c.address, c.length, c.ground);
            contests.entry(key).or_default().push(c.pc);
        }
        for ((address, length, ground), mut claims) in contests {
            claims.extend(
                self.found
                    .xrefs
                    .routines
                    .get(&address)
                    .into_iter()
                    .flatten(),
            );
            claims.sort_unstable();
            claims.dedup();
            self.conflicts.push(Conflict {
                at: self.finding(address, length, false),
                conflict: Clash::Overlap,
                ground,
                claims,
            });
        }
    }

    /// Give the routines their bytes, and find those that meet a table or each other.
    fn routines(&mut self) {
        let found = self.found;
        let tables = Tally::new(&self.map.kinds, |kind| {
            !matches!(kind, Kind::Data | Kind::Unexplained)
        });
        let callers = |address| {
            found
                .xrefs
                .routines
                .get(&address)
                .cloned()
                .unwrap_or_default()
        };
        let mut parts = Vec::new();
        for r in &found.routines {
            // The first instruction makes the claim of a routine that no instruction calls.
            let claims = |pcs: Vec<u32>| if pcs.is_empty() { vec![r.entry] } else { pcs };
            let header = r.address.map(|address| (address, r.entry, None));
            let code = r.code.iter().map(|l| (l.insn.pc, l.insn.next, Some(l)));
            let own = parts.len();
            parts.extend(header.into_iter().chain(code));
            if parts[own..].iter().any(|p| tables.any(p.0, p.1)) {
                let at = self.finding(r.start(), r.size(), false);
                self.conflict(Clash::Overlap, at, claims(callers(r.start())));
            }
        }
        parts.sort_by_key(|p| (p.0, p.1));
        let mut inside: BTreeMap<u32, (u32, Vec<u32>)> = BTreeMap::new();
        for (part, clear) in parts.iter().zip(apart(parts.iter().map(|p| (p.0, p.1)))) {
            if clear.0 != part.0 {
                match part.2 {
                    Some(line) => {
                        inside.insert(part.0, (line.insn.next - part.0, Vec::new()));
                    }
                    None => {
                        let at = self.finding(part.0, part.1 - part.0, false);
                        self.conflict(Clash::Call, at, callers(part.0));
                    }
                }
            }
            self.map.fill(clear.0, clear.1, Kind::Routine);
        }
        // What only follows an instruction is no jump.
        for line in parts.iter().filter_map(|p| p.2) {
            for to in line.successors.iter().filter(|&&to| to != line.insn.next) {
                if let Some((_, sources)) = inside.get_mut(to) {
                    sources.push(line.insn.pc);
                }
            }
        }
        for (address, (length, sources)) in inside {
            if !sources.is_empty() {
                let at = self.finding(address, length, false);
                self.conflict(Clash::Jump, at, sources);
            }
        }
    }

    /// Find constant calls to what is not listed, unless a text has taken its place.
    fn calls(&mut self) {
        let found = self.found;
        let listed = |address| {
            let place = found.routines.binary_search_by_key(&address, |r| r.start());
            place.is_ok_and(|n| found.routines[n].address.is_some())
        };
        let contested: HashSet<u32> = self.conflicts.iter().map(|c| c.at.address).collect();
        for (&address, claims) in &found.xrefs.routines {
            if !listed(address) && !contested.contains(&address) {
                let at = self.finding(address, 0, false);
                self.conflict(Clash::Call, at, claims.clone());
            }
        }
    }

    /// Give the texts that used code prints their bytes, and find the claims to what is code or no
    /// text.
    fn prints(&mut self) {
        let found = self.found;
        let code = Tally::new(&self.map.kinds, |kind| kind == Kind::Routine);
        let mut texts = Vec::new();
        // The program can write what it prints from dynamic memory.
        let fixed = self.story.layout().static_base..;
        for (&address, claims) in found.xrefs.strings.range(fixed) {
            let end = self.ends.get(address as usize).copied().unwrap_or(0);
            if end == 0 || self.story.text(address).is_err() {
                let at = self.finding(address, 0, true);
                self.conflict(Clash::Print, at, claims.clone());
            } else if code.any(address, end) {
                let at = self.finding(address, end - address, true);
                self.conflict(Clash::Overlap, at, claims.clone());
            } else if self.ground(claims) != Ground::Stranded {
                texts.push((address, end));
            }
        }
        for (from, to) in apart(texts.into_iter()) {
            self.map.claim(from, to);
        }
    }

    /// Whether the bytes are a text whose characters are all defined.
    fn is_text(&self, address: u32) -> bool {
        let text = self.story.text(address);
        text.is_ok_and(|(text, _)| !text.contains(char::REPLACEMENT_CHARACTER))
    }

    /// Split the free bytes into texts that follow each other. In each run, those from the first to
    /// the last that something used names are text. Return those among them that nothing used
    /// names.
    fn gaps(&mut self) -> Vec<Finding> {
        let layout = self.story.layout();
        let mut stranded = Vec::new();
        let gaps = self.map.spans();
        for gap in gaps.iter().filter(|s| s.kind == Kind::Unexplained) {
            let (mut at, limit) = (gap.address, gap.address + gap.length);
            let text = |at: u32| self.map.kinds.get(at as usize) == Some(&Kind::Text);
            let (mut before, after) = (text(at.wrapping_sub(1)), text(limit));
            let mut run: Vec<(u32, u32, bool)> = Vec::new();
            let mut runs = Vec::new();
            while let Some((from, packed)) = layout.string_from(at) {
                // The last can end with the text that follows the gap.
                let end = self.ends.get(from as usize).copied().unwrap_or(0);
                let within = end <= limit || after && end == self.ends[limit as usize];
                if from >= limit || end == 0 || !within {
                    break;
                }
                at = end;
                if self.is_text(from) {
                    run.push((from, end.min(limit), self.used[usize::from(packed)]));
                } else {
                    runs.push((before, std::mem::take(&mut run), false));
                    before = false;
                }
            }
            let close = after && layout.string_from(at).is_none_or(|(next, _)| next >= limit);
            runs.push((before, run, close));
            for (before, run, after) in runs {
                let used = |t: &(u32, u32, bool)| t.2;
                let first = if before {
                    Some(0)
                } else {
                    run.iter().position(used)
                };
                let last = match after {
                    true => Some(run.len()),
                    false => run.iter().rposition(used).map(|n| n + 1),
                };
                let texts = match (first, last) {
                    (Some(first), Some(last)) => &run[first..last],
                    _ => &[],
                };
                for &(from, to, used) in texts {
                    self.map.fill(from, to, Kind::Text);
                    if !used {
                        stranded.push((from, to));
                    }
                }
            }
        }
        let finding = |(from, to)| self.finding(from, to - from, true);
        stranded.into_iter().map(finding).collect()
    }

    /// Find the padding in what is left.
    fn pad(&mut self) {
        let unit = self.story.layout().unit();
        for span in self.map.spans() {
            if span.kind == Kind::Unexplained {
                let (from, to) = (span.address, span.address + span.length);
                let bytes = &self.story.bytes()[from as usize..to as usize];
                let used = bytes
                    .iter()
                    .rposition(|&b| b != 0)
                    .map_or(0, |n| n as u32 + 1);
                let start = if span.length < unit {
                    from
                } else {
                    from + used
                };
                self.map.fill(start, to, Kind::Padding);
            }
        }
    }
}

impl Audit {
    pub fn listing(&self, out: &mut impl Write) -> io::Result<()> {
        writeln!(out, "version {} sha256 {}", self.version, self.sha256)?;
        for (kind, count) in &self.bytes {
            writeln!(out, "{count:8} {}", kind.name())?;
        }
        writeln!(out, "{:8} total", self.length)?;
        for c in &self.conflicts {
            let kind = format!("{:?}", c.conflict).to_lowercase();
            let ground = format!("{:?}", c.ground).to_lowercase();
            let label = if c.is_error() { "conflict" } else { "hint" };
            write!(out, "{label} {kind} {} by {ground} code at", c.at)?;
            c.claims
                .iter()
                .try_for_each(|pc| write!(out, " {pc:05x}"))?;
            writeln!(out)?;
        }
        for (name, list) in [
            ("stranded routine", &self.stranded_routines),
            ("stranded text", &self.stranded_texts),
            ("unexplained", &self.unexplained),
        ] {
            list.iter().try_for_each(|f| writeln!(out, "{name} {f}"))?;
        }
        Ok(())
    }
}

impl Display for Finding {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let n = self.names;
        write!(
            f,
            "{:05x} length {:x} named by {} calls {} prints {} constants {} words",
            self.address, self.length, n.calls, n.prints, n.constants, n.data
        )
    }
}
