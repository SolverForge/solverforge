use std::collections::BTreeMap;
use std::marker::PhantomData;

use super::{Accumulator, Collector};

/// A consecutive run of unique integer points.
///
/// `item_count` includes duplicate input items mapped to points in the run.
/// `point_count` counts only unique points.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Run {
    start: i64,
    end: i64,
    point_count: usize,
    item_count: usize,
}

impl Run {
    fn new(start: i64, end: i64, point_count: usize, item_count: usize) -> Self {
        Self {
            start,
            end,
            point_count,
            item_count,
        }
    }

    /// Returns the first point of the run.
    #[inline]
    pub fn start(&self) -> i64 {
        self.start
    }

    /// Returns the last point of the run (inclusive).
    #[inline]
    pub fn end(&self) -> i64 {
        self.end
    }

    /// Returns the number of unique points in the run.
    #[inline]
    pub fn point_count(&self) -> usize {
        self.point_count
    }

    /// Returns the number of input items mapped to points of the run.
    #[inline]
    pub fn item_count(&self) -> usize {
        self.item_count
    }
}

/// Aggregated consecutive-run result.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Runs {
    runs: Vec<Run>,
    point_count: usize,
    item_count: usize,
}

impl Runs {
    pub(super) fn push_gap(&mut self, start: i64, end_exclusive: i64) {
        if start < end_exclusive {
            let count =
                usize::try_from(start.abs_diff(end_exclusive)).expect("gap length exceeds usize");
            self.runs
                .push(Run::new(start, end_exclusive - 1, count, count));
            self.point_count = self
                .point_count
                .checked_add(count)
                .expect("complement exceeds usize");
            self.item_count = self.point_count;
        }
    }

    /// Returns the runs in ascending order.
    #[inline]
    pub fn runs(&self) -> &[Run] {
        &self.runs
    }

    /// Returns the number of unique points across all runs.
    #[inline]
    pub fn point_count(&self) -> usize {
        self.point_count
    }

    /// Returns the number of input items across all runs.
    #[inline]
    pub fn item_count(&self) -> usize {
        self.item_count
    }

    /// Returns the number of runs.
    #[inline]
    pub fn len(&self) -> usize {
        self.runs.len()
    }

    /// Returns `true` when there are no runs.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.runs.is_empty()
    }
}

/// Creates a collector that groups extracted `i64` points into consecutive runs.
///
/// Duplicate points increase the `item_count` of their run but count as one unique
/// point for `point_count`.
pub fn consecutive_runs<F>(index_fn: F) -> RunsCollector<F>
where
    F: Send + Sync,
{
    RunsCollector {
        index_fn,
        _phantom: PhantomData,
    }
}

/// Collector for consecutive runs over concrete i64 indexes.
pub struct RunsCollector<F> {
    index_fn: F,
    _phantom: PhantomData<fn()>,
}

impl<Input, F> Collector<Input> for RunsCollector<F>
where
    Input: Send + Sync,
    F: Fn(Input) -> i64 + Send + Sync,
{
    type Value = i64;
    type Result = Runs;
    type Accumulator = RunsAccumulator;

    #[inline]
    fn extract(&self, input: Input) -> Self::Value {
        (self.index_fn)(input)
    }

    fn create_accumulator(&self) -> Self::Accumulator {
        RunsAccumulator::new()
    }
}

/// Incremental accumulator for consecutive runs.
pub struct RunsAccumulator {
    points: BTreeMap<i64, usize>,
    item_count: usize,
}

impl RunsAccumulator {
    fn new() -> Self {
        Self {
            points: BTreeMap::new(),
            item_count: 0,
        }
    }
}

impl Accumulator<i64, Runs> for RunsAccumulator {
    type Retraction = i64;

    fn tracks_sequence_points() -> bool {
        true
    }
    fn sequence_point(token: &Self::Retraction) -> Option<i64> {
        Some(*token)
    }

    #[inline]
    fn accumulate(&mut self, value: i64) -> Self::Retraction {
        *self.points.entry(value).or_insert(0) += 1;
        self.item_count += 1;
        value
    }

    #[inline]
    fn retract(&mut self, value: Self::Retraction) {
        let Some(count) = self.points.get_mut(&value) else {
            return;
        };
        *count = count.saturating_sub(1);
        self.item_count = self.item_count.saturating_sub(1);
        if *count == 0 {
            self.points.remove(&value);
        }
    }

    fn with_result<T>(&self, f: impl FnOnce(&Runs) -> T) -> T {
        let result = runs_from_counts(&self.points, self.item_count);
        f(&result)
    }

    #[inline]
    fn reset(&mut self) {
        self.points.clear();
        self.item_count = 0;
    }
}

pub(super) fn runs_from_counts(points: &BTreeMap<i64, usize>, item_count: usize) -> Runs {
    let point_count = points.len();
    let mut runs = Vec::new();

    let mut current_start = None;
    let mut previous = 0;
    let mut current_point_count = 0;
    let mut current_item_count = 0;

    for (&point, &count) in points {
        match current_start {
            None => {
                current_start = Some(point);
                previous = point;
                current_point_count = 1;
                current_item_count = count;
            }
            Some(_) if previous.checked_add(1) == Some(point) => {
                previous = point;
                current_point_count += 1;
                current_item_count += count;
            }
            Some(start) => {
                runs.push(Run::new(
                    start,
                    previous,
                    current_point_count,
                    current_item_count,
                ));
                current_start = Some(point);
                previous = point;
                current_point_count = 1;
                current_item_count = count;
            }
        }
    }

    if let Some(start) = current_start {
        runs.push(Run::new(
            start,
            previous,
            current_point_count,
            current_item_count,
        ));
    }

    Runs {
        runs,
        point_count,
        item_count,
    }
}
