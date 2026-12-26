// Score arithmetic panics on overflow in every build profile; run these
// with `cargo test --release` too, where plain `i64` operators would wrap.

use crate::score::*;

#[test]
#[should_panic(expected = "score addition overflows i64")]
fn soft_score_addition_overflow_panics() {
    let _ = SoftScore::of(std::hint::black_box(i64::MAX)) + SoftScore::of(1);
}

#[test]
#[should_panic(expected = "score subtraction overflows i64")]
fn soft_score_subtraction_overflow_panics() {
    let _ = SoftScore::of(std::hint::black_box(i64::MIN)) - SoftScore::of(1);
}

#[test]
#[should_panic(expected = "score addition overflows i64")]
fn hard_soft_score_addition_overflow_panics() {
    let _ = HardSoftScore::of_soft(std::hint::black_box(i64::MAX)) + HardSoftScore::ONE_SOFT;
}

#[test]
#[should_panic(expected = "score negation overflows i64")]
fn hard_soft_score_negation_overflow_panics() {
    let _ = -HardSoftScore::of_hard(std::hint::black_box(i64::MIN));
}

#[test]
#[should_panic(expected = "score subtraction overflows i64")]
fn hard_soft_score_subtraction_overflow_panics() {
    let _ = HardSoftScore::of_hard(std::hint::black_box(i64::MIN)) - HardSoftScore::ONE_HARD;
}

#[test]
#[should_panic(expected = "score addition overflows i64")]
fn hard_medium_soft_score_addition_overflow_panics() {
    let _ = HardMediumSoftScore::of_medium(std::hint::black_box(i64::MAX))
        + HardMediumSoftScore::ONE_MEDIUM;
}

#[test]
#[should_panic(expected = "score negation overflows i64")]
fn hard_medium_soft_score_negation_overflow_panics() {
    let _ = -HardMediumSoftScore::of_soft(std::hint::black_box(i64::MIN));
}

#[test]
#[should_panic(expected = "score addition overflows i64")]
fn decimal_score_addition_overflow_panics() {
    let _ = HardSoftDecimalScore::of_soft_scaled(std::hint::black_box(i64::MAX))
        + HardSoftDecimalScore::of_soft_scaled(1);
}

#[test]
#[should_panic(expected = "attempt to multiply with overflow")]
fn decimal_score_unscaled_constructor_overflow_panics() {
    let _ = HardSoftDecimalScore::of_hard(std::hint::black_box(-100_000_000_000_000));
}

#[test]
#[should_panic(expected = "attempt to multiply with overflow")]
fn decimal_score_of_overflow_panics() {
    let _ = HardSoftDecimalScore::of(0, std::hint::black_box(92_233_720_368_548));
}

#[test]
#[should_panic(expected = "score addition overflows i64")]
fn bendable_score_addition_overflow_panics() {
    let _ = BendableScore::<1, 2>::of([0], [0, std::hint::black_box(i64::MAX)])
        + BendableScore::one_soft(1);
}

#[test]
#[should_panic(expected = "score negation overflows i64")]
fn bendable_score_negation_overflow_panics() {
    let _ = -BendableScore::<2, 1>::of([0, std::hint::black_box(i64::MIN)], [0]);
}

#[test]
#[should_panic(expected = "score subtraction overflows i64")]
fn bendable_score_subtraction_overflow_panics() {
    let _ = BendableScore::<1, 1>::of([std::hint::black_box(i64::MIN)], [0])
        - BendableScore::one_hard(0);
}

#[test]
#[should_panic(expected = "score absolute value overflows i64")]
fn abs_of_min_level_panics() {
    let _ = HardSoftScore::of_soft(std::hint::black_box(i64::MIN)).abs();
}

#[test]
#[should_panic(expected = "a score cannot be multiplied or divided by NaN")]
fn multiply_by_nan_panics() {
    let _ = HardSoftScore::of_soft(5).multiply(std::hint::black_box(f64::NAN));
}

#[test]
#[should_panic(expected = "score multiplication overflows i64")]
fn multiply_out_of_range_panics() {
    let _ = HardSoftScore::of_soft(5).multiply(std::hint::black_box(1e300));
}

#[test]
#[should_panic(expected = "a score cannot be multiplied or divided by 0")]
fn divide_by_zero_panics() {
    let _ = HardSoftScore::of_soft(5).divide(std::hint::black_box(0.0));
}

#[test]
#[should_panic(expected = "a score cannot be multiplied or divided by NaN")]
fn bendable_multiply_by_nan_panics() {
    let _ = BendableScore::<1, 1>::of([1], [1]).multiply(std::hint::black_box(f64::NAN));
}

