/* Tests for collector module.

Tests extracted from:
- load_balance.rs (6 tests)
*/

use super::super::collect_vec::collect_vec;
use super::super::indexed_presence::indexed_presence;
use super::super::load_balance::load_balance;
use super::super::runs::consecutive_runs;
use super::super::{Accumulator, Collector};

/* ============================================================================
CollectVec collector tests
============================================================================
*/

#[test]
fn test_collect_vec_empty_returns_empty_vec() {
    let collector = collect_vec(|value: &i32| *value);
    let acc = collector.create_accumulator();

    assert_eq!(acc.with_result(|values| values.to_vec()), Vec::<i32>::new());
}

#[test]
fn test_collect_vec_accumulates_mapped_values() {
    let collector = collect_vec(|value: &i32| *value + 1);
    let mut acc = collector.create_accumulator();

    for value in [1, 2, 3] {
        acc.accumulate(collector.extract(&value));
    }

    assert_eq!(acc.with_result(|values| values.to_vec()), vec![2, 3, 4]);
}

#[test]
fn test_collect_vec_accumulates_owned_non_copy_values() {
    struct LabeledItem {
        label: &'static str,
    }

    let collector = collect_vec(|item: &LabeledItem| format!("{}-label", item.label));
    let mut acc = collector.create_accumulator();
    let mut first_alpha = None;

    for label in ["alpha", "beta", "alpha"] {
        let item = LabeledItem { label };
        let token = acc.accumulate(collector.extract(&item));
        if label == "alpha" && first_alpha.is_none() {
            first_alpha = Some(token);
        }
    }

    acc.retract(first_alpha.expect("first alpha token"));

    assert_eq!(
        acc.with_result(|values| values.to_vec()),
        vec![String::from("beta-label"), String::from("alpha-label")]
    );
}

#[test]
fn test_collect_vec_retains_duplicate_values() {
    let collector = collect_vec(|value: &i32| *value);
    let mut acc = collector.create_accumulator();

    for value in [1, 1, 2] {
        acc.accumulate(collector.extract(&value));
    }

    assert_eq!(acc.with_result(|values| values.to_vec()), vec![1, 1, 2]);
}

#[test]
fn test_collect_vec_retract_removes_exactly_one_duplicate() {
    let collector = collect_vec(|value: &i32| *value);
    let mut acc = collector.create_accumulator();
    let mut first_one = None;

    for value in [1, 1, 2] {
        let token = acc.accumulate(collector.extract(&value));
        if value == 1 && first_one.is_none() {
            first_one = Some(token);
        }
    }
    acc.retract(first_one.expect("first one token"));

    assert_eq!(acc.with_result(|values| values.to_vec()), vec![1, 2]);
}

#[test]
fn test_collect_vec_reset_clears_state() {
    let collector = collect_vec(|value: &i32| *value);
    let mut acc = collector.create_accumulator();

    acc.accumulate(collector.extract(&1));
    acc.accumulate(collector.extract(&2));
    acc.reset();

    assert_eq!(acc.with_result(|values| values.to_vec()), Vec::<i32>::new());
}

#[test]
fn test_collect_vec_incremental_retract_matches_rebuilt_collection() {
    let collector = collect_vec(|value: &i32| *value);
    let mut incremental = collector.create_accumulator();
    let mut first_one = None;
    let mut four = None;

    for value in [4, 1, 2, 1, 3] {
        let token = incremental.accumulate(collector.extract(&value));
        if value == 1 && first_one.is_none() {
            first_one = Some(token);
        }
        if value == 4 {
            four = Some(token);
        }
    }
    incremental.retract(first_one.expect("first one token"));
    incremental.retract(four.expect("four token"));

    let mut rebuilt = collector.create_accumulator();
    for value in [2, 1, 3] {
        rebuilt.accumulate(collector.extract(&value));
    }

    let mut incremental_values = incremental.with_result(|values| values.to_vec());
    let mut rebuilt_values = rebuilt.with_result(|values| values.to_vec());
    incremental_values.sort_unstable();
    rebuilt_values.sort_unstable();

    assert_eq!(incremental_values, rebuilt_values);
}

