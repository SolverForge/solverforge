use super::*;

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
