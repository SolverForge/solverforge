//! One committed transition, shared read-only by every grouped cursor.
use smallvec::SmallVec;
use solverforge_core::fast_hash::FastSet;
use std::num::NonZeroU64;

#[derive(Default)]
pub(crate) struct Membership {
    previous: Option<NonZeroU64>,
    touched: SmallVec<[(usize, usize); 8]>,
    overflow: Option<Box<FastSet<(usize, usize)>>>,
}

impl Membership {
    pub(crate) fn begin(&mut self, previous: Option<NonZeroU64>) {
        self.previous = previous;
        self.touched.clear();
        if let Some(extra) = &mut self.overflow {
            extra.clear();
        }
    }
    pub(crate) fn touch(&mut self, descriptor: usize, row: usize, scalar: bool) {
        if !scalar {
            self.previous = None;
        }
        if self.previous.is_none() {
            return;
        }
        let key = (descriptor, row);
        // Keep ordinary edits inline. Large compounds must not shift a sorted
        // vector on every write, nor record one entry per repeated write.
        if let Err(index) = self.touched.binary_search(&key) {
            if self.touched.len() < self.touched.inline_size() {
                self.touched.insert(index, key);
            } else {
                self.overflow
                    .get_or_insert_with(Default::default)
                    .insert(key);
            }
        }
    }
    pub(crate) fn rows(
        &mut self,
        old: Option<NonZeroU64>,
        new: Option<NonZeroU64>,
    ) -> Option<&[(usize, usize)]> {
        if self.previous != old
            || old?.get().checked_add(1)? != new?.get()
            || self.touched.is_empty()
        {
            return None;
        }
        if let Some(extra) = self.overflow.as_mut().filter(|set| !set.is_empty()) {
            self.touched.extend(extra.drain());
            self.touched.sort_unstable();
        }
        Some(&self.touched)
    }
}

#[cfg(test)]
mod tests;