/* ============================================================================
LoadBalance collector tests
============================================================================
*/

#[test]
fn test_perfectly_balanced() {
    let collector = load_balance(|x: &i32| *x, |_| 1i64);
    let mut acc = collector.create_accumulator();

    // Two items with equal load
    acc.accumulate(collector.extract(&0));
    acc.accumulate(collector.extract(&1));

    let result = acc.finish();
    assert_eq!(result.unfairness(), 0);
}

#[test]
fn test_unbalanced() {
    let collector = load_balance(|x: &i32| *x, |_| 1i64);
    let mut acc = collector.create_accumulator();

    // Item 0 has 2 load, Item 1 has 1 load
    acc.accumulate(collector.extract(&0));
    acc.accumulate(collector.extract(&0));
    acc.accumulate(collector.extract(&1));

    let result = acc.finish();
    /* For loads [2, 1], mean = 1.5
    Squared deviations: (2-1.5)^2 + (1-1.5)^2 = 0.25 + 0.25 = 0.5
    unfairness = sqrt(0.5) ~ 0.707 -> rounds to 1
    */
    assert_eq!(result.unfairness(), 1);
}

#[test]
fn test_retract() {
    let collector = load_balance(|x: &i32| *x, |_| 1i64);
    let mut acc = collector.create_accumulator();

    acc.accumulate(collector.extract(&0));
    let zero = acc.accumulate(collector.extract(&0));
    acc.accumulate(collector.extract(&1));

    // Remove one from item 0 -> now balanced
    acc.retract(zero);

    let result = acc.finish();
    assert_eq!(result.unfairness(), 0);
}

#[test]
fn test_empty() {
    let collector = load_balance(|x: &i32| *x, |_| 1i64);
    let acc = collector.create_accumulator();

    let result = acc.finish();
    assert_eq!(result.unfairness(), 0);
}

#[test]
fn test_single_item() {
    let collector = load_balance(|x: &i32| *x, |_| 1i64);
    let mut acc = collector.create_accumulator();

    acc.accumulate(collector.extract(&0));
    acc.accumulate(collector.extract(&0));
    acc.accumulate(collector.extract(&0));

    let result = acc.finish();
    // Single item always has 0 variance from mean (it IS the mean)
    assert_eq!(result.load(&0), Some(3));
    assert_eq!(result.loads().collect::<Vec<_>>(), vec![(&0, 3)]);
}

// Baseline load balance test: checks incremental add/retract correctness.
// Note: We return i64 (rounded) so 0.707 -> 1.
#[test]
fn test_load_balance_standard_deviation() {
    struct LoadBalanced {
        value: &'static str,
        metric: i64,
    }

    let collector = load_balance(|lb: &LoadBalanced| lb.value, |lb: &LoadBalanced| lb.metric);
    let mut acc = collector.create_accumulator();

    // Default state
    assert_eq!(acc.finish().unfairness(), 0);

    // Add A with metric 2
    let a = LoadBalanced {
        value: "A",
        metric: 2,
    };
    let a_token = acc.accumulate(collector.extract(&a));
    assert_eq!(acc.finish().unfairness(), 0); // Single item

    // Add B with metric 1 -> A=2, B=1
    let b = LoadBalanced {
        value: "B",
        metric: 1,
    };
    let b_first = acc.accumulate(collector.extract(&b));
    // sqrt((2-1.5)^2 + (1-1.5)^2) = sqrt(0.5) ~ 0.707 -> rounds to 1
    assert_eq!(acc.finish().unfairness(), 1);

    // Add another B -> A=2, B=2 -> perfectly balanced
    let b_second = acc.accumulate(collector.extract(&b));
    assert_eq!(acc.finish().unfairness(), 0);

    // Retract B -> A=2, B=1 again
    acc.retract(b_second);
    assert_eq!(acc.finish().unfairness(), 1);

    // Retract B completely -> only A left
    acc.retract(b_first);
    assert_eq!(acc.finish().unfairness(), 0);

    // Retract A -> empty
    acc.retract(a_token);
    assert_eq!(acc.finish().unfairness(), 0);
}

