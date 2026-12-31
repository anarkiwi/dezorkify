//! States of a machine that share what is the same.
use crate::{
    InputError, Machine,
    machine::{Random, State},
    native::Call,
    program::WINDOW,
};
use std::{
    collections::{BTreeMap, VecDeque},
    hash::{Hash, Hasher},
    ops::Range,
    ptr,
    sync::Arc,
};
use xxhash_rust::xxh3::{Xxh3, xxh3_64};

pub(crate) const PAGE: usize = 256;

/// A page of dynamic memory with its hash.
pub(crate) struct Page {
    hash: u64,
    pub bytes: [u8; PAGE],
}

impl Page {
    fn new(bytes: &[u8; PAGE]) -> Page {
        Page {
            hash: xxh3_64(bytes),
            bytes: *bytes,
        }
    }

    /// The hash of the bytes that count, which is that of the page if all do.
    fn hash_of(&self, counts: Option<&[bool; PAGE]>) -> u64 {
        counts.map_or(self.hash, |counts| {
            let mut left = self.bytes;
            let bytes = left.iter_mut().zip(counts);
            bytes.for_each(|(byte, &counts)| *byte *= u8::from(counts));
            xxh3_64(&left)
        })
    }

    /// Whether the bytes that count are the same.
    fn same(a: &Page, b: &Page, counts: Option<&[bool; PAGE]>) -> bool {
        ptr::eq(a, b)
            || match counts {
                None => a.hash == b.hash && a.bytes == b.bytes,
                Some(counts) => {
                    // Without an early end the loop runs on vectors. Most pages are the same.
                    let bytes = a.bytes.iter().zip(&b.bytes).zip(counts);
                    let differs = |((a, b), &counts): ((&u8, &u8), _)| (a ^ b) * u8::from(counts);
                    bytes.map(differs).fold(0, |all, one| all | one) == 0
                }
            }
    }
}

/// The pages of dynamic memory. None is the page of the story, so that a snapshot counts references
/// only to pages that have changed since the start. What follows dynamic memory in the last page is
/// static.
pub(crate) type Pages = Arc<[Option<Arc<Page>>]>;

/// The pages of the first `size` bytes of a story.
pub(crate) fn pages(bytes: &[u8], size: usize) -> Arc<[Page]> {
    let page = |bytes: &[u8]| {
        let mut page = [0; PAGE];
        page[..bytes.len()].copy_from_slice(bytes);
        Page::new(&page)
    };
    let pages = bytes.chunks(PAGE).take(size.div_ceil(PAGE));
    pages.map(page).collect()
}

/// The page that stands in `Pages`, given that of the story.
fn page<'a>(first: &'a Page, now: &'a Option<Arc<Page>>) -> &'a Page {
    now.as_deref().unwrap_or(first)
}

/// The state of play (S 6.1).
#[derive(Clone)]
pub(crate) struct Play {
    pub pages: Pages,
    /// The size of dynamic memory.
    pub size: usize,
    pub calls: Box<[Call]>,
    pub stack: Box<[u16]>,
    pub pc: u32,
}

impl Play {
    /// The pages, given those of the story.
    fn pages<'a>(&'a self, first: &'a [Page]) -> impl Iterator<Item = &'a Page> {
        first
            .iter()
            .zip(&*self.pages)
            .map(|(first, now)| page(first, now))
    }
}

/// A saved state of play and where the instruction that saved it stores its result.
pub(crate) type Undo = Arc<(Play, Option<u8>)>;

/// The levels of undo, oldest first. None if there are none, so that nothing is counted.
pub(crate) type Levels = Option<Arc<VecDeque<Undo>>>;

/// The upper window. Rows follow each other.
#[derive(Clone)]
pub(crate) struct Upper {
    /// None if there are none, so that nothing is counted.
    pub cells: Option<Arc<[u16]>>,
    pub columns: usize,
}

impl Upper {
    pub fn cells(&self) -> &[u16] {
        self.cells.as_deref().unwrap_or(&[])
    }
}

pub(crate) struct Whole {
    /// `Program::hash`
    pub story: u128,
    /// The pages of the story.
    pub first: Arc<Arc<[Page]>>,
    pub play: Play,
    pub random: Random,
    pub state: State,
    pub undo: Levels,
    pub upper: Upper,
}

impl Whole {
    fn levels(&self) -> impl Iterator<Item = &Undo> {
        self.undo.iter().flat_map(|levels| &**levels)
    }

    fn pages(&self) -> impl Iterator<Item = &Page> {
        self.play.pages(&self.first)
    }

