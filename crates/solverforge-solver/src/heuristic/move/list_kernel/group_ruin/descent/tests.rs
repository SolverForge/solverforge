use super::*;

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
fn regional_stop_returns_the_last_gain_in_seed_storage() {
    let plan = plan(true);
    let mut steps: RuinUndo = (0..9).map(|i| (i / 5, 0, i)).collect();
    assert!(steps.spilled());
    let storage = steps.as_ptr();
    let mut probes = 0;
    with_final_rows(&mut steps, |rows| {
        regional::search(&plan, &[0, 1], &[5, 4], rows, |pair, rows, edit| {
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
