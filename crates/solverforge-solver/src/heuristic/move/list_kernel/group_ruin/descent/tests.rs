use super::*;

#[test]
fn spilled_edits_restore_both_coordinate_orders_on_rejection_and_interruption() {
    let mut plan = GroupRuinPlan {
        removed: (0..9).map(|i| (i / 5, i % 5)).collect(),
        unit_ends: (1..=9).collect(),
        bounds: Default::default(),
        regional: false,
        eliminate: false,
        widen: true,
        chain: false,
        skip_empty_destinations: false,
    };
    // Inserting every stop at the front makes final and replay positions differ.
    let mut steps: RuinUndo = (0..9).map(|i| (i / 5, 0, i)).collect();
    let mut rows = final_rows(&steps);
    assert!(rows.spilled());
    let storage = (steps.as_ptr(), rows.as_ptr());
    let check = |steps: &RuinUndo, rows: &RuinUndo| {
        assert_eq!((steps.as_ptr(), rows.as_ptr()), storage);
        for i in 0..9 {
            assert_eq!(steps[i], (i / 5, 0, i));
            assert_eq!(rows[i], (i / 5, if i < 5 { 4 - i } else { 8 - i }, i));
        }
    };
    for edit in [
        Edit::Exchange(0, 7),
        Edit::SwapRuns(&[2, 1, 0], &[6, 5]),
        Edit::SwapRuns(&[4, 3], &[1, 0]),
        Edit::Reverse(&[4, 3, 2, 1, 0]),
        Edit::Transfer(&[4, 3, 2], (0, 0), (0, 1), true),
        Edit::Transfer(&[7, 6, 5], (1, 1), (0, 2), true),
        Edit::Transfer(&[1], (0, 3), (0, 0), false),
    ] {
        for outcome in [Some(false), None] {
            let mut scored = false;
            assert_eq!(
                edit.probe(&mut rows, &mut steps, &plan, |current, candidate| {
                    assert_eq!((current.as_ptr(), candidate.as_ptr()), storage);
                    assert_ne!(current, candidate);
                    scored = true;
                    outcome
                }),
                outcome
            );
            assert!(scored);
            check(&steps, &rows);
        }
    }
    plan.unit_ends.remove(0);
    assert_eq!(
        Edit::Exchange(0, 7).probe(&mut rows, &mut steps, &plan, |_, _| panic!("split unit")),
        Some(false)
    );
    check(&steps, &rows);
}
