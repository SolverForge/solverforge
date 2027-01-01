use crate::builder::context::scalar::variable::CandidateValues;
use crate::phase::control::GENERATION_POLL_INTERVAL;
use std::{cmp::Reverse, collections::BinaryHeap, ops::Range};

// Trials mutate the solution. Only slice-backed domains need a snapshot;
// numeric ranges advance directly under the forager's normal stop checks.
pub(in super::super) enum Values {
    Canonical {
        remaining: Range<usize>,
        snapshot: Vec<usize>,
    },
    Ranked(BinaryHeap<Reverse<(i64, usize, usize)>>),
}

impl Default for Values {
    fn default() -> Self {
        Self::Canonical {
            remaining: 0..0,
            snapshot: Vec::new(),
        }
    }
}

impl Values {
    pub(in super::super) fn refill(
        &mut self,
        source: CandidateValues<'_>,
        mut stopped: impl FnMut() -> bool,
    ) -> Option<()> {
        let Self::Canonical {
            remaining,
            snapshot,
        } = self
        else {
            unreachable!()
        };
        snapshot.clear();
        *remaining = match source {
            CandidateValues::Range(range) => range,
            CandidateValues::Slice(values) => {
                snapshot.reserve(values.len().min(GENERATION_POLL_INTERVAL));
                for (i, chunk) in values.chunks(GENERATION_POLL_INTERVAL).enumerate() {
                    if i != 0 && stopped() {
                        snapshot.clear();
                        *remaining = 0..0;
                        return None;
                    }
                    snapshot.extend_from_slice(chunk);
                }
                0..values.len()
            }
        };
        Some(())
    }

    // Cache each key once. Source position breaks ties stably without an
    // uninterruptible sort after the last key is read.
    pub(in super::super) fn rank(
        &mut self,
        mut source: CandidateValues<'_>,
        key: impl Fn(usize) -> i64,
        mut stopped: impl FnMut() -> bool,
    ) -> Option<()> {
        if !matches!(self, Self::Ranked(_)) {
            *self = Self::Ranked(BinaryHeap::new());
        }
        let Self::Ranked(heap) = self else {
            unreachable!()
        };
        heap.clear();
        // A singleton needs no comparison and therefore no key callback.
        if source.len() == 1 {
            heap.push(Reverse((0, 0, source.next().unwrap())));
            return Some(());
        }
        heap.reserve(source.len().min(GENERATION_POLL_INTERVAL));
        for (index, value) in source.enumerate() {
            if index != 0 && index.is_multiple_of(GENERATION_POLL_INTERVAL) && stopped() {
                heap.clear();
                return None;
            }
            heap.push(Reverse((key(value), index, value)));
        }
        Some(())
    }

    pub(in super::super) fn is_empty(&self) -> bool {
        match self {
            Self::Canonical { remaining, .. } => remaining.is_empty(),
            Self::Ranked(heap) => heap.is_empty(),
        }
    }
}

impl Iterator for Values {
    type Item = usize;

    fn next(&mut self) -> Option<usize> {
        match self {
            Self::Canonical {
                remaining,
                snapshot,
            } => {
                let index = remaining.next()?;
                Some(if snapshot.is_empty() {
                    index
                } else {
                    snapshot[index]
                })
            }
            Self::Ranked(heap) => heap.pop().map(|Reverse((_, _, value))| value),
        }
    }
}
