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

/// One point for every neighbouring pair in descending order, so recreate
/// rebuilds a route back to front.
fn descending(solution: &VrpSolution) -> SoftScore {
    let stops = &solution.routes[0].stops;
    SoftScore::of(stops.windows(2).filter(|pair| pair[0] > pair[1]).count() as i64)
}

#[test]
fn recreate_that_rebuilds_the_whole_route_backwards_only_reversed_it() {
    let mut director = create_director_with_score(vec![1, 2, 3], descending);
    let mov = ruin_of(&[0, 1, 2]);

    let undo = mov.do_move(&mut director);

    assert_eq!(director.working_solution().routes[0].stops, vec![3, 2, 1]);
    assert!(!mov.left_solution_unchanged(&undo));
    assert!(mov.left_lists_reversed(&undo, &director));
    mov.undo_move(&mut director, undo);
    assert_eq!(director.working_solution().routes[0].stops, vec![1, 2, 3]);
}

/// The one element the ruin kept lands in the mirror of its position.
#[test]
fn recreate_around_one_kept_element_can_reverse_the_route() {
    let mut director = create_director_with_score(vec![1, 2, 3], descending);
    let mov = ruin_of(&[0, 1]);

    let undo = mov.do_move(&mut director);

    assert_eq!(director.working_solution().routes[0].stops, vec![3, 2, 1]);
    assert!(mov.left_lists_reversed(&undo, &director));
}

/// Two kept elements keep their order, so the route cannot be reversed.
#[test]
fn recreate_around_two_kept_elements_does_not_reverse_the_route() {
    let mut director = create_director_with_score(vec![1, 2, 3, 4], descending);
    let mov = ruin_of(&[0, 1]);

    let undo = mov.do_move(&mut director);

    assert_ne!(
        director.working_solution().routes[0].stops,
        vec![4, 3, 2, 1]
    );
    assert!(!mov.left_lists_reversed(&undo, &director));
}

#[test]
fn recreate_that_moves_an_element_does_not_reverse_the_route() {
    let mut director = create_director(vec![1, 2, 3]);
    let mov = ruin_of(&[1]);

    let undo = mov.do_move(&mut director);

    assert_eq!(director.working_solution().routes[0].stops, vec![2, 1, 3]);
    assert!(!mov.left_lists_reversed(&undo, &director));
}
