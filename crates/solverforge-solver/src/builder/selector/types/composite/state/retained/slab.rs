// Coordinates point straight into the appropriate slab. Only released slots
// join its free list: a selected slot must stay empty for sibling handles.
pub(super) struct Slab<T> {
    slots: Vec<Slot<T>>,
    free: Option<usize>,
}
enum Slot<T> {
    Live { value: T, uses: usize },
    Free(Option<usize>),
    Selected,
}
impl<T> Slab<T> {
    pub(super) fn new() -> Self {
        Self {
            slots: Vec::new(),
            free: None,
        }
    }
    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.slots.len()
    }
    pub(super) fn next_slot(&self) -> usize {
        self.free.unwrap_or(self.slots.len())
    }
    pub(super) fn insert(&mut self, value: T, uses: usize) -> usize {
        let slot = Slot::Live { value, uses };
        if let Some(i) = self.free {
            let Slot::Free(next) = self.slots[i] else {
                unreachable!()
            };
            self.free = next;
            self.slots[i] = slot;
            i
        } else {
            self.slots.push(slot);
            self.slots.len() - 1
        }
    }
    pub(super) fn get(&self, i: usize) -> Option<&T> {
        match &self.slots[i] {
            Slot::Live { value, .. } => Some(value),
            _ => None,
        }
    }
    pub(super) fn get_mut(&mut self, i: usize) -> Option<&mut T> {
        match &mut self.slots[i] {
            Slot::Live { value, .. } => Some(value),
            _ => None,
        }
    }
    pub(super) fn share(&mut self, i: usize) -> &T {
        let Slot::Live { value, uses } = &mut self.slots[i] else {
            unreachable!()
        };
        *uses += 1;
        value
    }
    pub(super) fn release<R>(&mut self, i: usize, children: impl FnOnce(&T) -> R) -> Option<R> {
        let slot = &mut self.slots[i];
        let Slot::Live { value, uses } = slot else {
            return None;
        };
        *uses -= 1;
        if *uses != 0 {
            return None;
        }
        let result = children(value);
        *slot = Slot::Free(self.free.replace(i));
        Some(result)
    }
    pub(super) fn take(&mut self, i: usize) -> T {
        let Slot::Live { value, .. } = std::mem::replace(&mut self.slots[i], Slot::Selected) else {
            unreachable!()
        };
        value
    }
}

#[cfg(test)]
mod tests;