/* ============================================================================
Consecutive run collector tests
============================================================================
*/

#[test]
fn test_consecutive_runs_empty() {
    let collector = consecutive_runs(|value: &i64| *value);
    let acc = collector.create_accumulator();

    let result = acc.finish();
    assert!(result.is_empty());
    assert_eq!(result.point_count(), 0);
    assert_eq!(result.item_count(), 0);
}

#[test]
fn test_consecutive_runs_one_run() {
    let collector = consecutive_runs(|value: &i64| *value);
    let mut acc = collector.create_accumulator();

    for value in [3, 1, 2] {
        acc.accumulate(collector.extract(&value));
    }

    let result = acc.finish();
    assert_eq!(result.len(), 1);
    assert_eq!(result.runs()[0].start(), 1);
    assert_eq!(result.runs()[0].end(), 3);
    assert_eq!(result.runs()[0].point_count(), 3);
    assert_eq!(result.runs()[0].item_count(), 3);
}

#[test]
fn test_consecutive_runs_multiple_runs() {
    let collector = consecutive_runs(|value: &i64| *value);
    let mut acc = collector.create_accumulator();

    for value in [8, 1, 2, 4, 5, 10] {
        acc.accumulate(collector.extract(&value));
    }

    let result = acc.finish();
    assert_eq!(result.len(), 4);
    assert_eq!(result.runs()[0].start(), 1);
    assert_eq!(result.runs()[0].end(), 2);
    assert_eq!(result.runs()[1].start(), 4);
    assert_eq!(result.runs()[1].end(), 5);
    assert_eq!(result.runs()[2].start(), 8);
    assert_eq!(result.runs()[2].end(), 8);
    assert_eq!(result.runs()[3].start(), 10);
    assert_eq!(result.runs()[3].end(), 10);
}

#[test]
fn test_consecutive_runs_duplicates_count_items_not_points() {
    let collector = consecutive_runs(|value: &i64| *value);
    let mut acc = collector.create_accumulator();

    for value in [1, 1, 2, 4, 4, 4] {
        acc.accumulate(collector.extract(&value));
    }

    let result = acc.finish();
    assert_eq!(result.point_count(), 3);
    assert_eq!(result.item_count(), 6);
    assert_eq!(result.runs()[0].point_count(), 2);
    assert_eq!(result.runs()[0].item_count(), 3);
    assert_eq!(result.runs()[1].point_count(), 1);
    assert_eq!(result.runs()[1].item_count(), 3);
}

#[test]
fn test_indexed_presence_active_runs_and_membership() {
    let collector = indexed_presence(|value: &i64| *value);
    let mut acc = collector.create_accumulator();

    for value in [4, 2, 3, 7, 7] {
        acc.accumulate(collector.extract(&value));
    }

    let result = acc.finish();
    assert!(result.contains(3));
    assert!(!result.contains(5));
    assert_eq!(result.count(), 4);
    assert_eq!(result.item_count(), 5);
    assert_eq!(result.count_in(2..5), 3);
    assert!(result.any_in(7..8));

    let runs = result.runs();
    assert_eq!(runs.runs().len(), 2);
    assert_eq!(runs.runs()[0].start(), 2);
    assert_eq!(runs.runs()[0].end(), 4);
    assert_eq!(runs.runs()[1].start(), 7);
    assert_eq!(runs.runs()[1].item_count(), 2);
}

#[test]
fn test_indexed_presence_complement_runs() {
    let collector = indexed_presence(|value: &i64| *value);
    let mut acc = collector.create_accumulator();

    for value in [0, 2, 5] {
        acc.accumulate(collector.extract(&value));
    }

    let result = acc.finish();
    let complement = result.complement_runs(0..7);
    assert_eq!(complement.runs().len(), 3);
    assert_eq!(complement.runs()[0].start(), 1);
    assert_eq!(complement.runs()[0].end(), 1);
    assert_eq!(complement.runs()[1].start(), 3);
    assert_eq!(complement.runs()[1].end(), 4);
    assert_eq!(complement.runs()[2].start(), 6);
    assert_eq!(complement.runs()[2].end(), 6);
}

