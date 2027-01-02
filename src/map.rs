//! The parts of a story that the header names.
use crate::{
    Story,
    layout::{HEADER, Memory},
};
use serde::Serialize;

/// Consecutive bytes of one kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Span {
    pub address: u32,
    pub length: u32,
    pub kind: Kind,
}

/// What a byte is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Header,
    /// A table that the Standard defines.
    Table,
    /// Other bytes below the first routine and high memory.
    Data,
    Routine,
    Text,
    /// Zeros, or less than a packed unit before the next thing.
    Padding,
    Unexplained,
}

impl Kind {
    pub const ALL: [Kind; 7] = [
        Kind::Header,
        Kind::Table,
        Kind::Data,
        Kind::Routine,
        Kind::Text,
        Kind::Padding,
        Kind::Unexplained,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Kind::Header => "header",
            Kind::Table => "table",
            Kind::Data => "data",
            Kind::Routine => "routine",
            Kind::Text => "text",
            Kind::Padding => "padding",
            Kind::Unexplained => "unexplained",
        }
    }
}

/// The kind of each byte that is known without code.
#[derive(Clone)]
pub(crate) struct Map {
    /// `Data` where nothing is known.
    pub kinds: Vec<Kind>,
    /// The parts of tables that hold values of the program.
    values: Vec<(u32, u32)>,
}

/// The number of global variables (S 6.2).
const GLOBALS: u32 = 240;

impl Map {
    pub fn new(story: &Story) -> Map {
        let layout = story.layout();
        let memory = story.memory();
        let mut map = Map {
            kinds: vec![Kind::Data; layout.length as usize],
            values: Vec::new(),
        };
        let tables = if layout.abbreviations == 0 {
            3
        } else {
            usize::MAX
        };
        for (n, (at, size)) in story.texts().tables().take(tables).enumerate() {
            // The first three are tables and the others are texts.
            let kind = if n < 3 { Kind::Table } else { Kind::Text };
            map.fill(at, at + size, kind);
        }
        map.fill(layout.globals, layout.globals + 2 * GLOBALS, Kind::Table);
        map.values
            .push((layout.globals, layout.globals + 2 * GLOBALS));
        if let Ok(objects) = story.objects()
            && let Ok(table) = story.object_table(&objects)
        {
            map.fill(table.entries.0, table.entries.1, Kind::Table);
            for (from, to) in table.properties {
                map.fill(from, to, Kind::Table);
            }
            let properties = objects.iter().flat_map(|o| &o.properties);
            map.values
                .extend(properties.map(|p| (p.address, p.address + p.data.len() as u32)));
        }
        if let Ok(words) = story.dictionary() {
            let last = words.last().map(|w| (w.address, w.data.len() as u32));
            let encoded = u32::from(layout.format().word_bytes());
            let head = memory.byte(layout.dictionary).map_or(0, u32::from) + 4;
            let end = last.map_or(layout.dictionary + head, |(at, data)| at + encoded + data);
            map.fill(layout.dictionary, end, Kind::Table);
            let values = |at| (at + encoded, at + encoded + last.map_or(0, |l| l.1));
            map.values.extend(words.iter().map(|w| values(w.address)));
        }
        if layout.version >= 5
            && let Ok(at @ 1..) = memory.word(retrochipmap::zmachine::HEADER_EXTENSION)
            && let Ok(count) = memory.word(at.into())
        {
            let at = u32::from(at);
            map.fill(at, at + 2 + 2 * u32::from(count), Kind::Table);
        }
        map.fill(0, HEADER, Kind::Header);
        map
    }

    pub fn fill(&mut self, from: u32, to: u32, kind: Kind) {
        let size = self.kinds.len();
        let to = size.min(to as usize);
        self.kinds[to.min(from as usize)..to].fill(kind);
    }

    /// Fill the bytes that have no better kind.
    pub fn claim(&mut self, from: u32, to: u32) {
        for kind in &mut self.kinds[from as usize..to as usize] {
            if matches!(kind, Kind::Data | Kind::Unexplained) {
                *kind = Kind::Text;
            }
        }
    }

    /// Consecutive bytes of one kind.
    pub fn spans(&self) -> Vec<Span> {
        let mut address = 0;
        let runs = self.kinds.chunk_by(|a, b| a == b);
        let span = |run: &[Kind]| {
            let length = run.len() as u32;
            address += length;
            Span {
                address: address - length,
                length,
                kind: run[0],
            }
        };
        runs.map(span).collect()
    }

    /// How many words of data before an address have each value.
    pub fn words(&self, memory: Memory, end: u32) -> Vec<u32> {
        let mut counts = vec![0; 1 << 16];
        for at in self.places(end) {
            if let Ok(word) = memory.word(at) {
                counts[usize::from(word)] += 1;
            }
        }
        counts
    }

    /// The addresses of the words of data before an address. A word can start at any byte, and the
    /// text of the dictionary, the names and relatives of objects and other tables have none.
    pub fn places(&self, end: u32) -> impl Iterator<Item = u32> {
        let runs = self.spans().into_iter();
        let data = runs.filter(|run| run.kind == Kind::Data);
        let data = data.map(|run| (run.address, run.address + run.length));
        let all = self.values.iter().copied().chain(data);
        all.flat_map(move |(from, to)| from..to.min(end).saturating_sub(1))
    }
}
