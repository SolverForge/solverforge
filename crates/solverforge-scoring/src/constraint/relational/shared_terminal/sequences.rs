use super::{GroupedOperator, OperatorScorerSet, RowHandle, Score, SharedOperatorTerminal};
use crate::SequenceMember;
use std::collections::BTreeMap;

pub(super) type Append<O> = fn(&O, usize, RowHandle, &mut Vec<SequenceMember>) -> usize;

// A multiplier can disable an entire scorer without changing its retained
// weights. Keep the costly handles separate so disabled slots cost no visits.
pub(super) struct ActiveGroups<O> {
    append: Append<O>,
    sequence_removals: fn(&O) -> &[(usize, usize)],
    // Replay only the changed positions; the operator owns the dense permutation.
    len: usize,
    slots: Vec<BTreeMap<usize, RowHandle>>,
    mask: Vec<u32>,
}

impl<O> ActiveGroups<O> {
    pub(super) fn new(append: Append<O>, sequence_removals: fn(&O) -> &[(usize, usize)]) -> Self {
        Self {
            append,
            sequence_removals,
            len: 0,
            slots: Vec::new(),
            mask: Vec::new(),
        }
    }

    pub(super) fn clear(&mut self) {
        self.len = 0;
        for slot in &mut self.slots {
            slot.clear();
        }
    }

    fn remove(&mut self, position: usize) {
        self.len -= 1;
        let tail = self.len;
        for slot in &mut self.slots {
            slot.remove(&position);
            if let Some(moved) = slot.remove(&tail) {
                slot.insert(position, moved);
            }
        }
    }

    fn insert(&mut self, handle: RowHandle, mut penalized: impl FnMut(Option<&[u32]>) -> bool) {
        let position = self.len;
        self.len += 1;
        if !penalized(None) {
            return;
        }
        if let [slot] = self.slots.as_mut_slice() {
            slot.insert(position, handle);
            return;
        }
        // Isolate each terminal using its existing structural weight slot.
        for (i, slot) in self.slots.iter_mut().enumerate() {
            self.mask[i] = 1;
            if penalized(Some(&self.mask)) {
                slot.insert(position, handle);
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
        groups.slots.resize_with(count, BTreeMap::new);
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
        let offsets = (groups.sequence_removals)(&self.operator);
        debug_assert_eq!(offsets.len(), self.removed.len());
        let mut inserted = self.inserted.iter().copied().enumerate().peekable();
        for &(offset, position) in offsets {
            while let Some((_, added)) = inserted.next_if(|&(i, _)| i < offset) {
                groups.insert(added, |weights| self.scorers.penalizes_row(added, weights));
            }
            groups.remove(position);
        }
        for (_, h) in inserted {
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
        let mut enabled = groups.slots.iter().enumerate().filter_map(|(i, slot)| {
            (!slot.is_empty() && weights.is_none_or(|slots| slots[i] != 0)).then_some(slot)
        });
        let Some(first) = enabled.next() else {
            return 0;
        };
        let mut append = |&h: &RowHandle| (groups.append)(&self.operator, descriptor, h, members);
        let Some(second) = enabled.next() else {
            return first.values().map(append).sum();
        };
        // Merge borrowed cursors in dense order, advancing overlapping slots together.
        let mut cursors: smallvec::SmallVec<[_; 4]> = [first, second]
            .into_iter()
            .chain(enabled)
            .map(|slot| slot.iter().peekable())
            .collect();
        let mut visited = 0;
        while let Some((position, handle)) = cursors
            .iter_mut()
            .filter_map(|cursor| cursor.peek().copied())
            .min_by_key(|&(position, _)| position)
        {
            visited += append(handle);
            for cursor in &mut cursors {
                cursor.next_if(|&(key, _)| key == position);
            }
        }
        visited
    }
}