#[test]
fn in_range_arithmetic_is_unchanged() {
    let a = HardSoftScore::of(-3, i64::MAX - 1);
    let d = HardSoftScore::ONE_SOFT;
    assert_eq!(a + d - d, a);
    assert_eq!(
        -HardSoftScore::of_hard(i64::MIN + 1),
        HardSoftScore::of_hard(i64::MAX)
    );
    assert_eq!(HardSoftScore::of_soft(-7).abs(), HardSoftScore::of_soft(7));
    assert_eq!(
        HardSoftScore::of_soft(5).multiply(2.5),
        HardSoftScore::of_soft(13)
    );
    assert_eq!(
        HardSoftScore::of_soft(5).divide(2.0),
        HardSoftScore::of_soft(3)
    );
    assert_eq!(
        BendableScore::<1, 2>::of([1], [2, 3]) - BendableScore::of([1], [1, 1]),
        BendableScore::of([0], [1, 2])
    );
    assert_eq!(HardSoftDecimalScore::of(-2, 1).hard_scaled(), -200_000);
}

#[test]
fn division_rounds_half_levels_away_from_zero() {
    assert_eq!(
        HardSoftScore::of(-49, 49).divide(98.0),
        HardSoftScore::of(-1, 1)
    );
    assert_eq!(
        BendableScore::of([49], [-49]).divide(-98.0),
        BendableScore::of([-1], [1])
    );
}

#[test]
fn division_below_half_does_not_round_up() {
    // The binary divisor is just above 2/5, though its reciprocal rounds to 2.5.
    assert_eq!(SoftScore::of(1).divide(0.4), SoftScore::of(2));
    assert_eq!(SoftScore::of(37).divide(14.8), SoftScore::of(2));
    assert_eq!(
        SoftScore::of(9_007_199_254_740_994).divide(3.0),
        SoftScore::of(3_002_399_751_580_331)
    );
}

#[test]
fn fractional_division_keeps_integer_precision() {
    // 2^53 + 1 is a multiple of three, so division by 3/2 is exact.
    let level = 9_007_199_254_740_993;
    let quotient = level / 3 * 2;
    assert_eq!(
        HardSoftScore::of(level, -level).divide(-1.5),
        HardSoftScore::of(-quotient, quotient)
    );
    assert_eq!(
        BendableScore::of([i64::MAX], [1]).divide(1.5),
        BendableScore::of([6_148_914_691_236_517_205], [1])
    );
}

#[test]
fn fractional_division_handles_tiny_divisors() {
    assert_eq!(
        SoftScore::of(-1).divide(2.0_f64.powi(-63)),
        SoftScore::of(i64::MIN)
    );
    assert_eq!(
        SoftScore::zero().divide(f64::from_bits(1)),
        SoftScore::zero()
    );
}

#[test]
#[should_panic(expected = "score multiplication overflows i64")]
fn fractional_division_overflow_panics() {
    let _ = SoftScore::of(1).divide(f64::from_bits(1));
}

#[test]
fn division_counts_halves_beyond_i64() {
    assert_eq!(
        SoftScore::of(i64::MIN).divide(18_446_744_073_709_551_616.0),
        SoftScore::of(-1)
    );
    assert_eq!(SoftScore::of(i64::MAX).divide(f64::MAX), SoftScore::of(0));
}

#[test]
fn division_by_one_keeps_every_level() {
    for level in [i64::MIN, i64::MIN + 1, -1, 0, 1, i64::MAX - 1, i64::MAX] {
        assert_eq!(SoftScore::of(level).divide(1.0), SoftScore::of(level));
    }
}

#[test]
#[should_panic(expected = "score multiplication overflows i64")]
fn division_overflow_panics() {
    let _ = SoftScore::of(i64::MIN).divide(-1.0);
}

#[test]
fn multiplication_by_one_preserves_extreme_levels() {
    let score = HardSoftScore::of(i64::MIN + 1, i64::MAX);
    assert_eq!(score.overflowing_multiply(1.0), (score, false));
    assert_eq!(score.multiply(1.0), score);
    assert_eq!(score.multiply(-1.0), -score);
}

#[test]
fn multiplication_rounds_the_exact_product_once() {
    let level = (1_i64 << 53) + 1;
    let half = (level + 1) / 2;
    assert_eq!(
        BendableScore::of([level], [-level]).multiply(-0.5),
        BendableScore::of([-half], [half])
    );
    // The binary value of 0.3 is just below 3/10.
    assert_eq!(
        HardSoftScore::of(5, -5).multiply(0.3),
        HardSoftScore::of(1, -1)
    );
}

#[test]
fn multiplication_handles_extreme_exponents() {
    let tiny = 2.0_f64.powi(-64);
    assert_eq!(
        HardSoftScore::of(i64::MIN, i64::MAX).multiply(tiny),
        HardSoftScore::of(-1, 0)
    );
    assert_eq!(
        SoftScore::of(i64::MIN).multiply(f64::from_bits(1)),
        SoftScore::zero()
    );
    assert_eq!(
        SoftScore::of(-1).multiply(2.0_f64.powi(63)),
        SoftScore::of(i64::MIN)
    );
    assert!(SoftScore::of(i64::MIN).overflowing_multiply(-1.0).1);
    assert!(SoftScore::of(1).overflowing_multiply(f64::MAX).1);
}
