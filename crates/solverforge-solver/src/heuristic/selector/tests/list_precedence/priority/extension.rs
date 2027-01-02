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

#[test]
fn late_first_task_crosses_the_noncritical_task_after_its_block() {
    // Task 2 waits for 3 until 10. The block 2 -> 1 feeds 4 and ends at 21,
    // while 0 has slack. Swapping 2 and 1 makes 0 critical at 16; moving 2
    // past both lets 0 run early and ends at 11. A long release through 5
    // makes that extra step useless, and a fixed edge 2 -> 0 forbids it.
    for (release, linked, expected, span) in [
        (0, false, [1, 0, 2], 11),
        (15, false, [1, 2, 0], 20),
        (0, true, [1, 2, 0], 16),
    ] {
        let tasks = [5, 2, 1, 10, 8, release]
            .into_iter()
            .enumerate()
            .map(|(i, duration)| Task {
                duration,
                next: match i {
                    1 => Some(4),
                    2 if linked => Some(0),
                    3 => Some(2),
                    5 => Some(0),
                    _ => None,
                },
            })
            .collect();
        let routes = vec![vec![2, 1, 0], vec![3], vec![4], vec![5]];
        let mut d = scored(create_director(tasks, routes));
        assert_eq!(check_timing(&mut d), 21);
        let ordinary = order(&d, false);
        let guided = order(&d, true);

        let undo = guided[0].do_move(&mut d);
        assert_eq!(d.working_solution().machines[0].tasks, expected);
        assert_eq!(check_timing(&mut d), span);
        guided[0].undo_move(&mut d, undo);
        assert_eq!(d.working_solution().machines[0].tasks, [2, 1, 0]);
        assert_eq!(check_timing(&mut d), 21);

        let crossings = guided
            .iter()
            .filter(|m| {
                matches!(m, ListMoveUnion::ListChange(c) if c.source_entity_index() == 0
                    && c.source_position() == 0 && c.dest_position() == 3)
            })
            .count();
        assert_eq!(crossings, usize::from(!linked));
        let mut baseline = move_debug_order(ordinary);
        let mut promoted = move_debug_order(guided);
        baseline.sort();
        promoted.sort();
        assert_eq!(baseline, promoted);
    }
}

#[test]
fn interior_task_leaves_its_block_when_no_other_relocation_helps() {
    use ListMoveUnion::{ListChange, ListSwap};

    // Three tasks wait for separate releases at 10, or feed separate tails
    // of 10. Only the remaining task can use the idle time outside the block.
    // A duration of 12 exceeds that idle time but still shortens the plan.
    // A fixed edge across the block forbids the same relocation.
    for (front, long, linked, before, after) in [
        (true, 5, false, 20, 15),
        (true, 12, false, 27, 17),
        (true, 5, true, 20, 20),
        (false, 5, false, 20, 15),
        (false, 12, false, 27, 17),
        (false, 5, true, 20, 20),
    ] {
        let (durations, next, source, dest, expected) = if front {
            (
                [2, 1, long, 2, 10, 10, 10],
                [
                    linked.then_some(2),
                    None,
                    None,
                    None,
                    Some(0),
                    Some(1),
                    Some(3),
                ],
                2,
                0,
                [2, 0, 1, 3],
            )
        } else {
            (
                [2, long, 1, 2, 10, 10, 10],
                [
                    Some(4),
                    linked.then_some(3),
                    Some(5),
                    Some(6),
                    None,
                    None,
                    None,
                ],
                1,
                4,
                [0, 2, 3, 1],
            )
        };
        let tasks = durations
            .into_iter()
            .zip(next)
            .map(|(duration, next)| Task { duration, next })
            .collect();
        let routes = vec![vec![0, 1, 2, 3], vec![4], vec![5], vec![6]];
        let mut d = scored(create_director(tasks, routes));
        assert_eq!(check_timing(&mut d), before);
        let ordinary = order(&d, false);
        let guided = order(&d, true);
        let target = |m: &ListMoveUnion<Plan, usize>| {
            matches!(m, ListChange(c) if c.source_entity_index() == 0
                && c.source_position() == source && c.dest_position() == dest)
        };
        assert_eq!(target(&guided[0]), !linked);
        assert_eq!(
            guided.iter().filter(|m| target(m)).count(),
            usize::from(!linked)
        );
        for candidate in &guided {
            if !matches!(candidate, ListChange(_) | ListSwap(_)) {
                continue;
            }
            let undo = candidate.do_move(&mut d);
            let span = check_timing(&mut d);
            if target(candidate) {
                assert_eq!(d.working_solution().machines[0].tasks, expected);
                assert_eq!(span, after);
            } else if matches!(candidate, ListChange(_)) {
                assert!(span >= before);
            }
            candidate.undo_move(&mut d, undo);
            assert_eq!(d.working_solution().machines[0].tasks, [0, 1, 2, 3]);
            assert_eq!(check_timing(&mut d), before);
        }
        let mut baseline = move_debug_order(ordinary);
        let mut promoted = move_debug_order(guided);
        if linked {
            assert_eq!(baseline, promoted);
        }
        baseline.sort();
        promoted.sort();
        assert_eq!(baseline, promoted);
    }
}

