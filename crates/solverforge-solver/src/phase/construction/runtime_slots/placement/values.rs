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
    Prefix(Vec<(i64, usize, usize)>),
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
        draws: usize,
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
                // Keep the original interruption points, but never snapshot
                // the unreachable tail beyond a decisive draw or work limit.
                let len = values.len().min(draws);
                snapshot.reserve(len.min(GENERATION_POLL_INTERVAL));
                for (i, chunk) in values.chunks(GENERATION_POLL_INTERVAL).enumerate() {
                    if i != 0 && stopped() {
                        snapshot.clear();
                        *remaining = 0..0;
                        return None;
                    }
                    if snapshot.len() < len {
                        snapshot.extend_from_slice(&chunk[..chunk.len().min(len - snapshot.len())]);
                    }
                }
                0..len
            }
        };
        Some(())
    }

    // Cache each key once. Source position breaks ties stably without an
    // uninterruptible sort after the last key is read.
    pub(in super::super) fn rank(
        &mut self,
        mut source: CandidateValues<'_>,
        draws: usize,
        key: impl Fn(usize) -> i64,
        mut stopped: impl FnMut() -> bool,
    ) -> Option<()> {
        // The source prefix and the number of draws are different limits.
        // Price every source value, keeping only the best reachable ranks.
        if draws < source.len() {
            let mut heap = match std::mem::take(self) {
                Self::Prefix(mut rows) => {
                    rows.clear();
                    BinaryHeap::from(rows)
                }
                _ => BinaryHeap::new(),
            };
            for (index, value) in source.enumerate() {
                if index != 0 && index.is_multiple_of(GENERATION_POLL_INTERVAL) && stopped() {
                    heap.clear();
                    *self = Self::Prefix(heap.into_vec());
                    return None;
                }
                let entry = (key(value), index, value);
                if heap.len() < draws {
                    heap.push(entry);
                } else if heap.peek().is_some_and(|worst| entry < *worst) {
                    *heap.peek_mut().unwrap() = entry;
                }
            }
            let mut rows = heap.into_vec();
            let sorted = crate::phase::control::sort_observed(&mut rows, |a, b| b.cmp(a), stopped);
            if sorted.is_none() {
                rows.clear();
            }
            *self = Self::Prefix(rows);
            return sorted;
        }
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
            Self::Prefix(rows) => rows.is_empty(),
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
            Self::Prefix(rows) => rows.pop().map(|(_, _, value)| value),
            Self::Ranked(heap) => heap.pop().map(|Reverse((_, _, value))| value),
        }
    }
}
