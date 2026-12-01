//! Typed hash index for one join side's equality relationship.
//!
//! Each join owns its own key type `K`: indexes are never shared across
//! joins, so heterogeneous successive keys stay in separate domains. The
//! index maps keys to stable input handles and retains the reverse
//! handle-to-old-key link, so retraction removes the exact bucket entry
//! without re-deriving keys from mutated values.

use std::hash::Hash;

use super::super::{identity::RowHandle, HandleMap, KeyTable};

/// Each key is stored once, in its bucket's slot; a row keeps that slot's id
/// and its position in the bucket, so retraction reaches the bucket with no
/// hashing and no key.
pub struct HashIndex<K> {
    buckets: KeyTable<K, Vec<RowHandle>>,
    members: HandleMap<(u32, usize)>,
    retired: Vec<Vec<RowHandle>>,
}

impl<K> HashIndex<K>
where
    K: Eq + Hash,
{
    pub fn new() -> HashIndex<K> {
        HashIndex {
            buckets: KeyTable::new(),
            members: HandleMap::new(),
            retired: Vec::new(),
        }
    }

    pub fn insert(&mut self, handle: RowHandle, key: K) {
        // Refresh path reinserts live handles: an unchanged key is a no-op,
        // and a changed key leaves no ghost bucket entry.
        if let Some(&(id, _)) = self.members.get(handle) {
            if *self.buckets.key(id) == key {
                return;
            }
            self.remove(handle);
        }
        let retired = &mut self.retired;
        let id = self
            .buckets
            .find_or_insert(key, || retired.pop().unwrap_or_default());
        let bucket = self.buckets.get_mut(id);
        let position = bucket.len();
        bucket.push(handle);
        self.members.insert(handle, (id, position));
    }

    /// Insert a fresh transient row without reverse retention.
    /// Only use for traversal indexes whose rows are never retracted.
    pub(crate) fn insert_transient(&mut self, handle: RowHandle, key: K) {
        let retired = &mut self.retired;
        let id = self
            .buckets
            .find_or_insert(key, || retired.pop().unwrap_or_default());
        self.buckets.get_mut(id).push(handle);
    }

    pub fn remove(&mut self, handle: RowHandle) {
        let Some((id, position)) = self.members.remove(handle) else {
            return;
        };
        let bucket = self.buckets.get_mut(id);
        debug_assert_eq!(bucket[position], handle);
        bucket.swap_remove(position);
        if let Some(&moved) = bucket.get(position) {
            self.members.get_mut(moved).expect("moved index member").1 = position;
        }
        if bucket.is_empty() {
            self.retired.push(self.buckets.remove(id));
        }
    }

    pub fn clear(&mut self) {
        self.buckets.clear();
        self.members.clear();
        self.retired.clear();
    }

    #[inline]
    pub fn lookup(&self, key: &K) -> &[RowHandle] {
        self.buckets
            .find(key)
            .map(|id| self.buckets.get(id).as_slice())
            .unwrap_or(&[])
    }

    /// Appends every row whose key hashes to `hash`: the rows of each key on
    /// that hash's chain.
    pub fn extend_hash(&self, hash: u64, out: &mut Vec<RowHandle>) {
        for bucket in self.buckets.with_hash(hash) {
            out.extend_from_slice(bucket);
        }
    }

    /// The retained key of one live row, for code that needs the key domain
    /// (not just candidates) while the row is live.
    #[inline]
    pub fn key_of(&self, handle: RowHandle) -> Option<&K> {
        self.members
            .get(handle)
            .map(|&(id, _)| self.buckets.key(id))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::hash::{Hash, Hasher};

    #[derive(Clone)]
    struct Key<'a>(u32, &'a Cell<usize>);
    impl PartialEq for Key<'_> {
        fn eq(&self, other: &Self) -> bool {
            self.0 == other.0
        }
    }
    impl Eq for Key<'_> {}
    impl Hash for Key<'_> {
        fn hash<H: Hasher>(&self, hasher: &mut H) {
            self.1.set(self.1.get() + 1);
            self.0.hash(hasher);
        }
    }

    #[test]
    fn retract_from_surviving_bucket_does_not_hash() {
        let calls = Cell::new(0);
        let mut index = HashIndex::new();
        let first = RowHandle::new(0, 0);
        let second = RowHandle::new(1, 0);
        index.insert(first, Key(7, &calls));
        index.insert(second, Key(7, &calls));
        calls.set(0);
        index.remove(first);
        assert_eq!(
            calls.get(),
            0,
            "retraction reaches the bucket by id, without hashing"
        );
        assert_eq!(index.lookup(&Key(7, &calls)), &[second]);
        index.remove(second);
        assert!(index.lookup(&Key(7, &calls)).is_empty());
        index.insert(first, Key(9, &calls));
        index.insert(first, Key(10, &calls));
        assert!(index.lookup(&Key(9, &calls)).is_empty());
        assert_eq!(index.lookup(&Key(10, &calls)), &[first]);
    }
}