#[test]
fn interior_shift_must_beat_the_other_machine_on_the_rebuilt_schedule() {
    // The local shift estimate is always 19. At the front it misses the
    // independent release of 3; at the rear it misses the tail out of 0.
    // Swapping 4 and 5 saves three units regardless of that branch.
    for front in [true, false] {
        for (branch, shifted_span) in [(12, 19), (15, 21), (17, 23)] {
            let (durations, next, source, dest, shifted) = if front {
                (
                    [2, 1, 5, 2, 1, 3, 10, 10, branch],
                    [
                        None,
                        None,
                        None,
                        Some(4),
                        None,
                        None,
                        Some(0),
                        Some(1),
                        Some(3),
                    ],
                    2,
                    0,
                    [2, 0, 1, 3],
                )
            } else {
                (
                    [2, 5, 1, 2, 3, 1, 10, 10, branch],
                    [
                        Some(8),
                        None,
                        Some(7),
                        Some(6),
                        None,
                        Some(0),
                        None,
                        None,
                        None,
                    ],
                    1,
                    4,
                    [0, 2, 3, 1],
                )
            };
            let tasks = durations
                .into_iter()
                .zip(next)
                .map(|(duration, next)| Task { duration, next })
                .collect();
            let routes = vec![vec![0, 1, 2, 3], vec![4, 5], vec![6], vec![7], vec![8]];
            let mut d = scored(create_director(tasks, routes));
            assert_eq!(check_timing(&mut d), 24);
            let ordinary = order(&d, false);
            let guided = order(&d, true);
            let mut winner = 0;
            for (machine, from, to, span) in [(1, 0, 2, 21), (0, source, dest, shifted_span)] {
                let index = ordinary
                    .iter()
                    .position(|m| {
                        matches!(m, ListMoveUnion::ListChange(c)
                        if c.source_entity_index() == machine
                            && c.source_position() == from && c.dest_position() == to)
                    })
                    .unwrap();
                let candidate = &ordinary[index];
                let undo = candidate.do_move(&mut d);
                if machine == 0 {
                    assert_eq!(d.working_solution().machines[0].tasks, shifted);
                } else {
                    assert_eq!(d.working_solution().machines[1].tasks, [5, 4]);
                }
                assert_eq!(check_timing(&mut d), span);
                candidate.undo_move(&mut d, undo);
                assert_eq!(check_timing(&mut d), 24);
                if machine == 1 || span < 21 {
                    winner = index;
                }
            }
            let mut expected = move_debug_order(ordinary);
            expected[..=winner].rotate_right(1);
            assert_eq!(
                move_debug_order(guided),
                expected,
                "front={front}, branch={branch}"
            );
        }
    }
}

#[test]
fn guided_moves_on_random_plans_match_rebuilt_schedules_through_commits() {
    let size = 9;
    let mut promoted = 0;
    for seed in 0..24u64 {
        // A deterministic pseudo-random sequence (64-bit LCG).
        let mut state = seed;
        let mut below = |bound: usize| {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            ((state >> 33) as usize) % bound
        };
        let mut routes = vec![Vec::new(); 3];
        for node in 0..size {
            routes[below(3)].push(node);
        }
        // Zero durations and repeated lengths make tied critical paths common.
        let tasks = (0..size)
            .map(|node| Task {
                duration: [0, 1, 1, 2, 6][below(5)],
                next: (node + 1 < size && below(2) == 0).then(|| node + 1 + below(size - node - 1)),
            })
            .collect();
        let mut d = scored(create_director(tasks, routes));
        for _ in 0..3 {
            let before = check_timing(&mut d);
            let ordinary = order(&d, false);
            let guided = order(&d, true);
            for candidate in &guided {
                if matches!(candidate, ListMoveUnion::ListRuin(_)) {
                    continue;
                }
                let undo = candidate.do_move(&mut d);
                check_timing(&mut d);
                candidate.undo_move(&mut d, undo);
                assert_eq!(check_timing(&mut d), before);
            }
            let commit = guided
                .iter()
                .find(|m| !matches!(m, ListMoveUnion::ListRuin(_)));
            if let Some(commit) = commit {
                commit.do_move(&mut d);
                check_timing(&mut d);
            }
            let mut baseline = move_debug_order(ordinary);
            let mut reordered = move_debug_order(guided);
            promoted += usize::from(baseline != reordered);
            baseline.sort();
            reordered.sort();
            assert_eq!(baseline, reordered);
        }
    }
    assert!(promoted > 0);
}