#[test]
fn indexed_presence_gaps_match_explicit_complement() {
    let collector = indexed_presence(|v: &i64| *v);
    let runs = consecutive_runs(|v: &i64| *v);
    for mask in 0..128 {
        let mut acc = collector.create_accumulator();
        for i in 0..7 {
            if mask & (1 << i) != 0 {
                acc.accumulate(i - 3);
                acc.accumulate(i - 3);
            }
        }
        let present = acc.finish();
        for start in -4..=4 {
            for end in -4..=4 {
                let mut missing = runs.create_accumulator();
                for i in start..end {
                    if !present.contains(i) {
                        missing.accumulate(i);
                    }
                }
                assert_eq!(present.complement_runs(start..end), missing.finish());
                assert_eq!(present.any_in(start..end), present.count_in(start..end) > 0);
            }
        }
    }
}

#[cfg(target_pointer_width = "64")]
#[test]
fn sparse_complement_spans_integer_extremes() {
    let mut acc = indexed_presence(|v: &i64| *v).create_accumulator();
    for i in [i64::MIN, 0, i64::MAX - 1, i64::MAX] {
        acc.accumulate(i);
    }
    let gaps = acc.finish().complement_runs(i64::MIN..i64::MAX);
    assert_eq!(gaps.item_count(), usize::MAX - 3);
    assert_eq!(gaps.len(), 2);
    assert_eq!(gaps.runs()[0].start(), i64::MIN + 1);
    assert_eq!(gaps.runs()[1].end(), i64::MAX - 2);
}

#[test]
fn test_indexed_presence_retract_and_reset() {
    let collector = indexed_presence(|value: &i64| *value);
    let mut acc = collector.create_accumulator();

    acc.accumulate(collector.extract(&-1));
    acc.accumulate(collector.extract(&-1));
    acc.accumulate(collector.extract(&0));
    acc.retract(collector.extract(&-1));

    let result = acc.finish();
    assert!(result.contains(-1));
    assert_eq!(result.item_count(), 2);

    acc.retract(collector.extract(&-1));
    assert!(!acc.finish().contains(-1));

    acc.reset();
    assert!(acc.finish().is_empty());
}

#[test]
fn test_consecutive_runs_negative_indexes() {
    let collector = consecutive_runs(|value: &i64| *value);
    let mut acc = collector.create_accumulator();

    for value in [-3, -2, -1, 1] {
        acc.accumulate(collector.extract(&value));
    }

    let result = acc.finish();
    assert_eq!(result.len(), 2);
    assert_eq!(result.runs()[0].start(), -3);
    assert_eq!(result.runs()[0].end(), -1);
    assert_eq!(result.runs()[1].start(), 1);
    assert_eq!(result.runs()[1].end(), 1);
}

#[test]
fn test_consecutive_runs_i64_max_boundary() {
    let collector = consecutive_runs(|value: &i64| *value);
    let mut acc = collector.create_accumulator();

    for value in [i64::MIN, i64::MAX - 1, i64::MAX] {
        acc.accumulate(collector.extract(&value));
    }

    let result = acc.finish();
    assert_eq!(result.len(), 2);
    assert_eq!(result.runs()[0].start(), i64::MIN);
    assert_eq!(result.runs()[0].end(), i64::MIN);
    assert_eq!(result.runs()[1].start(), i64::MAX - 1);
    assert_eq!(result.runs()[1].end(), i64::MAX);
}

#[test]
fn test_consecutive_runs_insert_retract_parity() {
    let collector = consecutive_runs(|value: &i64| *value);
    let mut acc = collector.create_accumulator();

    for value in [1, 2, 2, 3, 7] {
        acc.accumulate(collector.extract(&value));
    }

    acc.retract(collector.extract(&2));
    let result = acc.finish();
    assert_eq!(result.len(), 2);
    assert_eq!(result.runs()[0].item_count(), 3);
    assert_eq!(result.item_count(), 4);

    acc.retract(collector.extract(&2));
    let result = acc.finish();
    assert_eq!(result.len(), 3);
    assert_eq!(result.point_count(), 3);
    assert_eq!(result.item_count(), 3);
}
