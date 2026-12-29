use super::{GroupedOperator, OperatorScorerSet, RowHandle, Score, SharedOperatorTerminal};
use crate::SequenceMember;
use std::collections::BTreeSet;

pub(super) type Append<O> = fn(&O, usize, &mut [RowHandle], &mut Vec<SequenceMember>) -> usize;

// A multiplier can disable an entire scorer without changing its retained
// weights. Keep the costly handles separate so disabled slots cost no visits.
pub(super) struct ActiveGroups<O> {
    append: Append<O>,
    slots: Vec<BTreeSet<RowHandle>>,
    mask: Vec<u32>,
}

impl<O> ActiveGroups<O> {
    pub(super) fn new(append: Append<O>) -> Self {
        Self {
            append,
            slots: Vec::new(),
            mask: Vec::new(),
        }
    }

    pub(super) fn clear(&mut self) {
        for slot in &mut self.slots {
            slot.clear();
        }
    }

    fn insert(&mut self, handle: RowHandle, mut penalized: impl FnMut(Option<&[u32]>) -> bool) {
        if !penalized(None) {
            return;
        }
        if let [slot] = self.slots.as_mut_slice() {
            slot.insert(handle);
            return;
        }
        // Isolate each terminal using its existing structural weight slot.
        for (i, slot) in self.slots.iter_mut().enumerate() {
            self.mask[i] = 1;
            if penalized(Some(&self.mask)) {
                slot.insert(handle);
            }
            self.mask[i] = 0;
        }
    }
}

impl<S, O, A, Scorers, Sc> SharedOperatorTerminal<S, O, A, Scorers, Sc>
where
    S: Send + Sync + 'static,
    O: GroupedOperator<S> + Send + Sync,
    Scorers: OperatorScorerSet<S, O, Sc>,
    Sc: Score,
{
    pub(super) fn initialize_sequences(&mut self) {
        let Some(groups) = &mut self.sequences else {
            return;
        };
        groups.clear();
        let count = self.scorers.constraint_count();
        groups.slots.resize_with(count, BTreeSet::new);
        groups.mask.resize(count, 0);
        for h in self.operator.handles() {
            groups.insert(h, |weights| self.scorers.penalizes_row(h, weights));
        }
    }

    #[inline]
    pub(super) fn update_sequences(&mut self) {
        let Some(groups) = &mut self.sequences else {
            return;
        };
        for h in &self.removed {
            for slot in &mut groups.slots {
                slot.remove(h);
            }
        }
        for &h in &self.inserted {
            groups.insert(h, |weights| self.scorers.penalizes_row(h, weights));
        }
    }

    pub(super) fn append_sequences(
        &self,
        descriptor: usize,
        weights: Option<&[u32]>,
        members: &mut Vec<SequenceMember>,
    ) -> usize {
        let Some(groups) = &self.sequences else {
            // Explicit builders leave sequence enumeration to the operator.
            // Its default and non-sequence collectors inspect no rows.
            if weights.is_some_and(|slots| slots.iter().all(|&weight| weight == 0)) {
                return 0;
            }
            return self.operator.append_sequence_groups(
                descriptor,
                |h| self.scorers.penalizes_row(h, weights),
                members,
            );
        };
        let mut handles = smallvec::SmallVec::<[RowHandle; 16]>::new();
        for (i, slot) in groups.slots.iter().enumerate() {
            if weights.is_none_or(|slots| slots[i] != 0) {
                handles.extend(slot.iter().copied());
            }
        }
        (groups.append)(&self.operator, descriptor, &mut handles, members)
    }
}
