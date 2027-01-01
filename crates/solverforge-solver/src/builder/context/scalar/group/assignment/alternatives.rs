use super::super::super::variable::CandidateValues;
use super::ScalarAssignmentBinding;
use crate::phase::control::GENERATION_POLL_INTERVAL;
use std::{cmp::Reverse, collections::BinaryHeap, ops::Range};

// A path may succeed on its first alternative. Stream numeric ranges and
// order other domains incrementally, without an uninterruptible final sort.
pub(crate) enum Alternatives {
    Range(Range<usize>),
    Numeric(BinaryHeap<Reverse<usize>>),
    Ranked(BinaryHeap<Reverse<(Option<i64>, usize)>>),
}

impl Iterator for Alternatives {
    type Item = usize;

    fn next(&mut self) -> Option<usize> {
        match self {
            Self::Range(range) => range.next(),
            Self::Numeric(heap) => heap.pop().map(|Reverse(value)| value),
            Self::Ranked(heap) => heap.pop().map(|Reverse((_, value))| value),
        }
    }
}

fn rank<T: Ord>(
    values: impl ExactSizeIterator<Item = T>,
    mut stopped: impl FnMut() -> bool,
) -> Option<BinaryHeap<Reverse<T>>> {
    let mut heap = BinaryHeap::with_capacity(values.len().min(GENERATION_POLL_INTERVAL));
    for (index, value) in values.enumerate() {
        if (index + 1).is_multiple_of(GENERATION_POLL_INTERVAL) && stopped() {
            return None;
        }
        heap.push(Reverse(value));
    }
    Some(heap)
}

impl<S> ScalarAssignmentBinding<S> {
    pub(crate) fn path_alternatives(
        &self,
        solution: &S,
        row: usize,
        limit: Option<usize>,
        stopped: impl FnMut() -> bool,
    ) -> Option<Alternatives> {
        let source = self.target.candidates(solution, row, limit);
        let key = |value| (self.value_order_key(solution, row, value), value);
        Some(match (source, self.numeric_order()) {
            (CandidateValues::Range(range), true) => Alternatives::Range(range),
            (CandidateValues::Slice(values), true) => {
                Alternatives::Numeric(rank(values.iter().copied(), stopped)?)
            }
            (CandidateValues::Range(range), false) => {
                Alternatives::Ranked(rank(range.map(key), stopped)?)
            }
            (CandidateValues::Slice(values), false) => {
                Alternatives::Ranked(rank(values.iter().copied().map(key), stopped)?)
            }
        })
    }
}
