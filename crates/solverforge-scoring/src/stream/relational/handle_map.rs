use super::RowHandle;

/// Direct side-table for handles issued by one operator's slot allocator.
/// Keys are trusted allocator slots, not arbitrary user hash keys.
#[derive(Clone, Debug)]
pub(crate) struct HandleMap<T> {
    slots: Vec<Option<(u32, T)>>,
}
impl<T> HandleMap<T> {
    pub(crate) fn new() -> Self {
        Self { slots: Vec::new() }
    }
    /// Filters preserve upstream slot numbers, even when they leave holes.
    pub(crate) fn reserve_for(&mut self, handles: &[RowHandle]) {
        if let Some(last) = handles.iter().map(|h| h.slot()).max() {
            // A filtered source can admit new rows after initialization. Keep
            // the geometric capacity of incremental insertion, without its
            // intermediate allocations or a doubling on the first new row.
            let required = (last as usize + 1).next_power_of_two();
            self.slots
                .reserve_exact(required.saturating_sub(self.slots.len()));
        }
    }
    pub(crate) fn clear(&mut self) {
        self.slots.clear();
    }
    pub(crate) fn get(&self, h: RowHandle) -> Option<&T> {
        self.slots
            .get(h.slot() as usize)?
            .as_ref()
            .and_then(|(g, v)| (*g == h.generation()).then_some(v))
    }
    pub(crate) fn get_mut(&mut self, h: RowHandle) -> Option<&mut T> {
        self.slots
            .get_mut(h.slot() as usize)?
            .as_mut()
            .and_then(|(g, v)| (*g == h.generation()).then_some(v))
    }
    pub(crate) fn insert(&mut self, h: RowHandle, value: T) -> Option<T> {
        let slot = h.slot() as usize;
        if slot >= self.slots.len() {
            self.slots.resize_with(slot + 1, || None);
        }
        self.slots[slot]
            .replace((h.generation(), value))
            .and_then(|(g, v)| (g == h.generation()).then_some(v))
    }
    pub(crate) fn remove(&mut self, h: RowHandle) -> Option<T> {
        let slot = self.slots.get_mut(h.slot() as usize)?;
        if slot.as_ref().is_some_and(|(g, _)| *g == h.generation()) {
            slot.take().map(|(_, v)| v)
        } else {
            None
        }
    }
    /// The entry of `h`. A stale entry an earlier handle left in the slot is
    /// prepared for `h` with `reset` instead of being dropped, so its
    /// allocation is kept; `make` builds the value of a slot that never held
    /// one.
    pub(crate) fn get_or_reuse(
        &mut self,
        h: RowHandle,
        make: impl FnOnce() -> T,
        reset: impl FnOnce(&mut T),
    ) -> &mut T {
        let slot = h.slot() as usize;
        if slot >= self.slots.len() {
            self.slots.resize_with(slot + 1, || None);
        }
        let entry = self.slots[slot].get_or_insert_with(|| (h.generation(), make()));
        if entry.0 != h.generation() {
            entry.0 = h.generation();
            reset(&mut entry.1);
        }
        &mut entry.1
    }
    pub(crate) fn get_or_insert_with(&mut self, h: RowHandle, make: impl FnOnce() -> T) -> &mut T {
        if self.get(h).is_none() {
            self.insert(h, make());
        }
        self.get_mut(h).expect("inserted side-table entry")
    }
}

#[test]
fn newly_accepted_rows_use_the_remaining_slot_capacity() {
    let mut map = HandleMap::new();
    let handles = std::array::from_fn::<_, 13, _>(|slot| RowHandle::new(slot as u32, 0));
    map.reserve_for(&handles);
    for h in handles {
        map.insert(h, h.slot());
    }
    let reserved = map.slots.capacity();
    for slot in 13..16 {
        map.insert(RowHandle::new(slot, 0), slot);
    }
    assert_eq!(map.slots.capacity(), reserved);
}

#[test]
fn sparse_handles_do_not_grow_the_reserved_table_during_population() {
    let mut map = HandleMap::new();
    let handles = [15, 2, 0, 7, 4, 5, 6, 8, 10, 11, 12, 13, 14].map(|slot| RowHandle::new(slot, 0));
    map.reserve_for(&handles);
    let reserved = map.slots.capacity();
    for h in handles {
        map.insert(h, h.slot());
    }
    assert_eq!(map.slots.capacity(), reserved);
    assert_eq!(map.get(RowHandle::new(1, 0)), None);
    map.clear();
    map.reserve_for(&handles);
    map.insert(RowHandle::new(15, 1), 42);
    assert_eq!(map.get(handles[0]), None);
    assert_eq!(map.slots.capacity(), reserved);
}
