//! What no run of a story changes, shared by all machines.
use crate::{
    Insn, Op, Operand, Story, Target,
    layout::{Error, Layout, Memory},
    native::{HOT, Native},
    opcode::number,
    snapshot::{Page, pages},
};
use std::{
    collections::HashMap,
    ops::Range,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
};
use xxhash_rust::xxh3::xxh3_128;

/// The most Z-characters of a word in a dictionary (S 13.3), of which each letter needs at least one.
pub(crate) const LETTERS: usize = 9;

/// The addresses that 16 bits reach.
pub(crate) const WINDOW: usize = 1 << 16;

/// Where an operand comes from.
pub(crate) mod kind {
    pub const CONSTANT: u16 = 0;
    pub const LOCAL: u16 = 1;
    pub const GLOBAL: u16 = 2;
    pub const STACK: u16 = 3;
}

/// The combinations of the kinds of two operands.
pub(crate) const SHAPES: usize = 16;

/// Targets of branches that return.
pub(crate) const RETURN: Range<u32> = u32::MAX - 1..u32::MAX;

/// An instruction with its operands resolved.
#[derive(Clone, Copy)]
pub(crate) struct Code {
    pub next: u32,
    /// Where the branch leads, `RETURN.start` plus the value that it returns, or the inline text.
    /// For a call what `Header::pack` makes of the routine if that is known.
    pub target: u32,
    /// Constants, numbers of locals from 0 and addresses of globals. 0 when absent.
    pub operands: [u16; 8],
    /// Two bits of `kind` for each operand, from the lowest.
    pub kinds: u16,
    pub count: u8,
    /// Whether the branch is taken on true.
    pub when: bool,
    /// The place in `Handlers::TABLE`.
    pub handler: u16,
    pub op: Op,
    pub store: Option<u8>,
}

/// An instruction and whether machine code can start there, which changes at most once: all threads
/// read this all the time.
pub(crate) struct Known {
    pub code: Code,
    pub ready: AtomicBool,
}

impl Known {
    pub fn new(code: Code) -> Known {
        let ready = AtomicBool::new(false);
        Known { code, ready }
    }

    /// Whether machine code can start here.
    #[inline(always)]
    pub fn has_code(&self) -> bool {
        self.ready.load(Relaxed)
    }
}

/// The address of a global variable. One beyond the window becomes its last byte, where no word is.
pub(crate) fn global(layout: &Layout, variable: u8) -> u16 {
    let address = layout.globals + 2 * (u32::from(variable) - 16);
    address.try_into().unwrap_or(u16::MAX)
}

/// The parts of a routine header that a call needs.
#[derive(Clone, Copy)]
pub(crate) struct Header {
    /// The first instruction. The initial values of locals end there.
    pub entry: u32,
    pub locals: u8,
    /// Whether the locals start as 0.
    pub zero: bool,
}

impl Header {
    pub fn new(memory: Memory, layout: &Layout, routine: u32) -> Option<Header> {
        let (entry, locals) = layout.header(memory, routine).ok()?;
        let mut values = routine + 1..entry;
        Some(Header {
            entry,
            locals: locals as u8,
            zero: values.all(|at| memory.byte(at).is_ok_and(|byte| byte == 0)),
        })
    }

    /// The address in the low bits, which reach beyond the largest story, and above them the rest
    /// and a bit that tells this from 0.
    pub fn pack(self) -> u32 {
        1 << 31 | u32::from(self.zero) << 30 | u32::from(self.locals) << 24 | self.entry
    }

    #[inline(always)]
    fn unpack(from: u32) -> Option<Header> {
        (from >> 31 != 0).then_some(Header {
            entry: from & 0xff_ffff,
            locals: (from >> 24 & 15) as u8,
            zero: from >> 30 & 1 != 0,
        })
    }
}

impl Code {
    /// The routine that the instruction calls, if it is a call and that is known.
    pub fn callee(&self) -> Option<Header> {
        self.header().filter(|_| self.calls())
    }

    pub fn calls(&self) -> bool {
        usize::from(self.handler) / SHAPES == number::Call as usize
    }

    /// The header of the routine that a call names, if it is a constant and cannot change.
    #[inline(always)]
    pub fn header(&self) -> Option<Header> {
        Header::unpack(self.target)
    }

