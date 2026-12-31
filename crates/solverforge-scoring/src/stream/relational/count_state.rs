//! Key-indexed membership state for count-backed existence relations.
//!
//! An existence event touches O(children) right-side keys: each key's count
//! must move, and every left row carrying one of those keys must land on the
//! key's current membership. One compact touched list per event drives the
//! membership pass, so a key removed and re-added inside one event simply ends
//! on its final count — no born/died sets, no direction tracking.
//!
//! Keys are addressed by a `KeyId`. The dense shape stores counts and buckets
//! indexed directly by `usize` keys (planning ids), where hashing costs more
//! than the index, and a key is its own id. The hashed shape stores every key
//! once, in a `KeyTable` slot, and the slot is the id: rows and the touched
//! list hold ids, never key copies. Dispatch happens once at construction;
//! the event path calls one enum method per key and nothing else branches.

use std::any::Any;

use super::{KeyTable, RowHandle};

/// A key's address in its `KeyState`: the key itself in the dense shape, its
/// table slot in the hashed shape.
pub(crate) type KeyId = usize;

/// One hashed key's count, left rows and the epoch of its last touch,
/// stamped against the owning state's event counter. The epoch replaces a
/// marked set: first-touch detection reads the entry that must be written
/// anyway.
#[derive(Default)]
pub(crate) struct KeyEntry {
    count: usize,
    touched_epoch: u64,
    left: Vec<RowHandle>,
}

pub(crate) enum KeyState<K> {
    Dense(DenseKeys),
    Hashed {
        keys: KeyTable<K, KeyEntry>,
        /// Keys whose count changed in the current event, first-touch order.
        touched: Vec<KeyId>,
        /// Monotonic event counter stamping `touched` epochs.
        epoch: u64,
    },
}

impl<K: Eq + std::hash::Hash + 'static> KeyState<K> {
    /// Picks the dense shape exactly when the key is `usize`, the planning-id
    /// case where the table beats the hash.
    pub(crate) fn new() -> Self {
        if std::any::TypeId::of::<K>() == std::any::TypeId::of::<usize>() {
            Self::Dense(DenseKeys::new())
        } else {
            Self::Hashed {
                keys: KeyTable::new(),
                touched: Vec::new(),
                // Entries start at epoch 0, so the first event must differ.
                epoch: 1,
            }
        }
    }

    /// The id of `key`, taking ownership of it when the state holds it for
    /// the first time.
    #[inline]
    pub(crate) fn intern(&mut self, mut key: K) -> KeyId {
        match self {
            Self::Dense(_) => *dense_mut(&mut key),
            Self::Hashed { keys, .. } => keys.find_or_insert(key, KeyEntry::default) as KeyId,
        }
    }

    /// Dense keys already are ids. Let the extractor write the retained row
    /// directly; only hashed keys need temporary storage before interning.
    #[inline]
    pub(crate) fn intern_row(
        &mut self,
        ids: &mut Vec<KeyId>,
        scratch: &mut Vec<K>,
        extract: impl FnOnce(&mut Vec<K>),
    ) {
        ids.clear();
        match self {
            Self::Dense(_) => extract(dense_mut(ids)),
            Self::Hashed { keys, .. } => {
                scratch.clear();
                extract(scratch);
                for key in scratch.drain(..) {
                    ids.push(keys.find_or_insert(key, KeyEntry::default) as KeyId);
                }
            }
        }
    }

    /// Bump one key's count, marking it touched.
    #[inline]
    pub(crate) fn add(&mut self, id: KeyId, n: usize) {
        match self {
            Self::Dense(state) => state.add(id, n),
            Self::Hashed {
                keys,
                touched,
                epoch,
            } => {
                let entry = keys.get_mut(id as u32);
                if entry.touched_epoch != *epoch {
                    entry.touched_epoch = *epoch;
                    touched.push(id);
                }
                entry.count += n;
            }
        }
    }

    /// Drop one key's count by `n` (count must be at least `n`).
    #[inline]
    pub(crate) fn take(&mut self, id: KeyId, n: usize) {
        match self {
            Self::Dense(state) => state.take(id, n),
            Self::Hashed {
                keys,
                touched,
                epoch,
            } => {
                let entry = keys.get_mut(id as u32);
                if entry.touched_epoch != *epoch {
                    entry.touched_epoch = *epoch;
                    touched.push(id);
                }
                debug_assert!(entry.count >= n, "count underflow");
                entry.count -= n;
            }
        }
    }

    /// Whether the key is currently alive (count > 0).
    #[inline]
    pub(crate) fn alive(&self, id: KeyId) -> bool {
        match self {
            Self::Dense(state) => state.alive(id),
            Self::Hashed { keys, .. } => keys.get(id as u32).count > 0,
        }
    }

    /// Register one left row under its key's bucket; returns its position.
    #[inline]
    pub(crate) fn left_insert(&mut self, id: KeyId, handle: RowHandle) -> usize {
        match self {
            Self::Dense(state) => state.left_insert(id, handle),
            Self::Hashed { keys, .. } => {
                let left = &mut keys.get_mut(id as u32).left;
                left.push(handle);
                left.len() - 1
            }
        }
    }

    /// Removes the left row at `position` of its key's bucket by swap removal
    /// and returns the row moved into that position. A hashed key left with
    /// no rows and no count is released at once unless it is pending in the
    /// touched list, whose settle pass releases it instead.
    #[inline]
    pub(crate) fn left_remove(&mut self, id: KeyId, position: usize) -> Option<RowHandle> {
        match self {
            Self::Dense(state) => state.left_remove(id, position),
            Self::Hashed { keys, epoch, .. } => {
                let entry = keys.get_mut(id as u32);
                entry.left.swap_remove(position);
                let moved = entry.left.get(position).copied();
                if entry.left.is_empty() && entry.count == 0 && entry.touched_epoch != *epoch {
                    keys.remove(id as u32);
                }
                moved
            }
        }
    }

    /// The live left rows under one key.
    #[inline]
    pub(crate) fn left_bucket(&self, id: KeyId) -> &[RowHandle] {
        match self {
            Self::Dense(state) => state.left_bucket(id),
            Self::Hashed { keys, .. } => &keys.get(id as u32).left,
        }
    }

    /// Releases a settled hashed key left with no rows and no count.
    #[inline]
    pub(crate) fn release_if_unused(&mut self, id: KeyId) {
        if let Self::Hashed { keys, .. } = self {
            let entry = keys.get(id as u32);
            if entry.count == 0 && entry.left.is_empty() {
                keys.remove(id as u32);
            }
        }
    }

    /// Begin a fresh event: clears the touched marks only.
    pub(crate) fn begin_event(&mut self) {
        match self {
            Self::Dense(state) => state.begin_event(),
            Self::Hashed { epoch, .. } => *epoch += 1,
        }
    }

    /// Every key whose count changed during the current event, in first-touch
    /// order. The list drains; the next event starts unmarked.
    pub(crate) fn drain_touched(&mut self, out: &mut Vec<KeyId>) {
        match self {
            Self::Dense(state) => {
                for raw in state.touched.drain(..) {
                    state.in_touched[raw] = false;
                    out.push(raw);
                }
            }
            Self::Hashed { touched, .. } => out.append(touched),
        }
    }

    pub(crate) fn clear(&mut self) {
        match self {
            Self::Dense(state) => state.clear(),
            Self::Hashed { keys, touched, .. } => {
                keys.clear();
                touched.clear();
            }
        }
    }
}

