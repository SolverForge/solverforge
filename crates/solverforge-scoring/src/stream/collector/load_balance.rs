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
    // 1 / number of loads, kept because most changes don't add or remove a key
    inverse_count: f64,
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
            inverse_count: 0.0,
        }
    }

    #[inline]
    fn update_count(&mut self) {
        self.inverse_count = 1.0 / self.result.loads.len() as f64;
    }

    /// Records that one item's load moved from `old` to `new`, and the new sum.
    #[inline(always)]
    fn change_load(&mut self, old: i64, new: i64, sum: Option<i64>) {
        let other_squares = self.sum_of_squares - i128::from(old).pow(2);
        let (Some(sum), Some(sum_of_squares)) =
            (sum, other_squares.checked_add(i128::from(new).pow(2)))
        else {
            load_balance_overflow();
        };
        self.sum = sum;
        self.sum_of_squares = sum_of_squares;
        self.result.unfairness = self.compute_unfairness();
    }

    /// Square root of the summed squared deviations, rounded half up.
    #[inline(always)]
    fn compute_unfairness(&self) -> i64 {
        let n = self.result.loads.len();
        if n < 2 {
            return 0;
        }
        let n = n as i64;
        let sum = i128::from(self.sum);
        if self.sum_of_squares >= 1 << 104 || n > 1 << 23 {
            if n <= 256 {
                if self.sum_of_squares >= 1 << 119
                    && self.sum_of_squares.checked_mul(n as i128).is_none()
                {
                    load_balance_overflow();
                }
                let scaled = self.sum_of_squares * i128::from(n);
                let numerator = scaled - sum * sum;
                if numerator >= 1 << 104 {
                    return self.wide_root(numerator, n);
                }
            }
            return self.exact_unfairness();
        }
        let numerator = i128::from(n) * self.sum_of_squares - sum * sum;
        let estimate = if numerator < 1 << 63 {
            (numerator as i64 as f64 * self.inverse_count).sqrt()
        } else if numerator < 1 << 91 {
            ((numerator >> SHIFT) as i64 as f64 * (self.inverse_count * SHIFTED)).sqrt()
        } else if n <= 4096 && numerator < 1 << 108 {
            // x = sqrt(N/n) < 2^52. Dropping 45 bits costs < 0.251 at N >= 2^91,
            // and < 0.01 for x >= 2^51. Conversion, reciprocal, multiplication
            // and sqrt contribute < 2.6 * 2^-53 * x. Thus |estimate-x| < 1.5.
            // n*x < 2^60, so the signed difference fits even when products wrap.
            let top = (numerator >> 45) as i64;
            let estimate = (top as f64 * (self.inverse_count * (1_u64 << 45) as f64)).sqrt();
            let k = estimate as i64;
            let nk = n * k;
            let d = (numerator as i64).wrapping_sub(nk.wrapping_mul(k + 1)) - ((n + 3) >> 2);
            return k + i64::from(d >= 0) + i64::from(d >= 2 * (nk + n)) - i64::from(d < -2 * nk);
        } else {
            return self.exact_unfairness();
        };

        // The estimate is less than 0.5 off, so the result is `floor` or
        // `floor + 1`: the latter from (floor + 1/2)^2 = floor * (floor + 1) + 1/4.
        // `4 * rest` fits i64, so the high bits of both products cancel out.
        let floor = estimate as i64;
        let product = n.wrapping_mul(floor.wrapping_mul(floor + 1));
        let rest = (numerator as i64).wrapping_sub(product);
        floor + i64::from(4 * rest >= n)
    }

    /// Round sqrt(N/n) for 2^104 <= N < 2^127 and 2 <= n <= 256.
    #[inline(always)]
    fn wide_root(&self, numerator: i128, n: i64) -> i64 {
        // Adding 2^63 rounds to units of 2^11. The discarded low word
        // costs < 2^11 in the root, floating point < 3*2^-53 * 2^63,
        // and quantization <= 2^11 even at the upper exponent boundary.
        // Thus the true root is X + e, X = x*2^11 and |e| < 2^13.
        const BIAS: u64 = 1 << 13;
        const GUARD: u64 = 1 << 16;
        let high = (numerator >> 64) as i64;
        let estimate = (high as f64 * (self.inverse_count * (1_u128 << 64) as f64)).sqrt();
        const BASE: f64 = (1_u64 << 63) as f64;
        let x = ((estimate + BASE).to_bits() - BASE.to_bits()) as i64;
        let nx = n * x;
        // (N - n*X^2)/2^22 = (nx/2^10)*e + n*e^2/2^22.
        // nx < 2^57, so the signed residual fits in 64 bits and high
        // product bits cancel. Bias the dividend to use unsigned division.
        let residual = ((numerator >> 22) as i64).wrapping_sub(nx.wrapping_mul(x));
        let step = (nx as u64) >> 10;
        let shifted = (residual as u64).wrapping_add(step * BIAS + (step >> 1));
        let delta = (shifted / step) as i64 - BIAS as i64;
        let rem = shifted % step;
        // Errors in dividend units: < 2^13 from truncating the step,
        // < 2^12 from e^2 and < 2 from the two remaining truncations.
        // Near either rounding boundary use the full integer comparison.
        if rem.wrapping_sub(GUARD) >= step - 2 * GUARD {
            return self.exact_unfairness();
        }
        let result = (x << 11).wrapping_add(delta);
        if result < 0 {
            load_balance_overflow();
        }
        result
    }

    /// One Newton correction from the exact residual, then exact midpoint tests.
    #[inline(never)]
    #[cold]
    fn exact_unfairness(&self) -> i64 {
        let n = self.result.loads.len() as i128;
        let Some(scaled) = n.checked_mul(self.sum_of_squares) else {
            load_balance_overflow();
        };
        let numerator = scaled - i128::from(self.sum).pow(2);
        if numerator == 0 {
            return 0;
        }
        const SCALE: f64 = (1_u128 << 64) as f64;
        let value = (numerator >> 64) as i64 as f64 * SCALE + numerator as u64 as f64;
        let estimate = (value * self.inverse_count).sqrt();
        let x = estimate as i64 as i128;
        let nx = n * x;
        let residual = numerator.wrapping_sub(nx.wrapping_mul(x));
        // The estimate differs from the true root by < 2^-50 relative plus
        // one unit for truncation. Thus |N - n*x*x| < 2^82 even at n = 2^32.
        // Modulo subtraction recovers that signed residual without overflow.
        let error = (residual >> 32) as i64 as f64 * 4294967296.0 + residual as u32 as f64;
        let delta = if x > 0 {
            (error / (2.0 * n as i64 as f64 * estimate)) as i64 as i128
        } else {
            0
        };
        let mut k = x + delta;
        let mut d = residual - delta * (2 * nx + n * delta) - ((n + 3) >> 2);
        while d >= n * k {
            d -= n * (2 * k + 1);
            k += 1;
        }
        while d < -n * k {
            d += n * (2 * k - 1);
            k -= 1;
        }
        i64::try_from(k).unwrap_or_else(|_| load_balance_overflow())
    }
}