    pub fn new(insn: &Insn, memory: Memory, layout: &Layout) -> Code {
        let mut operands = [0; 8];
        let mut kinds = 0;
        for (n, operand) in insn.operands().iter().enumerate() {
            let (kind, value) = match *operand {
                Operand::Large(value) => (kind::CONSTANT, value),
                Operand::Small(value) => (kind::CONSTANT, value.into()),
                Operand::Variable(0) => (kind::STACK, 0),
                Operand::Variable(v @ 1..16) => (kind::LOCAL, u16::from(v) - 1),
                Operand::Variable(v) => (kind::GLOBAL, global(layout, v)),
            };
            operands[n] = value;
            kinds |= kind << (2 * n);
        }
        let target = insn.branch.map(|b| match b.to {
            Target::Return(value) => RETURN.start + u32::from(value),
            Target::Address(to) => to,
        });
        // What can return after it has written goes the way on which writes can be taken back.
        let twice = matches!(
            insn.op,
            Op::IncChk | Op::DecChk | Op::GetSibling | Op::GetChild
        ) && target.is_some_and(|t| t >= RETURN.start);
        let call = matches!(
            insn.op,
            Op::Call
                | Op::CallVs
                | Op::CallVs2
                | Op::Call1s
                | Op::Call2s
                | Op::Call1n
                | Op::Call2n
                | Op::CallVn
                | Op::CallVn2
        );
        let known = call && kinds & 3 == kind::CONSTANT && operands[0] != 0;
        let routine =
            Some(layout.routine(operands[0])).filter(|&r| known && r >= layout.static_base);
        let header = routine.and_then(|r| Header::new(memory, layout, r));
        // All calls are one operation.
        let number = match insn.op {
            _ if twice => number::COUNT,
            _ if call => number::Call as usize,
            op => op as usize,
        };
        Code {
            next: insn.next,
            target: target
                .or(insn.text)
                .or(header.map(Header::pack))
                .unwrap_or(0),
            operands,
            kinds,
            count: insn.operands().len() as u8,
            when: insn.branch.is_some_and(|b| b.when),
            handler: (number * SHAPES) as u16 + kinds % SHAPES as u16,
            op: insn.op,
            store: insn.store,
        }
    }
}

/// Values by address from `base`, each made once and read without locks.
pub(crate) struct Lazy<T> {
    base: u32,
    items: Vec<OnceLock<T>>,
}

/// The instructions that are known of a program without a cache.
pub(crate) static NONE: Lazy<Known> = Lazy {
    base: 0,
    items: Vec::new(),
};

impl<T> Lazy<T> {
    fn new(range: Range<u32>) -> Self {
        Lazy {
            base: range.start,
            items: range.map(|_| OnceLock::new()).collect(),
        }
    }

    #[inline(always)]
    fn place(&self, address: u32) -> Option<&OnceLock<T>> {
        self.items.get(address.wrapping_sub(self.base) as usize)
    }

    #[inline(always)]
    pub fn get(&self, address: u32) -> Option<&T> {
        self.place(address)?.get()
    }

    /// The value of an address, made if it is not there. None if the address cannot have one.
    pub fn or_make(&self, address: u32, make: impl FnOnce() -> T) -> Option<&T> {
        Some(self.place(address)?.get_or_init(make))
    }

    /// Whether the address is one that can have a value.
    pub fn covers(&self, address: u32) -> bool {
        self.place(address).is_some()
    }
}

/// What is decoded once. All addresses are those of static and high memory.
pub(crate) struct Cache {
    pub code: Arc<Lazy<Known>>,
    /// Texts, valid while `tables` are as in the story.
    pub texts: Lazy<Box<str>>,
    /// The parts of dynamic memory that give text its meaning.
    pub tables: Vec<Range<usize>>,
    /// The dictionary of the header, if it is not in dynamic memory.
    pub words: Option<Words>,
}

/// A dictionary that cannot change.
pub(crate) struct Words {
    /// The entries by their encoded text.
    pub index: HashMap<u64, u16>,
    /// Whether each ZSCII code separates words.
    pub separators: [bool; 256],
    /// Whether the letters that text is encoded with cannot change either.
    pub fixed: bool,
}

impl Words {
    fn new(memory: Memory, layout: &Layout) -> Option<Words> {
        let entries = Entries::new(memory, layout, layout.dictionary).ok()?;
        let mut separators = [false; 256];
        for at in layout.dictionary + 1..entries.first - 3 {
            separators[usize::from(memory.byte(at).ok()?)] = true;
        }
        Some(Words {
            index: entries.index()?,
            separators,
            fixed: layout.alphabet == 0 || layout.alphabet >= layout.static_base,
        })
    }
}

/// The dictionary entries of the words that a machine has looked up last. A word is as many letters
/// as a dictionary can tell apart.
pub(crate) struct Recent([(u128, u16); 256]);

impl Recent {
    pub fn new() -> Box<Recent> {
        Box::new(Recent([(0, 0); 256]))
    }

    /// The entry of a word that is not empty, found by a function if it is not here.
    #[inline(always)]
    pub fn find(&mut self, word: &[u8], find: impl FnOnce() -> u16) -> u16 {
        let word = &word[..word.len().min(LETTERS)];
        let key = word.iter().fold(1, |key, &c| key << 8 | u128::from(c));
        let mixed = (key as u64 ^ (key >> 64) as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        let place = &mut self.0[(mixed >> 56) as usize];
        if place.0 != key {
            *place = (key, find());
        }
        place.1
    }
}

/// A story in the form in which machines run it.
pub struct Program {
    story: Arc<Story>,
    pub(crate) cache: Option<Cache>,
    pub(crate) native: Option<Native>,
    /// The hash of the story, which tells whether a snapshot is of the same one.
    pub(crate) hash: u128,
    /// Dynamic memory before the start.
    pub(crate) pages: Arc<[Page]>,
    /// Whether the checksum of the header is right.
    pub(crate) genuine: bool,
}

impl Program {
    pub fn new(story: Story) -> Arc<Program> {
        Program::compiled(story, HOT)
    }