/// Dense `usize`-keyed membership state.
pub(crate) struct DenseKeys {
    counts: Vec<u32>,
    /// Whether each key is already in the current event's touched list.
    in_touched: Vec<bool>,
    /// The event currently accumulating.
    touched: Vec<usize>,
    left_buckets: Vec<Vec<RowHandle>>,
}

impl DenseKeys {
    pub(crate) fn new() -> Self {
        Self {
            counts: Vec::new(),
            in_touched: Vec::new(),
            touched: Vec::new(),
            left_buckets: Vec::new(),
        }
    }
    fn grow(&mut self, raw: usize) {
        if self.counts.len() <= raw {
            self.counts.resize(raw + 1, 0);
            self.in_touched.resize(raw + 1, false);
            self.left_buckets.resize_with(raw + 1, Vec::new);
        }
    }
    /// add/take are per-key-per-event hot calls: in-Touched check inlined
    /// (no separate `touch` frame), and the grow branch is the cheap len compare
    /// — `grow` itself only runs during warmup, never again.
    #[inline]
    pub(crate) fn add(&mut self, raw: usize, n: usize) {
        if self.counts.len() <= raw {
            self.grow(raw);
        }
        self.counts[raw] += n as u32;
        if !self.in_touched[raw] {
            self.in_touched[raw] = true;
            self.touched.push(raw);
        }
    }
    #[inline]
    pub(crate) fn take(&mut self, raw: usize, n: usize) {
        if self.counts.len() <= raw {
            self.grow(raw);
        }
        debug_assert!(self.counts[raw] >= n as u32, "count underflow");
        self.counts[raw] -= n as u32;
        if !self.in_touched[raw] {
            self.in_touched[raw] = true;
            self.touched.push(raw);
        }
    }
    #[inline]
    pub(crate) fn alive(&self, raw: usize) -> bool {
        self.counts.get(raw).copied().unwrap_or(0) > 0
    }
    #[inline]
    pub(crate) fn left_insert(&mut self, raw: usize, handle: RowHandle) -> usize {
        self.grow(raw);
        self.left_buckets[raw].push(handle);
        self.left_buckets[raw].len() - 1
    }
    #[inline]
    pub(crate) fn left_remove(&mut self, raw: usize, position: usize) -> Option<RowHandle> {
        let bucket = &mut self.left_buckets[raw];
        bucket.swap_remove(position);
        bucket.get(position).copied()
    }
    #[inline]
    pub(crate) fn left_bucket(&self, raw: usize) -> &[RowHandle] {
        self.left_buckets.get(raw).map(Vec::as_slice).unwrap_or(&[])
    }
    pub(crate) fn begin_event(&mut self) {
        for raw in self.touched.drain(..) {
            self.in_touched[raw] = false;
        }
    }
    pub(crate) fn clear(&mut self) {
        self.counts.clear();
        self.in_touched.clear();
        self.touched.clear();
        self.left_buckets.clear();
    }
}

/// In the dense arm `K` and `KeyId` are identical, both as scalar keys and
/// as vector elements. The checked cast monomorphizes to the identity.
fn dense_mut<T: 'static>(value: &mut impl Any) -> &mut T {
    (value as &mut dyn Any)
        .downcast_mut::<T>()
        .expect("dense counts are usize-keyed")
}

#[cfg(test)]
mod tests {
    use super::KeyState;

    #[test]
    fn dense_existence_extracts_into_the_retained_row() {
        let mut keys = KeyState::<usize>::new();
        let mut ids = vec![9, 8, 7, 6];
        let storage = ids.as_ptr();
        let mut scratch = Vec::new();
        keys.intern_row(&mut ids, &mut scratch, |out| {
            assert_eq!(out.as_ptr(), storage);
            out.extend([3, 3, 1]);
        });
        assert_eq!(ids, [3, 3, 1]);
        assert_eq!(ids.as_ptr(), storage);
        assert_eq!(scratch.capacity(), 0);
    }
}
