use super::*;

fn ruin_of(positions: &[usize]) -> ListRuinMove<VrpSolution, i32> {
    ListRuinMove::<VrpSolution, i32>::new(
        0,
        positions,
        entity_count,
        list_len,
        list_get,
        list_remove,
        list_insert,
        "stops",
        0,
    )
}

/// Every insertion scores the same, so recreate takes the first legal
/// position: the removed head goes back where it was.
#[test]
fn recreate_that_restores_the_source_leaves_the_solution_unchanged() {
    let mut director = create_director(vec![1, 2, 3]);
    let mov = ruin_of(&[0]);

    let undo = mov.do_move(&mut director);

    assert_eq!(director.working_solution().routes[0].stops, vec![1, 2, 3]);
    assert!(mov.left_solution_unchanged(&undo));
    mov.undo_move(&mut director, undo);
    assert_eq!(director.working_solution().routes[0].stops, vec![1, 2, 3]);
}

#[test]
fn recreate_that_moves_an_element_changes_the_solution() {
    let mut director = create_director(vec![1, 2, 3]);
    let mov = ruin_of(&[1]);

    let undo = mov.do_move(&mut director);

    assert_eq!(director.working_solution().routes[0].stops, vec![2, 1, 3]);
    assert!(!mov.left_solution_unchanged(&undo));
    mov.undo_move(&mut director, undo);
    assert_eq!(director.working_solution().routes[0].stops, vec![1, 2, 3]);
}

/// Ascending neighbours score one each, and holding element 2 scores one
/// more, so recreate places element 2 first and element 1 in front of it.
fn ascending_with_two_first(solution: &VrpSolution) -> SoftScore {
    let stops = &solution.routes[0].stops;
    let ascending = stops.windows(2).filter(|pair| pair[0] < pair[1]).count();
    SoftScore::of((ascending + usize::from(stops.contains(&2))) as i64)
}

/// The later source position is re-inserted first and shifted back into
/// place by the earlier one; the list is still restored.
#[test]
fn restoring_elements_out_of_removal_order_leaves_the_solution_unchanged() {
    let mut director = create_director_with_score(vec![1, 2, 3], ascending_with_two_first);
    let mov = ruin_of(&[0, 1]);

    let undo = mov.do_move(&mut director);

    assert_eq!(undo.as_slice(), &[(0, 0, 1), (0, 0, 0)]);
    assert_eq!(director.working_solution().routes[0].stops, vec![1, 2, 3]);
    assert!(mov.left_solution_unchanged(&undo));
}

#[test]
fn failed_recreate_leaves_the_solution_unchanged() {
    fn three_blocked_by_one(solution: &VrpSolution, element: &i32) -> Option<usize> {
        (*element == 3 && solution.routes[0].stops.contains(&1)).then_some(usize::MAX)
    }
    let mut director = create_director(vec![1, 2, 3]);
    let mov = ruin_of(&[0, 2]).with_element_owner_fn(Some(three_blocked_by_one));

    let undo = mov.do_move(&mut director);

    assert!(undo.is_empty());
    assert!(mov.left_solution_unchanged(&undo));
}
