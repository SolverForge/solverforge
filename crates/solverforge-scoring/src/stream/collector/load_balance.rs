//! LoadBalance collector for computing unfairness (sqrt of variance).

use std::hash::Hash;
use std::marker::PhantomData;

use super::{Accumulator, Collector};
use crate::stream::relational::KeyTable;

/// Result of load balancing - tracks loads per item and computes unfairness.
///
/// Unfairness is the square root of sum of squared deviations from mean.
/// Lower values indicate fairer distribution. Zero means perfectly balanced.
#[derive(Debug, Clone)]
pub struct LoadBalance<K> {
    /// Each balanced item, stored once, with its item count and total load.
    loads: KeyTable<K, ItemLoad>,
    // Unfairness as integer (use with of_soft() for scoring)
    unfairness: i64,
}

#[derive(Debug, Clone, Copy)]
struct ItemLoad {
    items: usize,
    load: i64,
}

impl<K> LoadBalance<K> {
    /// Returns every balanced item with its total load.
    pub fn loads(&self) -> impl Iterator<Item = (&K, i64)> {
        self.loads.iter().map(|(key, item)| (key, item.load))
    }

    /// Returns the total load of one balanced item.
    pub fn load(&self, key: &K) -> Option<i64>
    where
        K: Eq + Hash,
    {
        self.loads.find(key).map(|id| self.loads.get(id).load)
    }

    /// Returns unfairness as i64 for use with `of_soft()`.
    /// This is the raw value - `of_soft()` handles decimal scaling.
    #[inline]
    pub fn unfairness(&self) -> i64 {
        self.unfairness
    }
}

/// Creates a load balance collector.
///
/// # Example
///
/// ```
/// use solverforge_scoring::stream::collector::{load_balance, Accumulator, Collector};
///
/// struct Shift {
///     employee_id: usize,
/// }
///
/// let collector = load_balance(
///     |s: &Shift| s.employee_id,
///     |_s: &Shift| 1i64, // Each shift counts as 1
/// );
///
/// let mut acc = collector.create_accumulator();
/// acc.accumulate(collector.extract(&Shift { employee_id: 0 }));
/// acc.accumulate(collector.extract(&Shift { employee_id: 0 }));
/// acc.accumulate(collector.extract(&Shift { employee_id: 1 }));
///
/// let result = acc.finish();
/// // Employee 0 has 2, Employee 1 has 1 → unfairness = sqrt(0.5) ≈ 1
/// assert_eq!(result.unfairness(), 1);
/// ```
pub fn load_balance<K, F, M>(key_fn: F, metric_fn: M) -> LoadBalanceCollector<K, F, M>
where
    K: Eq + Hash + Send + Sync,
    F: Send + Sync,
    M: Send + Sync,
{
    LoadBalanceCollector {
        key_fn,
        metric_fn,
        _phantom: PhantomData,
    }
}

/// Collector for computing load balance unfairness.
pub struct LoadBalanceCollector<K, F, M> {
    key_fn: F,
    metric_fn: M,
    _phantom: PhantomData<fn() -> K>,
}

impl<Input, K, F, M> Collector<Input> for LoadBalanceCollector<K, F, M>
where
    Input: Copy + Send + Sync,
    K: Eq + Hash + Send + Sync,
    F: Fn(Input) -> K + Send + Sync,
    M: Fn(Input) -> i64 + Send + Sync,
{
    type Value = (K, i64);
    type Result = LoadBalance<K>;
    type Accumulator = LoadBalanceAccumulator<K>;

    #[inline]
    fn extract(&self, input: Input) -> Self::Value {
        ((self.key_fn)(input), (self.metric_fn)(input))
    }

    fn create_accumulator(&self) -> Self::Accumulator {
        LoadBalanceAccumulator::new()
    }
}

/// Accumulator for load balance with incremental variance computation (O(1) updates).
pub struct LoadBalanceAccumulator<K> {
    /// The live result: per-item loads and the current unfairness.
    result: LoadBalance<K>,
    // Sum of all loads
    sum: i64,
    // i128 because the squares of loads that fit i64 may not fit it
    sum_of_squares: i128,
}

impl<K: Eq + Hash> LoadBalanceAccumulator<K> {
    fn new() -> Self {
        Self {
            result: LoadBalance {
                loads: KeyTable::new(),
                unfairness: 0,
            },
            sum: 0,
            sum_of_squares: 0,
        }
    }

    /// Moves one item's load from `old_value` to `new_value`.
    fn change_load(&mut self, old_value: i64, new_value: i64) {
        self.sum += new_value - old_value;
        self.sum_of_squares += i128::from(new_value).pow(2) - i128::from(old_value).pow(2);
    }

    fn compute_unfairness(&self) -> i64 {
        let n = self.result.loads.len() as i128;
        if n < 2 {
            return 0;
        }

        // Subtract before converting to f64 so large, nearly equal loads keep their gap.
        let numerator = n * self.sum_of_squares - i128::from(self.sum).pow(2);
        if let Ok(value) = i64::try_from(numerator) {
            let estimate = (value as f64 / n as f64).sqrt();
            let rounded = (estimate + 0.5) as i64;

            // Conversion, division and sqrt contribute less than 4 * 2^-53 relative
            // error. The root is at most sqrt(i64::MAX), so only estimates within
            // 0.000002 of a half-integer need exact rounding.
            if (estimate - rounded as f64).abs() < 0.5 - 0.000002 {
                return rounded;
            }
        }

        exact_unfairness(numerator, n)
    }
}

// Round half up by taking the integer square root at twice the scale.
#[cold]
fn exact_unfairness(numerator: i128, n: i128) -> i64 {
    (((4 * numerator / n).isqrt() + 1) / 2) as i64
}

impl<K: Eq + Hash + Send + Sync> Accumulator<(K, i64), LoadBalance<K>>
    for LoadBalanceAccumulator<K>
{
    /// The item's slot and the metric it added; `None` for a zero metric,
    /// which contributes nothing.
    type Retraction = Option<(u32, i64)>;

    #[inline]
    fn accumulate(&mut self, value: (K, i64)) -> Self::Retraction {
        let (key, metric) = value;
        if metric == 0 {
            return None; // Skip zero-metric entries (e.g., unassigned shifts)
        }
        let id = self
            .result
            .loads
            .find_or_insert(key, || ItemLoad { items: 0, load: 0 });
        let item = self.result.loads.get_mut(id);
        item.items += 1;
        let old_value = item.load;
        item.load += metric;
        let new_value = item.load;
        self.change_load(old_value, new_value);
        self.result.unfairness = self.compute_unfairness();
        Some((id, metric))
    }

    #[inline]
    fn retract(&mut self, value: Self::Retraction) {
        let Some((id, metric)) = value else {
            return; // Skip zero-metric entries
        };
        let item = self.result.loads.get_mut(id);
        item.items -= 1;
        let old_value = item.load;
        if item.items == 0 {
            self.result.loads.remove(id);
            self.change_load(old_value, 0);
        } else {
            item.load -= metric;
            let new_value = item.load;
            self.change_load(old_value, new_value);
        }
        self.result.unfairness = self.compute_unfairness();
    }

    fn with_result<T>(&self, f: impl FnOnce(&LoadBalance<K>) -> T) -> T {
        f(&self.result)
    }

    fn reset(&mut self) {
        self.result.loads.clear();
        self.result.unfairness = 0;
        self.sum = 0;
        self.sum_of_squares = 0;
    }
}
