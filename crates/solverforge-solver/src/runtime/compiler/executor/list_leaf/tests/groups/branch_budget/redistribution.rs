//! Neither destination can take the pair until a singleton moves.
use super::*;

fn cost(route: &[usize]) -> i64 {
    let mut time = 0_i64;
    let mut waiting = 0;
    let mut load = 0;
    for &stop in route {
        load += [1, 2, 2, 2, 1][stop];
        let arrival = time + 1;
        let start = arrival.max([0, 0, 0, 4, 5][stop]);
        waiting += start - arrival;
        time = start + 1;
    }
    10 * i64::from(!route.is_empty()) + 100 * i64::from(load > 4) + waiting
}

fn oracle() -> [Vec<usize>; 3] {
    // Removing 2 and then the ordered pair recovers exactly one insertion
    // history for every legal placement, including nonadjacent pairs.
    let mut outcomes = Vec::new();
    for pair in 0..3 {
        let fixed = [vec![], vec![4], vec![3]];
        for first in 0..=fixed[pair].len() {
            for second in first + 1..=fixed[pair].len() + 1 {
                let mut rows = fixed.clone();
                rows[pair].insert(first, 0);
                rows[pair].insert(second, 1);
                for single in 0..3 {
                    for gap in 0..=rows[single].len() {
                        let mut placed = rows.clone();
                        placed[single].insert(gap, 2);
                        let total = placed.iter().map(|row| cost(row)).sum::<i64>();
                        if pair == 0 || single == 1 {
                            assert!(total >= 35, "one transfer improved: {placed:?}");
                        }
                        outcomes.push((total, placed));
                    }
                }
            }
        }
    }
    assert_eq!(outcomes.len(), 49);
    outcomes.sort_unstable();
    assert_eq!(outcomes[0].0, 21);
    assert!(outcomes[1].0 > outcomes[0].0);
    outcomes.remove(0).1
}

#[test]
fn grouped_chain_matches_exhaustive_window_oracle_after_later_trials() {
    let expected = oracle();
    assert_eq!(expected, [vec![], vec![0, 1, 4], vec![2, 3]]);
    assert_eq!(cost(&[2, 3]), 11); // one unit of waiting instead of three
    assert_eq!(cost(&[3, 2]), 13);
    let mut initial = initial_plan();
    initial.elements.truncate(5);
    initial.routes = vec![vec![0, 1], vec![2, 4], vec![3]];
    let scored = || {
        let penalty = IncrementalUniConstraint::new(
            ConstraintRef::new("", "dispatch, overload and waiting"),
            ImpactType::Penalty,
            source(
                (|p: &ListPlan| p.routes.as_slice()) as fn(&ListPlan) -> &[Vec<usize>],
                ChangeSource::Descriptor(0),
            ),
            |_: &ListPlan, _: &Vec<usize>| true,
            |row: &Vec<usize>| SoftScore::of(cost(row)),
            false,
        );
        ScoreDirector::new(initial.clone(), (penalty,))
    };
    let mut d = scored();
    let baseline = SoftScore::of(-35);
    assert_eq!(d.calculate_score(), baseline);
    let slot = native_slot()
        .with_element_group_fn(Some(first_pair_only))
        .with_element_owner_fn(Some(|_, &stop| match stop {
            3 => Some(2),
            4 => Some(1),
            _ => None,
        }));
    let selector = whole(Slot::from_static(slot, 0));
    let mut state = selector.selector.new_stream_state();
    let mut draw = |step, director: &_| {
        let mut cursor = selector.selector.open_cursor_with_stream_state(
            &mut state,
            &selector.providers,
            director,
            MoveStreamContext::new(step, 3, None).with_adaptive_defaults(true),
        );
        let m = cursor.next_owned_candidate(&initial).unwrap();
        assert_eq!(m.telemetry_label(), "runtime_list_chain");
        assert!(m.is_doable(director));
        m
    };
    // The sweep starts on the second member and on fixed stop 4. The
    // selector must recover the ordered pair and skip 4 to displace 2.
    let winner = draw(73, &d);
    let mut budget = RepairBudget::new(&|| false, None);
    let undo = winner.trial(&mut d, &mut budget);
    assert_eq!(budget.record.scores, 6);
    assert_eq!(d.working_solution().routes, expected);
    assert_eq!(d.calculate_score(), SoftScore::of(-21));
    winner.undo_trial(&mut d, undo, &mut budget.record.placements);
    let retained = budget.record.placements.take().unwrap();
    assert_eq!(d.working_solution().routes, initial.routes);
    assert_eq!(d.calculate_score(), baseline);

    let later = draw(5, &d);
    let undo = later.trial(&mut d, &mut budget);
    assert!(d.calculate_score() < baseline);
    later.undo_trial(&mut d, undo, &mut budget.record.placements);
    assert_ne!(budget.record.placements.as_ref().unwrap(), &retained);
    assert_eq!(d.working_solution().routes, initial.routes);
    assert_eq!(d.calculate_score(), baseline);
    let mut replica = scored();
    for target in [&mut d, &mut replica] {
        assert_eq!(target.calculate_score(), baseline);
        winner.replay(&retained, target);
        assert_eq!(target.working_solution().routes, expected);
        assert_eq!(target.calculate_score(), SoftScore::of(-21));
    }
}
