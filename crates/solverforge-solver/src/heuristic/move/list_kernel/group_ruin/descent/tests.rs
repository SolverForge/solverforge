use super::*;

#[test]
fn cross_gaps_keep_target_order_and_reverse_only_after_each_sweep() {
    let targets = [(5, 2), (1, 0), (3, 1)];
    let limited = schedule::CrossGaps::new(&targets, 2, 6, 11, true);
    assert!(limited.eq([
        (5, 0, false),
        (1, 0, false),
        (3, 0, false),
        (5, 0, true),
        (1, 0, true),
        (3, 0, true),
        (5, 2, false),
        (3, 1, false),
        (5, 2, true),
        (3, 1, true),
        (5, 1, false),
        (5, 1, true),
    ]));
    let exact = schedule::CrossGaps::new(&targets, 2, 6, 6, false);
    assert!(exact.eq([
        (5, 0, false),
        (1, 0, false),
        (3, 0, false),
        (5, 1, false),
        (3, 1, false),
        (5, 2, false),
    ]));
}

#[test]
fn gain_reopens_only_affected_boundaries_and_resets_partners() {
    let rows: RuinUndo = [(2, 0, 0), (1, 1, 1), (1, 0, 2), (3, 0, 3)]
        .into_iter()
        .collect();
    let mut order = schedule::Boundaries::new(rows.len());
    assert_eq!(order.next(&rows, true, false), Some((2, 3)));
    assert_eq!(order.next(&rows, true, false), Some((1, 2)));
    assert_eq!(order.next(&rows, true, false), Some((0, 1)));
    schedule::revisit(&mut order.pending, &rows, 2, 3);
    assert_eq!(order.next(&rows, true, true), Some((0, 3)));
    assert_eq!(order.next(&rows, true, false), Some((3, 2)));
    assert_eq!(order.next(&rows, true, false), None);
}

fn plan(regional: bool) -> GroupRuinPlan {
    GroupRuinPlan {
        removed: (0..9).map(|i| (i / 5, i % 5)).collect(),
        unit_ends: (1..=9).collect(),
        bounds: Default::default(),
        regional,
        eliminate: false,
        widen: true,
        chain: false,
        skip_empty_destinations: false,
    }
}

#[test]
fn trial_units_preserve_regret_order_and_project_the_exact_replay_gaps() {
    let mut steps: RuinUndo = [(1, 0, 3), (1, 1, 4), (0, 0, 2), (1, 0, 0), (1, 2, 1)]
        .into_iter()
        .collect();
    with_final_rows(&mut steps, |rows| {
        assert_eq!(rows[0], (1, 1, 3));
        assert_eq!(rows[1], (1, 3, 4));
        assert!((0..rows.len())
            .map(|i| insertion_gap(rows, i))
            .eq([0, 1, 0, 0, 2]));
    });
}

#[test]
fn spilled_edits_use_the_seed_storage_in_both_coordinate_orders() {
    let mut plan = plan(false);
    // Inserting every stop at the front makes final and replay positions differ.
    let mut steps: RuinUndo = (0..9).map(|i| (i / 5, 0, i)).collect();
    assert!(steps.spilled());
    let storage = steps.as_ptr();
    with_final_rows(&mut steps, |rows| {
        let check = |rows: &RuinUndo| {
            assert_eq!(rows.as_ptr(), storage);
            for i in 0..rows.len() {
                assert_eq!(insertion_gap(rows, i), 0);
                assert_eq!(rows[i], (i / 5, if i < 5 { 4 - i } else { 8 - i }, i));
            }
        };
        check(rows);
        for edit in [
            Edit::Exchange(0, 7),
            Edit::SwapRuns(&[2, 1, 0], &[6, 5]),
            Edit::SwapRuns(&[4, 3], &[1, 0]),
            Edit::Reverse(&[4, 3, 2, 1, 0]),
            Edit::Transfer(&[4, 3, 2], (0, 0), (0, 1), true),
            Edit::Transfer(&[7, 6, 5], (1, 1), (0, 2), true),
            Edit::Transfer(&[1], (0, 3), (0, 0), false),
        ] {
            assert_eq!(
                edit.probe(rows, &plan, |rows| {
                    edit.apply(rows, false);
                    assert_eq!(rows.as_ptr(), storage);
                    lower(rows);
                    assert!(rows
                        .iter()
                        .enumerate()
                        .any(|(i, &gap)| gap != (i / 5, 0, i)));
                    lift(rows);
                    edit.apply(rows, true);
                    Some(false)
                }),
                Some(false)
            );
            check(rows);
        }
        plan.unit_ends.remove(0);
        assert_eq!(
            Edit::Exchange(0, 7).probe(rows, &plan, |_| panic!("split unit")),
            Some(false)
        );
        check(rows);
    });
    assert_eq!(steps.as_ptr(), storage);
    assert!(steps.iter().copied().eq((0..9).map(|i| (i / 5, 0, i))));
}

#[test]
fn regional_adjacent_exchanges_spend_one_trial_in_either_insertion_order() {
    for order in [[0, 1], [1, 0]] {
        let mut plan = plan(true);
        plan.unit_ends.truncate(2);
        plan.removed.truncate(2);
        let mut rows: RuinUndo = order.into_iter().map(|pos| (0, pos, pos)).collect();
        let mut probes = 0;
        regional::search(&plan, &[0], &mut [2], &mut rows, |_, rows, edit| {
            edit.apply(rows, false);
            assert!(rows.iter().all(|&(_, pos, id)| pos == 1 - id));
            edit.apply(rows, true);
            probes += 1;
            Some(false)
        });
        assert_eq!(probes, 1);
        assert!(rows.iter().all(|&(_, pos, id)| pos == id));
    }
}

#[test]
fn regional_stop_returns_the_last_gain_in_seed_storage() {
    let plan = plan(true);
    let mut steps: RuinUndo = (0..9).map(|i| (i / 5, 0, i)).collect();
    assert!(steps.spilled());
    let storage = steps.as_ptr();
    let mut probes = 0;
    with_final_rows(&mut steps, |rows| {
        regional::search(&plan, &[0, 1], &mut [5, 4], rows, |pair, rows, edit| {
            assert_eq!(pair, [0, 0]);
            assert_eq!(rows.as_ptr(), storage);
            probes += 1;
            if probes == 1 {
                // The first trial moves the last member one place left.
                edit.apply(rows, false);
                Some(true)
            } else {
                None
            }
        });
    });
    assert_eq!(probes, 2);
    assert_eq!(steps.as_ptr(), storage);
    for (i, &step) in steps.iter().enumerate() {
        assert_eq!(step, (i / 5, usize::from(i == 1), i));
    }
}