    /// A program whose code becomes machine code after an instruction has run this many times. Less
    /// is better for many turns and more for few.
    pub fn compiled(story: Story, after: u16) -> Arc<Program> {
        Program::cached(story, Some(after))
    }

    /// A program that never becomes machine code.
    pub fn interpreted(story: Story) -> Arc<Program> {
        Program::cached(story, None)
    }

    fn cached(story: Story, after: Option<u16>) -> Arc<Program> {
        let story = Arc::new(story);
        let layout = *story.layout();
        let range = layout.static_base.min(layout.length)..layout.length;
        let text = story.texts();
        let changing = |(at, size): (u32, u32)| {
            let end = (at + size).min(range.start);
            (at < end).then_some(at as usize..end as usize)
        };
        let code = Arc::new(Lazy::new(range.clone()));
        let native = after.map(|after| Native::new(&story, &code, after));
        let cache = Cache {
            code,
            texts: Lazy::new(range.clone()),
            tables: merge(text.tables().filter_map(changing).collect()),
            words: Some(layout.dictionary)
                .filter(|at| range.contains(at))
                .and_then(|_| Words::new(story.memory(), &layout)),
        };
        Program::with(story, Some(cache), native)
    }

    /// A program that decodes every instruction and text each time it runs.
    pub fn uncached(story: Story) -> Arc<Program> {
        Program::with(Arc::new(story), None, None)
    }

    fn with(story: Arc<Story>, cache: Option<Cache>, native: Option<Native>) -> Arc<Program> {
        let checksum = story.checksum();
        let layout = story.layout();
        let length = layout.length as usize;
        let window = &story.bytes()[..length.min(WINDOW)];
        Arc::new(Program {
            pages: pages(window, length.min(layout.static_base as usize)),
            genuine: checksum.header == checksum.computed,
            hash: xxh3_128(story.bytes()),
            cache,
            native,
            story,
        })
    }

    /// The bytes of machine code that have been made for the story.
    pub fn machine_code(&self) -> usize {
        self.native.as_ref().map_or(0, |native| native.size())
    }

    /// Wait until all code that is hot now has become machine code.
    #[doc(hidden)]
    pub fn settle(&self) {
        self.native.iter().for_each(Native::settle);
    }

    pub fn story(&self) -> &Story {
        &self.story
    }

    /// The ZSCII code of a character, for `Input::Key`.
    pub fn zscii(&self, c: char) -> Option<u8> {
        self.story.texts().zscii(c)
    }
}

/// The same bytes in as few ranges as possible.
fn merge(mut ranges: Vec<Range<usize>>) -> Vec<Range<usize>> {
    ranges.sort_unstable_by_key(|r| r.start);
    let mut merged: Vec<Range<usize>> = Vec::new();
    for range in ranges {
        match merged.last_mut() {
            Some(last) if range.start <= last.end => last.end = last.end.max(range.end),
            _ => merged.push(range),
        }
    }
    merged
}

/// The entries of a dictionary (S 13).
pub(crate) struct Entries<'a> {
    memory: Memory<'a>,
    first: u32,
    size: u32,
    count: u32,
    encoded: u32,
}

impl<'a> Entries<'a> {
    pub fn new(memory: Memory<'a>, layout: &Layout, dictionary: u32) -> Result<Self, Error> {
        let at = dictionary + 1 + u32::from(memory.byte(dictionary)?);
        Ok(Entries {
            memory,
            first: at + 3,
            size: memory.byte(at)?.into(),
            count: u32::from((memory.word(at + 1)? as i16).unsigned_abs()),
            encoded: if layout.version == 3 { 4 } else { 6 },
        })
    }

    /// The addresses and the encoded texts.
    fn iter(&self) -> impl Iterator<Item = Result<(u64, u16), Error>> {
        (0..self.count).map(|n| {
            let address = self.first + n * self.size;
            let text = (0..self.encoded).try_fold(0, |text, n| {
                Ok(text << 8 | u64::from(self.memory.byte(address + n)?))
            })?;
            Ok((text, address as u16))
        })
    }

    /// The first address of each text, if the whole dictionary can be read.
    fn index(&self) -> Option<HashMap<u64, u16>> {
        let mut index = HashMap::new();
        for entry in self.iter() {
            let (text, address) = entry.ok()?;
            index.entry(text).or_insert(address);
        }
        Some(index)
    }

    /// The address of the first entry, the size of each and their number.
    pub fn parts(&self) -> (u32, u32, u32) {
        (self.first, self.size, self.count)
    }

    /// The first entry with an encoded text, or 0.
    pub fn find(&self, text: u64) -> Result<u16, Error> {
        let found = self
            .iter()
            .find(|e| !matches!(e, Ok((other, _)) if *other != text));
        Ok(found.transpose()?.map_or(0, |(_, address)| address))
    }
}
