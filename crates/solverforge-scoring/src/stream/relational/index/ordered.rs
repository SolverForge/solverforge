// Ordered candidate buckets. Each key is stored once, in the ordered map; a
// row keeps only its bucket's slot, so retraction needs no key. A bucket left
// empty keeps its map entry, so a key that returns (the common churn of local
// search) reuses it; empty buckets are swept once they outnumber live ones.
use std::collections::BTreeMap;
use std::ops::Bound::{self, Excluded, Included, Unbounded};

use super::super::{HandleMap, RowHandle};

/// Sweep empty buckets once they exceed live buckets by this many.
const SWEEP_SLACK: usize = 64;

#[derive(Debug)]
pub struct OrderedIndex<K> {
    slots: BTreeMap<K, u32>,
    buckets: Vec<Vec<RowHandle>>,
    members: HandleMap<u32>,
    /// Map entries whose bucket is empty.
    empty: usize,
    free: Vec<u32>,
}

impl<K: Ord> OrderedIndex<K> {
    pub fn new() -> Self {
        Self {
            slots: BTreeMap::new(),
            buckets: Vec::new(),
            members: HandleMap::new(),
            empty: 0,
            free: Vec::new(),
        }
    }

    pub fn insert(&mut self, handle: RowHandle, key: K) {
        let existing = self.slots.get(&key).copied();
        if existing.is_some() && self.members.get(handle).copied() == existing {
            return;
        }
        self.remove(handle);
        let slot = match existing {
            Some(slot) => {
                if self.buckets[slot as usize].is_empty() {
                    self.empty -= 1;
                }
                slot
            }
            None => {
                let slot = match self.free.pop() {
                    Some(slot) => slot,
                    None => {
                        self.buckets.push(Vec::new());
                        (self.buckets.len() - 1) as u32
                    }
                };
                self.slots.insert(key, slot);
                slot
            }
        };
        self.buckets[slot as usize].push(handle);
        self.members.insert(handle, slot);
    }

    pub fn remove(&mut self, handle: RowHandle) {
        let Some(slot) = self.members.remove(handle) else {
            return;
        };
        let bucket = &mut self.buckets[slot as usize];
        bucket.retain(|h| *h != handle);
        if bucket.is_empty() {
            self.empty += 1;
            if self.empty > self.slots.len() - self.empty + SWEEP_SLACK {
                self.sweep();
            }
        }
    }

    /// Drops every empty bucket's map entry and frees its slot.
    fn sweep(&mut self) {
        let buckets = &self.buckets;
        let free = &mut self.free;
        self.slots.retain(|_, slot| {
            let live = !buckets[*slot as usize].is_empty();
            if !live {
                free.push(*slot);
            }
            live
        });
        self.empty = 0;
    }

    pub fn less_than(&self, key: &K, inclusive: bool) -> Vec<RowHandle> {
        let bound = if inclusive {
            Included(key)
        } else {
            Excluded(key)
        };
        self.collect((Unbounded, bound))
    }

    pub fn greater_than(&self, key: &K, inclusive: bool) -> Vec<RowHandle> {
        let bound = if inclusive {
            Included(key)
        } else {
            Excluded(key)
        };
        self.collect((bound, Unbounded))
    }

    fn collect(&self, range: (Bound<&K>, Bound<&K>)) -> Vec<RowHandle> {
        self.slots
            .range::<K, _>(range)
            .flat_map(|(_, slot)| self.buckets[*slot as usize].iter().copied())
            .collect()
    }

    pub fn clear(&mut self) {
        self.slots.clear();
        self.buckets.clear();
        self.members.clear();
        self.empty = 0;
        self.free.clear();
    }
}
