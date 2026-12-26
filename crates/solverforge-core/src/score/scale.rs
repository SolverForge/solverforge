//! Exact integer level scaling shared by every built-in score type.

/// Multiplies one score level by an integer factor.
///
/// # Panics
/// Panics when the product overflows `i64`. Scaling is strict in every build
/// profile so a constraint weight multiplier can never wrap a score silently.
#[inline(always)]
pub(crate) fn scale_level(level: i64, factor: i64) -> i64 {
    match level.checked_mul(factor) {
        Some(scaled) => scaled,
        None => scale_overflow(factor),
    }
}

/// Panics for a score level that overflowed `i64` while scaled by `factor`.
/// Kept out of line so scaling inlines into every weighted delta as multiplies
/// and one branch.
#[cold]
#[inline(never)]
pub(crate) fn scale_overflow(factor: i64) -> ! {
    panic!("a score level overflows i64 when scaled by {factor}")
}

/* Panics for a score addition, subtraction, negation or absolute value whose
result does not fit `i64`. Score arithmetic computes every level with an
overflowing operation and branches here once; it never wraps, because a
wrapped level flips sign and turns a penalty into a reward. Saturating instead
would break `a + d - d == a`, which incremental scoring relies on. */
/// Level arithmetic for the overflowing score operations. Each wraps and ORs
/// whether the level overflowed into `overflow`, so a multi-level score is
/// checked once by its caller.
#[inline(always)]
pub(crate) fn add_level(left: i64, right: i64, overflow: &mut bool) -> i64 {
    track_overflow(left.overflowing_add(right), overflow)
}

#[inline(always)]
pub(crate) fn sub_level(left: i64, right: i64, overflow: &mut bool) -> i64 {
    track_overflow(left.overflowing_sub(right), overflow)
}

#[inline(always)]
pub(crate) fn neg_level(level: i64, overflow: &mut bool) -> i64 {
    track_overflow(level.overflowing_neg(), overflow)
}

/// Returns one level of an overflowing operation and records whether it
/// wrapped, so score arithmetic checks all levels with a single branch.
#[inline(always)]
pub(crate) fn track_overflow((level, wrapped): (i64, bool), overflow: &mut bool) -> i64 {
    *overflow |= wrapped;
    level
}

#[cold]
#[inline(never)]
#[track_caller]
pub(crate) fn arithmetic_overflow(operation: &'static str) -> ! {
    panic!("score {operation} overflows i64")
}

/// Rounds the exact product once, with halves away from zero. The caller
/// already flags non-finite factors.
#[inline(always)]
pub(crate) fn float_level(level: i64, factor: f64, overflow: &mut bool) -> i64 {
    if level == 0 {
        return 0;
    }
    // Below 2^52 every half-integer is exactly representable. If the level
    // converts exactly, rounding the product to f64 can only change which
    // integer wins when it lands on a half-integer.
    let product = level as f64 * factor;
    let twice = product + product;
    let halves = twice as i64;
    if level.unsigned_abs() <= 1 << 53
        && twice.abs() < (1_u64 << 53) as f64
        && (halves & 1 == 0 || halves as f64 != twice)
    {
        return halves / 2 + halves % 2;
    }
    exact_product(level, factor, overflow)
}

#[inline(never)]
fn exact_product(level: i64, factor: f64, overflow: &mut bool) -> i64 {
    let bits = factor.abs().to_bits();
    let exponent = bits >> 52;
    let rounded = if exponent >= 1023 + 52 {
        // Such factors are integral. Saturating outside i128 still leaves
        // the product outside i64 for any nonzero level.
        i128::from(level).saturating_mul(factor as i128)
    } else if exponent < 1023 - 64 {
        return 0;
    } else {
        // Count half-levels exactly, then round odd counts away from zero.
        let significand = (bits & ((1 << 52) - 1)) | (1 << 52);
        let product = u128::from(level.unsigned_abs()) * u128::from(significand);
        let halves = product >> (1023 + 51 - exponent);
        let magnitude = halves.div_ceil(2) as i128;
        if (level < 0) != factor.is_sign_negative() {
            -magnitude
        } else {
            magnitude
        }
    };
    i64::try_from(rounded).unwrap_or_else(|_| {
        *overflow = true;
        0
    })
}

/// Divides `level` by `divisor` and rounds to the nearest level, with exact
/// halves away from zero. Records in `overflow` when the result is outside
/// `i64`.
#[inline]
pub(crate) fn divide_level(level: i64, divisor: f64, overflow: &mut bool) -> i64 {
    // The caller already flags zero and non-finite divisors.
    if level == 0 || divisor == 0.0 || !divisor.is_finite() {
        return 0;
    }
    let twice = 2 * i128::from(level);
    let halves = if divisor.fract() == 0.0 {
        // A divisor beyond i128 saturates and still gives zero for any i64.
        twice / divisor as i128
    } else {
        // Scale both operands by a power of two so the divisor is its exact
        // signed 53-bit significand. If the numerator won't fit in i128,
        // the quotient cannot fit in i64. This also covers subnormal divisors.
        let exponent = (divisor.abs().to_bits() >> 52) as u32;
        let shift = 52 + 1023 - exponent;
        let Some(scale) = 1_i128.checked_shl(shift) else {
            *overflow = true;
            return 0;
        };
        let Some(numerator) = twice.checked_mul(scale) else {
            *overflow = true;
            return 0;
        };
        numerator / (divisor * scale as f64) as i128
    };
    i64::try_from(halves / 2 + halves % 2).unwrap_or_else(|_| {
        *overflow = true;
        0
    })
}

/// Panics for a `multiply` by a non-finite factor, a `divide` by zero or a
/// non-finite divisor, or a result that does not fit `i64`. `argument` is the
/// caller's multiplicand or divisor.
#[cold]
#[inline(never)]
#[track_caller]
pub(crate) fn float_overflow(argument: f64) -> ! {
    if !argument.is_finite() || argument == 0.0 {
        non_finite_factor(argument);
    }
    arithmetic_overflow("multiplication")
}

#[cold]
#[inline(never)]
#[track_caller]
fn non_finite_factor(factor: f64) -> ! {
    panic!("a score cannot be multiplied or divided by {factor}")
}