    /// Whether two states of play are equal apart from what a mask leaves out. The first is of this
    /// snapshot and the second of the other.
    fn same_play(&self, other: &Whole, (a, b): (&Play, &Play), mask: &Mask) -> bool {
        let mut pages = a
            .pages(&self.first)
            .zip(b.pages(&other.first))
            .zip(mask.pages());
        a.pc == b.pc
            && a.stack == b.stack
            && a.calls == b.calls
            && pages.all(|((a, b), counts)| Page::same(a, b, counts))
    }
}

/// What a comparison of snapshots leaves out.
#[derive(Clone, Debug)]
pub struct Mask {
    /// The places of pages, in order, with the bytes that count in each.
    pages: Vec<(usize, [bool; PAGE])>,
    random: bool,
}

impl Mask {
    /// Leave out ranges of addresses, and the state of random numbers if `random` is true.
    pub fn new(ranges: &[Range<u32>], random: bool) -> Mask {
        let mut pages = BTreeMap::new();
        for range in ranges {
            let end = range.end.min(WINDOW as u32) as usize;
            let mut at = range.start as usize;
            while at < end {
                let (page, first) = (at / PAGE, at % PAGE);
                let last = PAGE.min(first + end - at);
                pages.entry(page).or_insert([true; PAGE])[first..last].fill(false);
                at += last - first;
            }
        }
        let pages = pages.into_iter().collect();
        Mask { pages, random }
    }

    /// The bytes that count in each of the first pages, if not all do.
    fn pages(&self) -> impl Iterator<Item = Option<&[bool; PAGE]>> {
        let mut rest = self.pages.iter().peekable();
        (0..).map(move |n| Some(&rest.next_if(|(page, _)| *page == n)?.1))
    }
}

/// A state of a machine. It is cheap to clone, and a machine for the same story can restore it.
#[derive(Clone)]
pub struct Snapshot(pub(crate) Arc<Whole>);

impl Snapshot {
    /// The hash of all that equality compares.
    pub fn hash(&self) -> u64 {
        self.hash_without(&Mask::new(&[], false))
    }

    /// The hash of all that `same_without` compares.
    pub fn hash_without(&self, mask: &Mask) -> u64 {
        let Whole {
            play,
            random,
            state,
            ..
        } = &*self.0;
        let random = (!mask.random).then_some(random);
        let memory = self.memory_hash_without(mask);
        let mut hasher = Xxh3::new();
        (memory, &play.calls, &play.stack, play.pc, random, state).hash(&mut hasher);
        hasher.finish()
    }

    /// The hash of dynamic memory.
    pub fn memory_hash(&self) -> u64 {
        self.memory_hash_without(&Mask::new(&[], false))
    }

    fn memory_hash_without(&self, mask: &Mask) -> u64 {
        let mut hasher = Xxh3::new();
        for (page, counts) in self.0.pages().zip(mask.pages()) {
            hasher.write_u64(page.hash_of(counts));
        }
        hasher.finish()
    }

    /// Whether both are equal apart from what a mask leaves out.
    pub fn same_without(&self, other: &Snapshot, mask: &Mask) -> bool {
        let (a, b) = (&*self.0, &*other.0);
        Arc::ptr_eq(&self.0, &other.0)
            || a.story == b.story
                && a.state == b.state
                && (mask.random || a.random == b.random)
                && a.same_play(b, (&a.play, &b.play), mask)
    }

    /// The hash of the levels of undo.
    pub(crate) fn undo_hash(&self) -> u64 {
        let mut hasher = Xxh3::new();
        for level in self.0.levels() {
            let (play, store) = &**level;
            (&play.calls, &play.stack, play.pc, store).hash(&mut hasher);
            for page in play.pages(&self.0.first) {
                hasher.write_u64(page.hash);
            }
        }
        hasher.finish()
    }

    /// Whether two snapshots of a story have the same levels of undo, which equality leaves out.
    pub(crate) fn same_undo(&self, other: &Snapshot) -> bool {
        let (a, b) = (&*self.0, &*other.0);
        let all = Mask::new(&[], false);
        let same = |(x, y): (&Undo, &Undo)| {
            Arc::ptr_eq(x, y) || x.1 == y.1 && a.same_play(b, (&x.0, &y.0), &all)
        };
        let mut pairs = a.levels().zip(b.levels());
        a.levels().count() == b.levels().count() && pairs.all(same)
    }

    /// The addresses in dynamic memory where two snapshots of a story differ. Ranges are in order
    /// and do not touch each other.
    pub fn changes(&self, other: &Snapshot) -> Vec<Range<u32>> {
        let mut found: Vec<Range<u32>> = Vec::new();
        let pages = self.0.pages().zip(other.0.pages());
        for (base, (a, b)) in (0..).step_by(PAGE).zip(pages) {
            if ptr::eq(a, b) {
                continue;
            }
            for (at, (a, b)) in (base..).zip(a.bytes.iter().zip(&b.bytes)) {
                match found.last_mut() {
                    _ if a == b => {}
                    Some(last) if last.end == at => last.end += 1,
                    _ => found.push(at..at + 1),
                }
            }
        }
        found
    }

