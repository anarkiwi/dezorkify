//! What can be read of snapshots without a machine.
use crate::{
    Layout, Mask, Program, Snapshot,
    machine::Status,
    program::{WINDOW, global},
    snapshot::PAGE,
};
use rayon::prelude::*;
use std::collections::HashMap;

/// What a snapshot waits for, or why it waits for nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Prompt {
    Line,
    Key,
    Quit,
    Fault,
    /// It can go on without an input.
    None,
}

impl Snapshot {
    pub fn prompt(&self) -> Prompt {
        let state = &self.0.state;
        match (state.status, state.pending) {
            (Status::Waiting, Some(pending)) if pending.line.is_some() => Prompt::Line,
            (Status::Waiting, _) => Prompt::Key,
            (Status::Quit, _) => Prompt::Quit,
            (Status::Fault(_), _) => Prompt::Fault,
            (Status::Ready | Status::Answered(_), _) => Prompt::None,
        }
    }

    pub(crate) fn waits(&self) -> bool {
        matches!(self.prompt(), Prompt::Line | Prompt::Key)
    }

    /// The address of the next instruction, or of the input instruction that is pending.
    pub fn pc(&self) -> u32 {
        self.0.play.pc
    }

    /// A byte of dynamic memory.
    fn dynamic(&self, address: usize) -> Option<u8> {
        let whole = &*self.0;
        let place = address / PAGE;
        let changed = whole.play.pages.get(place)?.as_deref();
        let page = changed.unwrap_or(&whole.first[place]);
        (address < whole.play.size).then(|| page.bytes[address % PAGE])
    }

    /// A byte of dynamic or static memory, as far as 16-bit addresses reach. The program is that
    /// of the snapshot.
    pub fn byte(&self, program: &Program, address: u32) -> Option<u8> {
        let at = address as usize;
        let story = &program.story().bytes()[..program.story().layout().length as usize];
        let fixed = || story.get(at).copied().filter(|_| at < WINDOW);
        self.dynamic(at).or_else(fixed)
    }

    pub fn word(&self, program: &Program, address: u32) -> Option<u16> {
        let bytes = [address, address.checked_add(1)?].map(|at| self.byte(program, at));
        Some(u16::from_be_bytes([bytes[0]?, bytes[1]?]))
    }

    /// The value of a global variable, as `Machine::global`.
    ///
    /// # Panics
    ///
    /// If the number is that of the stack or of a local variable.
    pub fn global(&self, program: &Program, variable: u8) -> u16 {
        assert!(variable >= 16, "variable {variable} is not global");
        let address = global(program.story().layout(), variable);
        self.word(program, address.into()).unwrap_or(0)
    }

    /// The score that the status line shows, as `Machine::score`.
    pub fn score(&self, program: &Program) -> Option<i16> {
        let layout: &Layout = program.story().layout();
        let time = self.byte(program, 1)? & 2 != 0;
        (layout.version == 3 && !time).then(|| self.global(program, 17) as i16)
    }
}

/// The first place of each snapshot that differs from all before it apart from what a mask leaves
/// out, in order. Hashes find candidates and equality decides.
pub fn unique(snapshots: &[Snapshot], mask: &Mask) -> Vec<usize> {
    let hashes: Vec<u64> = snapshots.par_iter().map(|s| s.hash_without(mask)).collect();
    let mut last: HashMap<u64, usize> = HashMap::with_capacity(snapshots.len());
    // The kept place before each with the same hash.
    let mut earlier: HashMap<usize, usize> = HashMap::new();
    let mut found = Vec::new();
    for (place, (snapshot, hash)) in snapshots.iter().zip(hashes).enumerate() {
        let same = |&at: &usize| snapshots[at].same_without(snapshot, mask);
        let first = last.get(&hash).copied();
        let mut kept = std::iter::successors(first, |at| earlier.get(at).copied());
        if kept.any(|at| same(&at)) {
            continue;
        }
        if let Some(before) = last.insert(hash, place) {
            earlier.insert(place, before);
        }
        found.push(place);
    }
    found
}
