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
    // Integral part of squared deviation
    squared_deviation_integral: i64,
    // Fractional numerator for incremental variance
    squared_deviation_fraction_numerator: i64,
}

impl<K: Eq + Hash> LoadBalanceAccumulator<K> {
    fn new() -> Self {
        Self {
            result: LoadBalance {
                loads: KeyTable::new(),
                unfairness: 0,
            },
            sum: 0,
            squared_deviation_integral: 0,
            squared_deviation_fraction_numerator: 0,
        }
    }

    /// Moves one item's load from `old_value` to `new_value`.
    fn change_load(&mut self, old_value: i64, new_value: i64) {
        if old_value != new_value {
            self.update_squared_deviation(old_value, new_value);
            self.sum += new_value - old_value;
        }
    }

    /// Incremental variance update formula.
    fn update_squared_deviation(&mut self, old_value: i64, new_value: i64) {
        // Term 1: x_new² - x_old²
        let term1 = new_value * new_value - old_value * old_value;

        // Term 2: 2 * (sum_others) * (sum_old - sum_new)
        let sum_others = 2 * (self.sum - old_value);
        let new_sum = self.sum - old_value + new_value;
        let sum_diff = self.sum - new_sum;

        // Term 3: sum_new² - sum_old²
        let term3 = new_sum * new_sum - self.sum * self.sum;

        // Term 4: 2 * (old*sum_old - new*sum_new)
        let term4 = 2 * (old_value * self.sum - new_value * new_sum);

        let fraction_delta = sum_others * sum_diff + term3 + term4;

        self.squared_deviation_integral += term1;
        self.squared_deviation_fraction_numerator += fraction_delta;
    }

    /// Returns unfairness as i64 (no pre-scaling).
    /// Use with `of_soft()` which handles the decimal scaling.
    fn compute_unfairness(&self) -> i64 {
        let n = self.result.loads.len();
        match n {
            0 => 0,
            1 => {
                // For n=1: sqrt(fraction + integral)
                let tmp = self.squared_deviation_fraction_numerator as f64
                    + self.squared_deviation_integral as f64;
                tmp.sqrt().round() as i64
            }
            _ => {
                // For n>1: sqrt(fraction/n + integral)
                let tmp = (self.squared_deviation_fraction_numerator as f64 / n as f64)
                    + self.squared_deviation_integral as f64;
                tmp.sqrt().round() as i64
            }
        }
    }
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
        self.squared_deviation_integral = 0;
        self.squared_deviation_fraction_numerator = 0;
    }
}