    /// Only the bytes of a changed range, including ranges across pages.
    pub(crate) fn bytes(&self, range: Range<u32>) -> Vec<u8> {
        range
            .map(|address| {
                let index = address as usize / PAGE;
                page(&self.0.first[index], &self.0.play.pages[index]).bytes[address as usize % PAGE]
            })
            .collect()
    }

    /// A copy of dynamic memory.
    pub fn memory(&self) -> Vec<u8> {
        let whole = &*self.0;
        let mut memory: Vec<u8> = whole.pages().flat_map(|p| p.bytes).collect();
        memory.truncate(whole.play.size);
        memory
    }

    /// The number of pages that are the same allocation in both.
    pub fn shared_pages(&self, other: &Snapshot) -> usize {
        let pages = self.0.pages().zip(other.0.pages());
        pages.filter(|(a, b)| ptr::eq(*a, *b)).count()
    }
}

impl PartialEq for Snapshot {
    fn eq(&self, other: &Self) -> bool {
        self.same_without(other, &Mask::new(&[], false))
    }
}

impl Eq for Snapshot {}

impl Hash for Snapshot {
    fn hash<H: Hasher>(&self, state: &mut H) {
        state.write_u64(self.hash());
    }
}

impl std::fmt::Debug for Snapshot {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        let hash = format_args!("{:016x}", self.hash());
        f.debug_struct("Snapshot")
            .field("pc", &self.0.play.pc)
            .field("hash", &hash)
            .finish_non_exhaustive()
    }
}

impl Machine {
    /// Allocates only the pages that changed since the last snapshot or restore.
    pub fn snapshot(&mut self) -> Snapshot {
        Snapshot(Arc::new(Whole {
            story: self.program.hash,
            first: self.first.clone(),
            play: self.play(self.pc),
            random: self.random.clone(),
            state: self.state.clone(),
            undo: self.undo.clone(),
            upper: self.upper.save(self.rows()),
        }))
    }

    /// Copies only the pages that differ. Output that was not taken is dropped.
    /// Refuses a snapshot of another story.
    pub fn restore(&mut self, from: &Snapshot) -> Result<(), InputError> {
        let whole = &*from.0;
        if whole.story != self.program.hash {
            return Err(InputError::Story);
        }
        self.set_play(&whole.play);
        self.random.clone_from(&whole.random);
        self.state.clone_from(&whole.state);
        self.undo.clone_from(&whole.undo);
        self.upper.load(&whole.upper);
        self.asked = false;
        self.held = None;
        self.output.text.clear();
        self.output.transcript.clear();
        self.output.windows.clear();
        Ok(())
    }

    /// The state of play with another program counter.
    pub(crate) fn play(&mut self, pc: u32) -> Play {
        if self.core.changed.contains(&true) {
            let (current, _) = self.core.memory.as_chunks::<PAGE>();
            let now = self.program.pages.iter().zip(&*self.pages);
            let now = now.zip(current).zip(&self.core.changed);
            let now = now.map(|(((first, old), bytes), &changed)| {
                match changed && page(first, old).bytes != *bytes {
                    true => Some(Arc::new(Page::new(bytes))),
                    false => old.clone(),
                }
            });
            self.pages = now.collect();
            self.core.changed.fill(false);
        }
        Play {
            pages: self.pages.clone(),
            size: self.dynamic,
            calls: (*self.core.calls).into(),
            stack: self.core.stack[..usize::from(self.top)].into(),
            pc,
        }
    }

    pub(crate) fn set_play(&mut self, play: &Play) {
        let (memory, _) = self.core.memory.as_chunks_mut::<PAGE>();
        let pages = memory.iter_mut().zip(&mut self.core.changed);
        let old = self.pages.iter().zip(&*play.pages);
        for ((bytes, changed), (first, (old, new))) in pages.zip(self.program.pages.iter().zip(old))
        {
            let (old, new) = (page(first, old), page(first, new));
            if std::mem::take(changed) || !ptr::eq(old, new) {
                *bytes = new.bytes;
            }
        }
        self.pages.clone_from(&play.pages);
        self.core.calls.replace(&play.calls);
        self.core.stack[..play.stack.len()].copy_from_slice(&play.stack);
        self.top = play.stack.len() as u16;
        self.enter_frame();
        self.pc = play.pc;
    }
}
