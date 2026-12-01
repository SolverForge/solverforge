//! Keys stored once, each in its own slot, addressed by a dense id.
//!
//! Relational state keyed by a join key (index buckets, existence counts) used
//! to keep the key twice: once in its map and once per row, for retraction.
//! A `KeyTable` owns every key exactly once: rows keep the slot id, insertion
//! moves a new key in instead of cloning it, and retraction reaches the slot
//! by id with no hashing at all. A vacated slot is reused by the next new key.

use std::hash::{BuildHasher, BuildHasherDefault, Hash};

use solverforge_core::fast_hash::FastHasher;

use super::FastMap;

const END: u32 = u32::MAX;

/// The hash every key table and hash-only index uses for a key.
#[inline]
pub(crate) fn hash_key<K: Hash + ?Sized>(key: &K) -> u64 {
    BuildHasherDefault::<FastHasher>::default().hash_one(key)
}

#[derive(Clone)]
struct Slot<K, V> {
    key: K,
    value: V,
    hash: u64,
    /// The next slot whose key has the same hash, or `END`.
    next: u32,
}

/// A live slot, or a vacated one linking to the next vacated slot.
#[derive(Clone)]
enum Entry<K, V> {
    Live(Slot<K, V>),
    Vacant(u32),
}

#[derive(Clone)]
pub(crate) struct KeyTable<K, V> {
    slots: Vec<Entry<K, V>>,
    /// First slot of each hash chain.
    heads: FastMap<u64, u32>,
    /// First vacated slot, threaded through the vacated entries, or `END`.
    free: u32,
    live: usize,
}

impl<K, V> KeyTable<K, V> {
    pub(crate) fn new() -> Self {
        Self {
            slots: Vec::new(),
            heads: FastMap::default(),
            free: END,
            live: 0,
        }
    }

    pub(crate) fn clear(&mut self) {
        self.slots.clear();
        self.heads.clear();
        self.free = END;
        self.live = 0;
    }

    #[inline]
    fn slot(&self, id: u32) -> &Slot<K, V> {
        match &self.slots[id as usize] {
            Entry::Live(slot) => slot,
            Entry::Vacant(_) => panic!("live key slot"),
        }
    }

    #[inline]
    fn slot_mut(&mut self, id: u32) -> &mut Slot<K, V> {
        match &mut self.slots[id as usize] {
            Entry::Live(slot) => slot,
            Entry::Vacant(_) => panic!("live key slot"),
        }
    }

    /// Every stored key with its value, in slot order.
    pub(crate) fn iter(&self) -> impl Iterator<Item = (&K, &V)> {
        self.slots.iter().filter_map(|entry| match entry {
            Entry::Live(slot) => Some((&slot.key, &slot.value)),
            Entry::Vacant(_) => None,
        })
    }

    /// Every value whose key hashes to `hash`.
    pub(crate) fn with_hash(&self, hash: u64) -> impl Iterator<Item = &V> {
        let mut next = self.heads.get(&hash).copied().unwrap_or(END);
        std::iter::from_fn(move || {
            if next == END {
                return None;
            }
            let slot = self.slot(next);
            next = slot.next;
            Some(&slot.value)
        })
    }

    /// The number of stored keys.
    pub(crate) fn len(&self) -> usize {
        self.live
    }
}

impl<K: std::fmt::Debug, V: std::fmt::Debug> std::fmt::Debug for KeyTable<K, V> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_map().entries(self.iter()).finish()
    }
}

impl<K: Eq + Hash, V> KeyTable<K, V> {
    #[inline]
    fn hash(key: &K) -> u64 {
        hash_key(key)
    }

    /// The id of `key`'s slot, if the table holds it.
    #[inline]
    pub(crate) fn find(&self, key: &K) -> Option<u32> {
        let mut id = *self.heads.get(&Self::hash(key))?;
        loop {
            let slot = self.slot(id);
            if slot.key == *key {
                return Some(id);
            }
            if slot.next == END {
                return None;
            }
            id = slot.next;
        }
    }

