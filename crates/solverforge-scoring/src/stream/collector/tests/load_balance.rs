use super::super::load_balance::load_balance;
use super::super::{Accumulator, Collector};

#[test]
fn test_load_balance_large_totals() {
    let collector = load_balance(|x: (u8, i64)| x.0, |x: (u8, i64)| x.1);
    for base in [1, 100_000_000, 1_600_000_000, 1_000_000_000_000] {
        let mut acc = collector.create_accumulator();
        acc.accumulate((0, base));
        acc.accumulate((1, base));
        assert_eq!(acc.finish().unfairness(), 0);

        let extra = acc.accumulate((1, 1));
        assert_eq!(acc.finish().unfairness(), 1);
        acc.retract(extra);
        assert_eq!(acc.finish().unfairness(), 0);
    }
}

#[test]
fn test_load_balance_just_below_rounding_boundary() {
    let collector = load_balance(|x: (u8, i64)| x.0, |x: (u8, i64)| x.1);
    let mut acc = collector.create_accumulator();
    acc.accumulate((0, 36_061_001));
    acc.accumulate((1, 129_283_359));
    // Twice the squared gap is one less than (2 * 65_918_161 + 1)².
    assert_eq!(acc.finish().unfairness(), 65_918_161);
}

#[test]
fn test_load_balance_equal_workloads_in_milliseconds() {
    let collector = load_balance(|x: (u8, i64)| x.0, |x: (u8, i64)| x.1);
    let mut acc = collector.create_accumulator();
    for key in 0..22 {
        acc.accumulate((key, 144_000_000));
    }
    assert_eq!(acc.finish().unfairness(), 0);

    let minute = acc.accumulate((0, 60_000));
    // 60_000 * sqrt(21 / 22) = 58_620.7
    assert_eq!(acc.finish().unfairness(), 58_621);
    acc.retract(minute);
    assert_eq!(acc.finish().unfairness(), 0);
}

#[test]
fn test_load_balance_largest_loads() {
    let collector = load_balance(|x: (u8, i64)| x.0, |x: (u8, i64)| x.1);
    let mut acc = collector.create_accumulator();
    acc.accumulate((0, 1));
    acc.accumulate((1, 6_917_529_027_641_081_857));
    assert_eq!(acc.finish().unfairness(), 4_891_431_684_499_793_330);
}

#[test]
fn test_load_balance_exact_half() {
    let collector = load_balance(|x: (u8, i64)| x.0, |x: (u8, i64)| x.1);
    let mut acc = collector.create_accumulator();
    let loads = [25, 17, 25, 27, 26, 29, 8, 1, 26, 30, 21, 2];
    for (key, load) in loads.into_iter().enumerate() {
        acc.accumulate((key as u8, load));
    }
    // The squared deviations sum to 34.5^2, and to 52.5^2 with 36 more.
    assert_eq!(acc.finish().unfairness(), 35);
    let extra = acc.accumulate((0, 36));
    assert_eq!(acc.finish().unfairness(), 53);
    acc.retract(extra);
    assert_eq!(acc.finish().unfairness(), 35);
}

#[test]
fn test_load_balance_retracts_smallest_load() {
    let collector = load_balance(|x: (u8, i64)| x.0, |x: (u8, i64)| x.1);
    let mut acc = collector.create_accumulator();
    let smallest = acc.accumulate((0, i64::MIN));
    acc.retract(smallest);
    assert_eq!(acc.finish().loads().count(), 0);
    assert_eq!(acc.finish().unfairness(), 0);

    acc.accumulate((0, 1));
    acc.accumulate((1, 3));
    assert_eq!(acc.finish().unfairness(), 1);
}

#[test]
fn test_load_balance_wide_rounding_and_retraction() {
    let collector = load_balance(|x: (u8, i64)| x.0, |x: (u8, i64)| x.1);
    let mut acc = collector.create_accumulator();
    for key in 1..=11 {
        acc.accumulate((key, i64::from(key)));
    }
    // Independent oracle: sum squared pairwise gaps, including the fixed keys.
    let fixed: u128 = (1_u128..=11)
        .flat_map(|x| (1..x).map(move |y| (x - y).pow(2)))
        .sum();
    for load in [
        1_i64 << 30,
        1 << 44,
        4_000_000_000_000_000,
        (1 << 52) - 1,
        1 << 52,
        1 << 60,
        3_000_000_000_000_000_000,
    ] {
        for offset in -2..=2 {
            let value = load + offset;
            let token = acc.accumulate((0, value));
            let gaps = fixed + (1..=11).map(|x| (value as u128 - x).pow(2)).sum::<u128>();
            // Four times the variance numerator divided by twelve is gaps / 3.
            let expected = (gaps / 3).isqrt().div_ceil(2) as i64;
            assert_eq!(acc.finish().unfairness(), expected, "load {value}");
            acc.retract(token);
            assert_eq!(acc.finish().unfairness(), 10);
        }
    }
}

#[test]
fn test_load_balance_wide_midpoint_and_key_count_boundary() {
    let collector = load_balance(|x: (usize, i64)| x.0, |x: (usize, i64)| x.1);
    let mut acc = collector.create_accumulator();
    // An odd scale preserves both exact halves in test_load_balance_exact_half.
    let scale = (1_i64 << 52) + 1;
    for (key, load) in [25, 17, 25, 27, 26, 29, 8, 1, 26, 30, 21, 2]
        .into_iter()
        .enumerate()
    {
        acc.accumulate((key, load * scale));
    }
    let extra = acc.accumulate((0, 36 * scale));
    assert_eq!(acc.finish().unfairness(), (105 * scale + 1) / 2);
    acc.retract(extra);
    assert_eq!(acc.finish().unfairness(), (69 * scale + 1) / 2);

    acc.reset();
    let gap = 1_i64 << 58;
    acc.accumulate((0, gap + 1));
    for key in 1..=256 {
        acc.accumulate((key, 1));
        if key >= 254 {
            let gaps = (key as u128) << 116;
            let expected = (4 * gaps / (key + 1) as u128).isqrt().div_ceil(2);
            assert_eq!(acc.finish().unfairness(), expected as i64);
        }
    }
}

#[test]
#[should_panic(expected = "too large to compute its unfairness")]
fn test_load_balance_overflow_panics() {
    let collector = load_balance(|x: (u8, i64)| x.0, |x: (u8, i64)| x.1);
    let mut acc = collector.create_accumulator();
    acc.accumulate((0, i64::MAX));
    acc.accumulate((1, 1));
}
