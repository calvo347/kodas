//! A simple always-replace transposition table.

use crate::types::Move;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Bound {
    Exact,
    Lower,
    Upper,
}

#[derive(Clone, Copy)]
pub struct TtEntry {
    pub key: u64,
    pub depth: i32,
    pub score: i32,
    pub bound: Bound,
    pub best: Option<Move>,
}

pub struct TranspositionTable {
    entries: Vec<Option<TtEntry>>,
    mask: usize,
}

impl TranspositionTable {
    /// Create a table of roughly `mb` megabytes (rounded to a power of two).
    pub fn new(mb: usize) -> TranspositionTable {
        let bytes = mb * 1024 * 1024;
        let entry_size = std::mem::size_of::<Option<TtEntry>>().max(1);
        let mut count = (bytes / entry_size).max(1);
        count = count.next_power_of_two();
        TranspositionTable {
            entries: vec![None; count],
            mask: count - 1,
        }
    }

    pub fn clear(&mut self) {
        for e in self.entries.iter_mut() {
            *e = None;
        }
    }

    #[inline]
    fn index(&self, key: u64) -> usize {
        (key as usize) & self.mask
    }

    pub fn probe(&self, key: u64) -> Option<TtEntry> {
        let e = self.entries[self.index(key)];
        match e {
            Some(entry) if entry.key == key => Some(entry),
            _ => None,
        }
    }

    pub fn store(&mut self, key: u64, depth: i32, score: i32, bound: Bound, best: Option<Move>) {
        let idx = self.index(key);
        let replace = match self.entries[idx] {
            None => true,
            // Prefer deeper entries, but always keep the current position fresh.
            Some(existing) => existing.key != key || depth >= existing.depth,
        };
        if replace {
            self.entries[idx] = Some(TtEntry {
                key,
                depth,
                score,
                bound,
                best,
            });
        }
    }
}
