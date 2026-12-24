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
#[should_panic(expected = "too large to compute its unfairness")]
fn test_load_balance_overflow_panics() {
    let collector = load_balance(|x: (u8, i64)| x.0, |x: (u8, i64)| x.1);
    let mut acc = collector.create_accumulator();
    acc.accumulate((0, i64::MAX));
    acc.accumulate((1, 1));
}