    /// The id of `key`'s slot, moving `key` into a new slot holding
    /// `make()` when the table does not hold it yet.
    #[inline]
    pub(crate) fn find_or_insert(&mut self, key: K, make: impl FnOnce() -> V) -> u32 {
        let hash = Self::hash(&key);
        let head = self.heads.get(&hash).copied();
        let mut id = head.unwrap_or(END);
        while id != END {
            let slot = self.slot(id);
            if slot.key == key {
                return id;
            }
            id = slot.next;
        }
        let slot = Slot {
            key,
            value: make(),
            hash,
            next: head.unwrap_or(END),
        };
        let id = if self.free == END {
            self.slots.push(Entry::Live(slot));
            (self.slots.len() - 1) as u32
        } else {
            let id = self.free;
            let Entry::Vacant(next_free) =
                std::mem::replace(&mut self.slots[id as usize], Entry::Live(slot))
            else {
                unreachable!("free list holds vacated slots")
            };
            self.free = next_free;
            id
        };
        self.live += 1;
        self.heads.insert(hash, id);
        id
    }

    #[inline]
    pub(crate) fn key(&self, id: u32) -> &K {
        &self.slot(id).key
    }

    #[inline]
    pub(crate) fn get(&self, id: u32) -> &V {
        &self.slot(id).value
    }

    #[inline]
    pub(crate) fn get_mut(&mut self, id: u32) -> &mut V {
        &mut self.slot_mut(id).value
    }

    /// Vacates `id`'s slot, dropping its key and returning its value.
    pub(crate) fn remove(&mut self, id: u32) -> V {
        let Entry::Live(slot) =
            std::mem::replace(&mut self.slots[id as usize], Entry::Vacant(self.free))
        else {
            panic!("live key slot")
        };
        self.free = id;
        self.live -= 1;
        let head = self.heads.get_mut(&slot.hash).expect("key hash chain");
        if *head == id {
            if slot.next == END {
                self.heads.remove(&slot.hash);
            } else {
                *head = slot.next;
            }
        } else {
            let mut previous = *head;
            loop {
                let link = self.slot_mut(previous);
                if link.next == id {
                    link.next = slot.next;
                    break;
                }
                previous = link.next;
            }
        }
        slot.value
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::hash::Hasher;

    /// A key whose hash ignores its second field, to force shared chains.
    #[derive(Debug, PartialEq, Eq)]
    struct Colliding(u32, u32);
    impl Hash for Colliding {
        fn hash<H: Hasher>(&self, hasher: &mut H) {
            self.0.hash(hasher);
        }
    }

    #[test]
    fn colliding_keys_share_a_chain_and_unlink_from_any_position() {
        let mut table = KeyTable::new();
        let ids: Vec<u32> = (0..4)
            .map(|n| table.find_or_insert(Colliding(7, n), || n))
            .collect();
        for (n, id) in ids.iter().enumerate() {
            assert_eq!(table.find(&Colliding(7, n as u32)), Some(*id));
            assert_eq!(*table.get(*id), n as u32);
        }
        assert_eq!(table.remove(ids[1]), 1);
        assert_eq!(table.remove(ids[3]), 3);
        assert_eq!(table.find(&Colliding(7, 1)), None);
        assert_eq!(table.find(&Colliding(7, 3)), None);
        assert_eq!(table.find(&Colliding(7, 0)), Some(ids[0]));
        assert_eq!(table.find(&Colliding(7, 2)), Some(ids[2]));
        let reused = table.find_or_insert(Colliding(9, 0), || 9);
        assert!(
            reused == ids[1] || reused == ids[3],
            "a vacated slot is reused"
        );
        assert_eq!(table.key(reused), &Colliding(9, 0));
        assert_eq!(table.remove(ids[0]), 0);
        assert_eq!(table.remove(ids[2]), 2);
        assert_eq!(table.find(&Colliding(7, 0)), None);
        assert_eq!(table.find(&Colliding(9, 0)), Some(reused));
    }

    #[test]
    fn a_present_key_is_found_not_inserted() {
        let mut table = KeyTable::new();
        let first = table.find_or_insert(String::from("a"), || 1);
        let again = table.find_or_insert(String::from("a"), || 2);
        assert_eq!(first, again);
        assert_eq!(*table.get(first), 1);
        *table.get_mut(first) += 10;
        assert_eq!(*table.get(first), 11);
    }
}
