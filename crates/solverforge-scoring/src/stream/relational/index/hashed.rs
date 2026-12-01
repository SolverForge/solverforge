//! Hash-only index for one join side whose rows already own their keys.
//!
//! A grouped row's key lives in its group; copying it into a join index would
//! store it twice. This index keeps each row under its key's hash only, so a
//! probe may return rows of a colliding key, and the plan that owns it checks
//! keys on that probe direction.

use super::super::{hash_key, identity::RowHandle, FastMap, HandleMap};

pub struct HashedIndex {
    buckets: FastMap<u64, Vec<RowHandle>>,
    members: HandleMap<(u64, usize)>,
    retired: Vec<Vec<RowHandle>>,
}

impl HashedIndex {
    pub fn new() -> HashedIndex {
        HashedIndex {
            buckets: FastMap::default(),
            members: HandleMap::new(),
            retired: Vec::new(),
        }
    }

    pub fn insert(&mut self, handle: RowHandle, hash: u64) {
        if let Some(&(current, _)) = self.members.get(handle) {
            if current == hash {
                return;
            }
            self.remove(handle);
        }
        let retired = &mut self.retired;
        let bucket = self
            .buckets
            .entry(hash)
            .or_insert_with(|| retired.pop().unwrap_or_default());
        bucket.push(handle);
        self.members.insert(handle, (hash, bucket.len() - 1));
    }

    /// Insert a fresh transient row without reverse retention.
    /// Only use for traversal indexes whose rows are never retracted.
    pub(crate) fn insert_transient(&mut self, handle: RowHandle, hash: u64) {
        let retired = &mut self.retired;
        self.buckets
            .entry(hash)
            .or_insert_with(|| retired.pop().unwrap_or_default())
            .push(handle);
    }

    pub fn remove(&mut self, handle: RowHandle) {
        let Some((hash, position)) = self.members.remove(handle) else {
            return;
        };
        let std::collections::hash_map::Entry::Occupied(mut entry) = self.buckets.entry(hash)
        else {
            return;
        };
        let bucket = entry.get_mut();
        debug_assert_eq!(bucket[position], handle);
        bucket.swap_remove(position);
        if let Some(&moved) = bucket.get(position) {
            self.members.get_mut(moved).expect("moved index member").1 = position;
        }
        if bucket.is_empty() {
            self.retired.push(entry.remove());
        }
    }

    pub fn clear(&mut self) {
        self.buckets.clear();
        self.members.clear();
        self.retired.clear();
    }

    /// Rows whose key hashes like `key`: a superset of the rows keyed `key`.
    #[inline]
    pub fn lookup<K: std::hash::Hash + ?Sized>(&self, key: &K) -> &[RowHandle] {
        self.lookup_hash(hash_key(key))
    }

    #[inline]
    pub fn lookup_hash(&self, hash: u64) -> &[RowHandle] {
        self.buckets.get(&hash).map(Vec::as_slice).unwrap_or(&[])
    }

    /// The key hash of one live row.
    #[inline]
    pub fn hash_of(&self, handle: RowHandle) -> Option<u64> {
        self.members.get(handle).map(|&(hash, _)| hash)
    }
}
