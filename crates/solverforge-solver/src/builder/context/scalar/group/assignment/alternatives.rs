use super::super::super::variable::CandidateValues;
use super::ScalarAssignmentBinding;
use crate::phase::control::GENERATION_POLL_INTERVAL;
use smallvec::SmallVec;
use std::{cmp::Reverse, collections::BinaryHeap, ops::Range};

const INLINE: usize = 4;
const _: () = assert!(INLINE < GENERATION_POLL_INTERVAL);

// A path may succeed on its first alternative. Stream numeric ranges and
// order other domains incrementally, without an uninterruptible final sort.
pub(crate) enum Alternatives {
    Range(Range<usize>),
    Inline {
        values: [usize; INLINE],
        remaining: usize,
    },
    Numeric(BinaryHeap<Reverse<usize>>),
    Ranked(BinaryHeap<Reverse<(Option<i64>, usize)>>),
}

impl Iterator for Alternatives {
    type Item = usize;

    fn next(&mut self) -> Option<usize> {
        match self {
            Self::Range(range) => range.next(),
            Self::Inline { values, remaining } => {
                *remaining = remaining.checked_sub(1)?;
                Some(values[*remaining])
            }
            Self::Numeric(heap) => heap.pop().map(|Reverse(value)| value),
            Self::Ranked(heap) => heap.pop().map(|Reverse((_, value))| value),
        }
    }
}

fn rank<T: Ord>(
    values: impl ExactSizeIterator<Item = T>,
    project: impl Fn(T) -> usize,
    spill: impl FnOnce(BinaryHeap<Reverse<T>>) -> Alternatives,
    mut stopped: impl FnMut() -> bool,
) -> Option<Alternatives> {
    if values.len() <= INLINE {
        // Keep keys only while sorting, not across recursive displacements.
        let mut ranked: SmallVec<[Reverse<T>; INLINE]> = values.map(Reverse).collect();
        debug_assert!(!ranked.spilled());
        ranked.sort_unstable();
        let remaining = ranked.len();
        let mut values = [0; INLINE];
        for (slot, Reverse(item)) in values.iter_mut().zip(ranked) {
            *slot = project(item);
        }
        return Some(Alternatives::Inline { values, remaining });
    }
    let mut heap = BinaryHeap::with_capacity(values.len().min(GENERATION_POLL_INTERVAL));
    for (index, value) in values.enumerate() {
        if (index + 1).is_multiple_of(GENERATION_POLL_INTERVAL) && stopped() {
            return None;
        }
        heap.push(Reverse(value));
    }
    Some(spill(heap))
}

fn fill_short_candidates(
    source: CandidateValues<'_>,
    values: &mut Vec<usize>,
    numeric: bool,
    sort: impl FnOnce(&mut [usize]),
) {
    match source {
        CandidateValues::Range(range) => {
            values.extend(range);
            if numeric {
                return;
            }
        }
        CandidateValues::Slice(slice) => values.extend_from_slice(slice),
    }
    sort(values);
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
        self.ordered_alternatives(solution, row, source, stopped)
    }

    pub(crate) fn candidate_values_observed(
        &self,
        solution: &S,
        row: usize,
        limit: Option<usize>,
        values: &mut Vec<usize>,
        mut stopped: impl FnMut() -> bool,
    ) -> Option<()> {
        values.clear();
        let source = self.target.candidates(solution, row, limit);
        if source.len() <= GENERATION_POLL_INTERVAL {
            let numeric = self.numeric_order();
            fill_short_candidates(source, values, numeric, |values| {
                if numeric {
                    values.sort_unstable();
                } else {
                    values
                        .sort_by_key(|&value| (self.value_order_key(solution, row, value), value));
                }
            });
            return Some(());
        }
        let ordered = self.ordered_alternatives(solution, row, source, &mut stopped)?;
        for value in ordered {
            values.push(value);
            if values.len().is_multiple_of(GENERATION_POLL_INTERVAL) && stopped() {
                values.clear();
                return None;
            }
        }
        Some(())
    }

    fn ordered_alternatives(
        &self,
        solution: &S,
        row: usize,
        source: CandidateValues<'_>,
        stopped: impl FnMut() -> bool,
    ) -> Option<Alternatives> {
        Alternatives::ordered(
            source,
            self.numeric_order(),
            |value| self.value_order_key(solution, row, value),
            stopped,
        )
    }
}

impl Alternatives {
    fn ordered(
        source: CandidateValues<'_>,
        numeric: bool,
        mut key: impl FnMut(usize) -> Option<i64>,
        stopped: impl FnMut() -> bool,
    ) -> Option<Self> {
        let keyed = |value| (key(value), value);
        match (source, numeric) {
            (CandidateValues::Range(range), true) => Some(Self::Range(range)),
            (CandidateValues::Slice(values), true) => rank(
                values.iter().copied(),
                std::convert::identity,
                Self::Numeric,
                stopped,
            ),
            (CandidateValues::Range(range), false) => {
                rank(range.map(keyed), |(_, v)| v, Self::Ranked, stopped)
            }
            (CandidateValues::Slice(values), false) => rank(
                values.iter().copied().map(keyed),
                |(_, v)| v,
                Self::Ranked,
                stopped,
            ),
        }
    }
}

#[cfg(test)]
mod tests;
