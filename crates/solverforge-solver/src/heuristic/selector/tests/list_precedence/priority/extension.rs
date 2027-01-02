use super::*;

fn check_timing(d: &mut ScoreDirector<Plan, (ListPrecedenceMakespanConstraint<Plan>,)>) -> usize {
    let (span, earliest) = rebuilt_timing(d.working_solution()).unwrap();
    assert_eq!(d.calculate_score(), HardSoftScore::of(0, -(span as i64)));
    let timing = d.precedence_timing(0).unwrap();
    assert_eq!(timing.makespan, span as i64);
    assert_eq!(timing.earliest, earliest.as_slice());
    span
}

#[test]
fn first_shift_advances_both_tied_tails_when_no_swap_can() {
    use ListMoveUnion::{ListChange, ListSwap};

    // Shifting 0 past 1 and 2 releases both tails. Going one slot farther
    // adds 5 -> 0, closing 0 -> 6 -> 7 -> 5 only with the last fixed edge.
    for linked in [false, true] {
        let tasks = [3, 1, 4, 9, 5, 1, 1, 1]
            .into_iter()
            .enumerate()
            .map(|(i, duration)| Task {
                duration,
                next: match i {
                    0 => Some(6),
                    1 => Some(3),
                    2 => Some(4),
                    7 if linked => Some(5),
                    _ => None,
                },
            })
            .collect();
        let routes = vec![vec![0, 1, 2, 5], vec![3], vec![4], vec![6, 7]];
        let mut base = create_director(tasks, routes);
        let plan = base.working_solution_mut();
        plan.machines[0].tasks.rotate_left(1);
        assert_eq!(makespan(plan), (!linked).then_some(11));
        plan.machines[0].tasks.rotate_right(1);

        let mut d = scored(base);
        assert_eq!(check_timing(&mut d), 13);
        assert_eq!(&d.precedence_timing(0).unwrap().earliest[3..5], &[4, 8]);
        let moves = order(&d, true);
        let shift = |candidate: &ListMoveUnion<Plan, usize>, dest| {
            matches!(candidate, ListChange(m) if m.source_entity_index() == 0
                && m.source_position() == 0 && m.dest_position() == dest)
        };
        assert!(shift(&moves[0], 3));
        assert_eq!(
            moves.iter().filter(|m| shift(m, 4)).count(),
            usize::from(!linked)
        );
        for (i, candidate) in moves.iter().enumerate() {
            if !matches!(candidate, ListChange(_) | ListSwap(_)) {
                continue;
            }
            let undo = candidate.do_move(&mut d);
            let span = check_timing(&mut d);
            if i == 0 {
                assert_eq!(d.working_solution().machines[0].tasks, [1, 2, 0, 5]);
                assert_eq!(&d.precedence_timing(0).unwrap().earliest[3..5], &[1, 5]);
                assert_eq!(span, if linked { 11 } else { 10 });
            } else if shift(candidate, 4) {
                assert_eq!(d.working_solution().machines[0].tasks, [1, 2, 5, 0]);
                assert_eq!(span, 11);
            } else {
                assert!(span >= 13);
            }
            candidate.undo_move(&mut d, undo);
            assert_eq!(d.working_solution().machines[0].tasks, [0, 1, 2, 5]);
            assert_eq!(check_timing(&mut d), 13);
        }
    }
}
