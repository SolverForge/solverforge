use super::*;

#[test]
fn contributor_reads_are_separate_from_trial_and_undo() {
    use crate::api::constraint_set::ConstraintSet;
    use std::sync::atomic::{AtomicUsize, Ordering};
    static READS: AtomicUsize = AtomicUsize::new(0);
    let counted = || {
        IncrementalUniConstraint::new(
            ConstraintRef::new("", "Odd"),
            ImpactType::Penalty,
            source(
                (|s: &TestSolution| s.values.as_slice()) as fn(&TestSolution) -> &[Option<i32>],
                ChangeSource::Descriptor(0),
            ),
            |_: &TestSolution, v: &Option<i32>| {
                READS.fetch_add(1, Ordering::Relaxed);
                v.is_some_and(|n| n % 2 != 0)
            },
            |_: &Option<i32>| SoftScore::of(1),
            false,
        )
    };
    let reads = || READS.swap(0, Ordering::Relaxed);
    let mut director = ScoreDirector::new(
        TestSolution {
            values: (0..64).map(Some).collect(),
            score: None,
        },
        (counted(),),
    );
    assert_eq!(director.calculate_score(), SoftScore::of(-32));
    assert_eq!(reads(), 64);
    let mut rows = Vec::new();
    let constraints = (counted(),);
    assert_eq!(
        constraints.append_penalized_rows_all(
            director.working_solution(),
            0,
            None,
            Some(&[0]),
            &mut rows
        ),
        0
    );
    assert_eq!(reads(), 0);
    for value in [Some(2), Some(1)] {
        director.before_variable_changed(0, 1);
        assert_eq!(reads(), 1);
        director.working_solution_mut().values[1] = value;
        director.after_variable_changed(0, 1);
        assert_eq!(reads(), 1);
        let _ = director.calculate_score();
        assert_eq!(reads(), 0);
        director.penalized_rows(0, Some(&[1]), &mut rows);
        assert_eq!(reads(), 1);
        assert_eq!(rows.len(), usize::from(value == Some(1)));
        director.penalized_rows(0, None, &mut rows);
        assert_eq!(reads(), 64);
        let explanation = constraints.0.get_matches(director.working_solution());
        assert_eq!(reads(), 64);
        assert_eq!(rows.len(), explanation.len());
        let expected: Vec<_> = (0..64)
            .filter(|&i| i % 2 == 1 && (i != 1 || value == Some(1)))
            .collect();
        assert_eq!(rows, expected);
    }
}

#[test]
fn penalty_moves_between_entities_and_last_retraction_removes_hot_key() {
    let solution = TestSolution {
        values: vec![None, Some(1)],
        score: None,
    };
    let mut director = ScoreDirector::new(
        solution,
        (
            (),
            (make_unassigned_constraint(), make_unassigned_constraint()),
        ),
    );
    director.calculate_score();
    fn check(director: &impl Director<TestSolution>) {
        let mut rows = vec![99];
        director.penalized_rows(1, None, &mut rows);
        assert!(rows.is_empty());
        director.penalized_rows(0, None, &mut rows);
        let expected: Vec<_> = director
            .working_solution()
            .values
            .iter()
            .enumerate()
            .filter_map(|(i, v)| v.is_none().then_some(i))
            .collect();
        assert_eq!(rows, expected);
    }
    check(&director);
    for (row, value) in [(0, Some(1)), (1, None), (1, Some(1)), (0, None)] {
        director.before_variable_changed(0, row);
        director.working_solution_mut().values[row] = value;
        director.after_variable_changed(0, row);
        check(&director);
    }
}
#[test]
fn disabled_terminals_skip_rows_in_nested_slot_order() {
    use crate::api::constraint_set::ConstraintSet;
    let solution = TestSolution {
        values: vec![None, Some(1)],
        score: None,
    };
    let constraints = (
        make_unassigned_constraint(),
        ((), make_unassigned_constraint()),
    );
    for (slots, expected) in [([0, 0], 0), ([0, 1], 2), ([2, 0], 2), ([1, 1], 4)] {
        let mut rows = Vec::new();
        assert_eq!(
            constraints.append_penalized_rows_all(&solution, 0, None, Some(&slots), &mut rows),
            expected
        );
        assert_eq!(rows, vec![0; expected / 2]);
    }
}
