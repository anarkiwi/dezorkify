//! The states that a search has met.
use crate::{Mask, Snapshot};
use hashbrown::{HashTable, hash_table::Entry};
use rayon::prelude::*;

/// The number of tables. Threads fill different ones at the same time.
const TABLES: usize = 64;

/// The table of a hash, by bits that the table itself hardly uses.
fn table(hash: u64) -> usize {
    (hash >> 32) as usize % TABLES
}

/// A set of snapshots that are different apart from what a mask leaves out. Hashes find candidates
/// and equality decides.
pub struct Seen {
    mask: Mask,
    hash: fn(&Snapshot, &Mask) -> u64,
    /// The snapshots with their hashes. Equal ones have the same hash and so the same table.
    tables: Vec<HashTable<(u64, Snapshot)>>,
}

impl Seen {
    pub fn new(mask: Mask) -> Self {
        Self::with_hash(mask, Snapshot::hash_without)
    }

    /// A set with another hash, which has to be the same for snapshots that are the same without
    /// the mask.
    pub fn with_hash(mask: Mask, hash: fn(&Snapshot, &Mask) -> u64) -> Self {
        let tables = (0..TABLES).map(|_| HashTable::new()).collect();
        Seen { mask, hash, tables }
    }

    /// The number of snapshots in the set.
    pub fn len(&self) -> usize {
        self.tables.iter().map(HashTable::len).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Add snapshots, and return for each whether it was new. Of equal ones the first is.
    pub fn add(&mut self, snapshots: &[Snapshot]) -> Vec<bool> {
        let Seen { mask, hash, tables } = self;
        let hashes: Vec<u64> = snapshots.par_iter().map(|s| hash(s, mask)).collect();
        let mut places = vec![Vec::new(); TABLES];
        for (place, &hash) in hashes.iter().enumerate() {
            places[table(hash)].push(place);
        }
        // Each table takes its snapshots in their order, whatever the other threads do.
        let fill = |(table, places): (&mut HashTable<(u64, Snapshot)>, &mut Vec<usize>)| {
            places.retain(|&place| {
                let (hash, snapshot) = (hashes[place], &snapshots[place]);
                let same = |(h, s): &(u64, Snapshot)| *h == hash && s.same_without(snapshot, mask);
                match table.entry(hash, same, |&(hash, _)| hash) {
                    Entry::Occupied(_) => false,
                    Entry::Vacant(entry) => {
                        entry.insert((hash, snapshot.clone()));
                        true
                    }
                }
            });
        };
        tables.par_iter_mut().zip(&mut places).for_each(fill);
        let mut new = vec![false; snapshots.len()];
        places.iter().flatten().for_each(|&place| new[place] = true);
        new
    }
}

/// The first place of each snapshot that differs from all before it apart from what a mask leaves
/// out, in order.
pub fn unique(snapshots: &[Snapshot], mask: &Mask) -> Vec<usize> {
    let new = Seen::new(mask.clone()).add(snapshots);
    let places = new.into_iter().enumerate().filter(|&(_, new)| new);
    places.map(|(place, _)| place).collect()
}
