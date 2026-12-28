//! One committed transition, shared read-only by every grouped cursor.
use smallvec::SmallVec;
use std::num::NonZeroU64;

#[derive(Default)]
pub(crate) struct Membership {
    previous: Option<NonZeroU64>,
    touched: SmallVec<[(usize, usize); 8]>,
}

impl Membership {
    pub(crate) fn begin(&mut self, previous: Option<NonZeroU64>) {
        self.previous = previous;
        self.touched.clear();
    }
    pub(crate) fn touch(&mut self, descriptor: usize, row: usize, scalar: bool) {
        if !scalar {
            self.previous = None;
        }
        if self.previous.is_some() {
            self.touched.push((descriptor, row));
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
        self.touched.sort_unstable();
        self.touched.dedup();
        Some(&self.touched)
    }
}
