//! States of a machine that share what is the same.
use crate::{
    InputError, Machine,
    machine::{Call, State},
    program::WINDOW,
};
use std::{
    collections::VecDeque,
    hash::{Hash, Hasher},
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
    fn new(bytes: &[u8; PAGE]) -> Arc<Page> {
        Arc::new(Page {
            hash: xxh3_64(bytes),
            bytes: *bytes,
        })
    }
}

/// Dynamic memory. What follows it in the last page is static.
pub(crate) type Pages = Arc<[Arc<Page>]>;

/// The pages of the first `size` bytes.
pub(crate) fn pages(bytes: &[u8], size: usize) -> Pages {
    let page = |bytes: &[u8]| {
        let mut page = [0; PAGE];
        page[..bytes.len()].copy_from_slice(bytes);
        Page::new(&page)
    };
    let pages = bytes.chunks(PAGE).take(size.div_ceil(PAGE));
    pages.map(page).collect()
}

/// The pages after those that are marked changed.
pub(crate) fn update(
    pages: &Pages,
    memory: &[u8; WINDOW + 1],
    changed: &[bool; WINDOW / PAGE],
) -> Pages {
    let (current, _) = memory.as_chunks::<PAGE>();
    let page = |((old, bytes), &changed): ((&Arc<Page>, &[u8; PAGE]), &bool)| {
        if changed && old.bytes != *bytes {
            Page::new(bytes)
        } else {
            old.clone()
        }
    };
    pages.iter().zip(current).zip(changed).map(page).collect()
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

/// A saved state of play and where the instruction that saved it stores its result.
pub(crate) type Undo = Arc<(Play, Option<u8>)>;

/// The upper window. Rows follow each other.
#[derive(Clone)]
pub(crate) struct Upper {
    pub cells: Arc<[u16]>,
    pub columns: usize,
}

pub(crate) struct Whole {
    /// `Program::hash`
    pub story: u128,
    pub play: Play,
    pub state: State,
    pub undo: VecDeque<Undo>,
    pub upper: Upper,
}

/// A state of a machine. It is cheap to clone, and a machine for the same story can restore it.
#[derive(Clone)]
pub struct Snapshot(pub(crate) Arc<Whole>);

impl Snapshot {
    /// The hash of all that equality compares.
    pub fn hash(&self) -> u64 {
        let Whole { play, state, .. } = &*self.0;
        let mut hasher = Xxh3::new();
        (self.memory_hash(), &play.calls, &play.stack, play.pc, state).hash(&mut hasher);
        hasher.finish()
    }

    /// The hash of dynamic memory.
    pub fn memory_hash(&self) -> u64 {
        let mut hasher = Xxh3::new();
        for page in &*self.0.play.pages {
            hasher.write_u64(page.hash);
        }
        hasher.finish()
    }

    /// A copy of dynamic memory.
    pub fn memory(&self) -> Vec<u8> {
        let whole = &*self.0;
        let mut memory: Vec<u8> = whole.play.pages.iter().flat_map(|p| p.bytes).collect();
        memory.truncate(whole.play.size);
        memory
    }

    /// The number of pages that are the same allocation in both.
    pub fn shared_pages(&self, other: &Snapshot) -> usize {
        let pages = self.0.play.pages.iter().zip(&*other.0.play.pages);
        pages.filter(|(a, b)| Arc::ptr_eq(a, b)).count()
    }
}

impl PartialEq for Snapshot {
    fn eq(&self, other: &Self) -> bool {
        let (a, b) = (&*self.0, &*other.0);
        let same = |(a, b): (&Arc<Page>, &Arc<Page>)| {
            Arc::ptr_eq(a, b) || a.hash == b.hash && a.bytes == b.bytes
        };
        Arc::ptr_eq(&self.0, &other.0)
            || a.play.pc == b.play.pc
                && a.play.stack == b.play.stack
                && a.play.calls == b.play.calls
                && a.state == b.state
                && a.play.pages.len() == b.play.pages.len()
                && a.play.pages.iter().zip(&*b.play.pages).all(same)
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
            play: self.play(self.pc),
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
        self.state.clone_from(&whole.state);
        self.undo.clone_from(&whole.undo);
        self.upper.load(&whole.upper);
        self.asked = false;
        self.held = None;
        self.output.text.clear();
        self.output.transcript.clear();
        Ok(())
    }

    /// The state of play with another program counter.
    pub(crate) fn play(&mut self, pc: u32) -> Play {
        if self.changed.contains(&true) {
            self.pages = update(&self.pages, &self.memory, &self.changed);
            self.changed.fill(false);
        }
        Play {
            pages: self.pages.clone(),
            size: self.dynamic,
            calls: self.calls.as_slice().into(),
            stack: self.stack[..usize::from(self.top)].into(),
            pc,
        }
    }

    pub(crate) fn set_play(&mut self, play: &Play) {
        let (memory, _) = self.memory.as_chunks_mut::<PAGE>();
        let pages = memory.iter_mut().zip(&mut self.changed);
        for ((bytes, changed), (old, new)) in pages.zip(self.pages.iter().zip(&*play.pages)) {
            if std::mem::take(changed) || !Arc::ptr_eq(old, new) {
                *bytes = new.bytes;
            }
        }
        self.pages.clone_from(&play.pages);
        self.calls.clear();
        self.calls.extend_from_slice(&play.calls);
        self.stack[..play.stack.len()].copy_from_slice(&play.stack);
        self.top = play.stack.len() as u16;
        self.enter_frame();
        self.pc = play.pc;
    }
}
