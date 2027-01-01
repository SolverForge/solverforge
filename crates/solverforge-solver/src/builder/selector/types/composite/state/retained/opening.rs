use super::slab::Slab;
use smallvec::SmallVec;

/// One backing per opening. Draws keep the slab ID even after the flat
/// cursor closes and reopens on another Cartesian row.
pub(crate) struct OpeningPool<T> {
    values: Slab<T>,
    pins: Vec<SmallVec<[usize; 1]>>,
}

impl<T> OpeningPool<T> {
    pub(crate) fn new() -> Self {
        Self {
            values: Slab::new(),
            pins: Vec::new(),
        }
    }

    pub(crate) fn next_slot(&self) -> usize {
        self.values.next_slot()
    }

    /// Each source has one live draw and, if it can be drawn again, a
    /// cursor pin. A flat may interleave several such sources in one row.
    pub(crate) fn insert(&mut self, value: T, pin: Option<usize>) -> usize {
        let id = self.values.insert(value, 1 + usize::from(pin.is_some()));
        if let Some(flat) = pin {
            self.pin(flat, id);
        }
        id
    }

    /// Only the cursor owns this opening until a draw calls `share`.
    pub(crate) fn open(&mut self, value: T, flat: usize) -> usize {
        let id = self.values.insert(value, 1);
        self.pin(flat, id);
        id
    }

    fn pin(&mut self, flat: usize, id: usize) {
        if flat >= self.pins.len() {
            self.pins.resize_with(flat + 1, SmallVec::new);
        }
        self.pins[flat].push(id);
    }

    #[cfg(test)]
    pub(crate) fn high_water(&self) -> usize {
        self.values.len()
    }

    pub(crate) fn share(&mut self, id: usize) {
        self.values.share(id);
    }

    pub(crate) fn get(&self, id: usize) -> Option<&T> {
        self.values.get(id)
    }

    pub(crate) fn release(&mut self, id: usize) {
        self.values.release(id, |_| ());
    }

    pub(crate) fn close(&mut self, flat: usize) {
        if let Some(ids) = self.pins.get_mut(flat) {
            for id in ids.drain(..) {
                self.values.release(id, |_| ());
            }
        }
    }

    /// Selection drains the backing; outstanding siblings can only release it.
    pub(crate) fn take(&mut self, id: usize) -> T {
        self.values.take(id)
    }
}

#[cfg(test)]
mod tests;