// A numerator from 2^63 on loses its low bits before the conversion. That moves
// the root by at most 2^SHIFT / (2 * sqrt(2 * 2^63)) = 1/32.
const SHIFT: u32 = 28;
const SHIFTED: f64 = (1_u64 << SHIFT) as f64;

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

    #[inline(always)]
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
        let old = item.load;
        let Some(new) = old.checked_add(metric) else {
            load_balance_overflow();
        };
        item.load = new;
        if item.items == 1 {
            self.update_count();
        }
        self.change_load(old, new, self.sum.checked_add(metric));
        Some((id, metric))
    }

    #[inline(always)]
    fn retract(&mut self, value: Self::Retraction) {
        let Some((id, metric)) = value else {
            return; // Skip zero-metric entries
        };
        let item = self.result.loads.get_mut(id);
        item.items -= 1;
        let old = item.load;
        let Some(new) = old.checked_sub(metric) else {
            load_balance_overflow();
        };
        item.load = new;
        if item.items == 0 {
            self.result.loads.remove(id);
            self.update_count();
        }
        self.change_load(old, new, self.sum.checked_sub(metric));
    }

    fn with_result<T>(&self, f: impl FnOnce(&LoadBalance<K>) -> T) -> T {
        f(&self.result)
    }

    fn reset(&mut self) {
        self.result.loads.clear();
        self.result.unfairness = 0;
        self.sum = 0;
        self.sum_of_squares = 0;
        self.inverse_count = 0.0;
    }
}
