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
        let (old, new) = (i128::from(old_value), i128::from(new_value));
        let sum = new_value
            .checked_sub(old_value)
            .and_then(|change| self.sum.checked_add(change));
        let sum_of_squares = self.sum_of_squares.checked_add(new * new - old * old);
        let (Some(sum), Some(sum_of_squares)) = (sum, sum_of_squares) else {
            load_balance_overflow();
        };
        self.sum = sum;
        self.sum_of_squares = sum_of_squares;
    }

    /// Square root of the summed squared deviations, rounded half up.
    fn compute_unfairness(&self) -> i64 {
        let n = self.result.loads.len();
        if n < 2 {
            return 0;
        }

        // Subtract before converting to f64 so large, nearly equal loads keep their gap.
        // Slot ids are u32, so only sums of squares above this limit can overflow.
        let wide_n = n as i128;
        if self.sum_of_squares > i128::MAX >> 32
            && wide_n.checked_mul(self.sum_of_squares).is_none()
        {
            load_balance_overflow();
        }
        let sum = i128::from(self.sum);
        let numerator = wide_n * self.sum_of_squares - sum * sum;

        // Conversions, division and sqrt add less than 4 * 2^-53 relative error.
        // Closer to a half-integer than that, only the exact result is certain.
        let estimate = (to_f64(numerator) / n as f64).sqrt();
        let rounded = (estimate + 0.5) as i64;
        if (estimate - rounded as f64).abs() < 0.5 - estimate * (2.0 * f64::EPSILON) {
            return rounded;
        }
        exact_unfairness(numerator, wide_n)
    }
}

// Two i64 sized conversions are faster than the i128 one.
#[inline]
fn to_f64(value: i128) -> f64 {
    const HIGH: f64 = (1_u128 << 64) as f64;
    (value >> 64) as i64 as f64 * HIGH + value as u64 as f64
}

// Rounds sqrt(numerator / n) half up. Does not scale the numerator, which can
// be close to i128::MAX.
#[cold]
fn exact_unfairness(numerator: i128, n: i128) -> i64 {
    let (quotient, remainder) = (numerator / n, numerator % n);
    let root = quotient.isqrt();
    // (root + 1/2)^2 = root^2 + root + 1/4
    let above = quotient - root * root - root;
    let round_up = above > 0 || (above == 0 && 4 * remainder >= n);
    let Ok(rounded) = i64::try_from(root + i128::from(round_up)) else {
        load_balance_overflow();
    };
    rounded
}

#[cold]
#[inline(never)]
fn load_balance_overflow() -> ! {
    panic!("the loads of a load balance are too large to compute its unfairness")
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
        let Some(new_value) = old_value.checked_add(metric) else {
            load_balance_overflow();
        };
        item.load = new_value;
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
            let Some(new_value) = old_value.checked_sub(metric) else {
                load_balance_overflow();
            };
            item.load = new_value;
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
