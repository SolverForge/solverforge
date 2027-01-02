use super::*;
use crate::heuristic::selector::list_kernel::{
    critical_analysis_from_graph, NativePrecedenceEmitter, PrecedenceCursor,
};
use crate::heuristic::selector::precedence_route::build_precedence_route_graph;
use solverforge_scoring::{Director, ListPrecedenceMakespanConstraint};

mod compiled_shift;
mod rank_pruning;

fn scored(
    d: ScoreDirector<Plan, ()>,
) -> ScoreDirector<Plan, (ListPrecedenceMakespanConstraint<Plan>,)> {
    let constraint = ListPrecedenceMakespanConstraint::new(
        solverforge_core::ConstraintRef::new("", "timing"),
        0,
        element_count,
        |p, i| duration(p, &i),
        |p, i, out| successors(p, &i, out),
        entity_count,
        list_len,
        list_get,
    );
    ScoreDirector::with_descriptor(
        d.into_working_solution(),
        (constraint,),
        descriptor(),
        |p, _| entity_count(p),
    )
}

fn order(director: &impl Director<Plan>, guided: bool) -> Vec<ListMoveUnion<Plan, usize>> {
    let s = selector();
    let mut cursor = s.open_cursor_with_context(
        director,
        MoveStreamContext::default().with_adaptive_defaults(guided),
    );
    let mut moves = Vec::new();
    while let Some(id) = cursor.next_candidate(director.working_solution()) {
        moves.push(cursor.take_candidate(id));
    }
    moves
}
#[test]
fn remaining_path_promotes_the_only_improving_adjacent_change() {
    let director = create_director(
        vec![
            Task {
                duration: 1,
                next: Some(2),
            },
            Task {
                duration: 1,
                next: None,
            },
            Task {
                duration: 1,
                next: Some(3),
            },
            Task {
                duration: 10,
                next: None,
            },
        ],
        vec![vec![0, 1, 2], vec![3]],
    );
    use crate::heuristic::selector::precedence_route::CYCLE_DFS_VISITS;

    let mut d = scored(director);
    assert_eq!(d.calculate_score(), HardSoftScore::of(0, -13));
    let ordinary = order(&d, false);
    let s = selector();
    let mut cursor = s.open_cursor_with_context(
        &d,
        MoveStreamContext::default().with_adaptive_defaults(true),
    );
    CYCLE_DFS_VISITS.set(0);
    let first = cursor.next_owned_candidate(d.working_solution()).unwrap();
    assert!(CYCLE_DFS_VISITS.replace(0) > 0);
    assert!(matches!(&first, ListMoveUnion::ListChange(m)
        if m.source_position() == 1 && m.dest_position() == 3));
    let mut guided = vec![first];
    guided.extend(std::iter::from_fn(|| {
        cursor.next_owned_candidate(d.working_solution())
    }));

    // Compare the first changes, excluding multi-block ruins. Only the
    // second exchange advances the ten-unit tail through task 2.
    let baseline = ordinary
        .iter()
        .find(|m| matches!(m, ListMoveUnion::ListChange(_)))
        .unwrap();
    for (candidate, route, span) in [(baseline, [1, 0, 2], 13), (&guided[0], [0, 2, 1], 12)] {
        let undo = candidate.do_move(&mut d);
        assert_eq!(d.working_solution().machines[0].tasks, route);
        assert_eq!(makespan(d.working_solution()), Some(span));
        assert_eq!(d.calculate_score(), HardSoftScore::of(0, -(span as i64)));
        candidate.undo_move(&mut d, undo);
        assert_eq!(d.working_solution().machines[0].tasks, [0, 1, 2]);
        assert_eq!(makespan(d.working_solution()), Some(13));
        assert_eq!(d.calculate_score(), HardSoftScore::of(0, -13));
    }
    let mut original = move_debug_order(ordinary);
    let mut reordered = move_debug_order(guided);
    assert_ne!(original[0], reordered[0]);
    original.sort();
    reordered.sort();
    assert_eq!(original, reordered);
}
// Independent topological schedule over fixed and current machine edges.
pub(super) fn makespan(p: &Plan) -> Option<usize> {
    let mut end = vec![None; p.tasks.len()];
    for _ in 0..end.len() {
        let (row, finish) = p
            .tasks
            .iter()
            .enumerate()
            .filter(|(i, _)| end[*i].is_none())
            .find_map(|(i, t)| {
                let fixed = p
                    .tasks
                    .iter()
                    .enumerate()
                    .filter_map(|(j, u)| (u.next == Some(i)).then_some(j));
                let machine = p
                    .machines
                    .iter()
                    .flat_map(|m| m.tasks.windows(2))
                    .filter_map(|w| (w[1] == i).then_some(w[0]));
                let start = fixed
                    .chain(machine)
                    .try_fold(0usize, |s, j| Some(s.max(end[j]?)))?;
                Some((i, start + t.duration))
            })?;
        end[row] = Some(finish);
    }
    end.into_iter().flatten().max()
}
#[test]
fn two_equal_critical_paths_remain_visible() {
    for other in [12, 13] {
        let tasks = [1, 1, 1, 10, 0, other]
            .into_iter()
            .enumerate()
            .map(|(i, duration)| Task {
                duration,
                next: match i {
                    0 => Some(2),
                    2 => Some(3),
                    _ => None,
                },
            })
            .collect();
        let routes = vec![vec![0, 1, 2], vec![3], vec![4, 5]];
        let mut d = scored(create_director(tasks, routes));
        assert_eq!(d.calculate_score(), HardSoftScore::of(0, -13));
        let moves = order(&d, true);
        let includes_zero = |moves: &[ListMoveUnion<Plan, usize>]| {
            moves.iter().any(|m|matches!(m,ListMoveUnion::ListChange(c) if c.source_entity_index()==2 && c.source_position()==0 && c.dest_position()==2))
        };
        assert_eq!(includes_zero(&moves), other == 13);
        let undo = moves[0].do_move(&mut d);
        assert_eq!(d.working_solution().machines[0].tasks, [0, 2, 1]);
        let span = makespan(d.working_solution()).unwrap();
        assert_eq!(span, other);
        assert_eq!(d.calculate_score(), HardSoftScore::of(0, -(span as i64)));
        assert!(includes_zero(&order(&d, true)));
        moves[0].undo_move(&mut d, undo);
        assert_eq!(d.working_solution().machines[0].tasks, [0, 1, 2]);
        let span = makespan(d.working_solution()).unwrap();
        assert_eq!(span, 13);
        assert_eq!(d.calculate_score(), HardSoftScore::of(0, -(span as i64)));
    }
}

#[test]
fn noncritical_path_becomes_critical() {
    check_critical_swaps(12);
}

#[test]
fn zero_duration_boundary() {
    check_critical_swaps(13);
}

fn check_critical_swaps(other: usize) {
    // The first chain shortens from 13 to 12. On the second chain the
    // zero-duration task can pass 6 but cannot pass its fixed predecessor 4.
    let tasks = [1, 1, 1, 10, 3, 0, other - 3, 2, 5]
        .into_iter()
        .enumerate()
        .map(|(i, duration)| Task {
            duration,
            next: match i {
                0 => Some(2),
                2 => Some(3),
                4 => Some(5),
                _ => None,
            },
        })
        .collect();
    let routes = vec![vec![0, 1, 2], vec![3], vec![4, 5, 6], vec![7, 8]];
    let mut d = scored(create_director(tasks, routes));
    let check = |d: &mut ScoreDirector<Plan, (ListPrecedenceMakespanConstraint<Plan>,)>,
                 span: usize,
                 zero_start: i64| {
        assert_eq!(makespan(d.working_solution()), Some(span));
        assert_eq!(d.calculate_score(), HardSoftScore::of(0, -(span as i64)));
        let timing = d.precedence_timing(0).unwrap();
        assert_eq!(timing.makespan, span as i64);
        assert_eq!(&timing.earliest[4..], &[0, zero_start, 3, 0, 2]);
        assert_eq!(d.working_solution().machines[3].tasks, [7, 8]);
    };
    let second_chain_swaps = |moves: &[ListMoveUnion<Plan, usize>]| {
        moves
            .iter()
            .filter_map(|m| match m {
                ListMoveUnion::ListSwap(s) if s.first_entity_index() == 2 => {
                    Some((s.first_position(), s.second_position()))
                }
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    check(&mut d, 13, 3);
    let before = order(&d, true);
    let expected = if other == 13 { vec![(1, 2)] } else { vec![] };
    assert_eq!(second_chain_swaps(&before), expected);
    let shorten = before
        .iter()
        .find(|m| {
            matches!(m, ListMoveUnion::ListSwap(s) if s.first_entity_index() == 0
                && s.first_position() == 1 && s.second_position() == 2)
        })
        .unwrap();
    let undo = shorten.do_move(&mut d);
    assert_eq!(d.working_solution().machines[0].tasks, [0, 2, 1]);
    check(&mut d, other, 3);
    let after = order(&d, true);
    assert_eq!(second_chain_swaps(&after), [(1, 2)]);
    let swap = after
        .iter()
        .find(|m| matches!(m, ListMoveUnion::ListSwap(s) if s.first_entity_index() == 2))
        .unwrap();
    let inner = swap.do_move(&mut d);
    assert_eq!(d.working_solution().machines[2].tasks, [4, 6, 5]);
    check(&mut d, other, other as i64);
    swap.undo_move(&mut d, inner);
    assert_eq!(d.working_solution().machines[2].tasks, [4, 5, 6]);
    check(&mut d, other, 3);
    shorten.undo_move(&mut d, undo);
    assert_eq!(d.working_solution().machines[0].tasks, [0, 1, 2]);
    check(&mut d, 13, 3);
    assert_eq!(second_chain_swaps(&order(&d, true)), expected);
}

#[test]
fn cycle_rejected_before_commit() {
    let d = create_director(
        vec![
            Task {
                duration: 0,
                next: Some(1),
            },
            Task {
                duration: 2,
                next: None,
            },
        ],
        vec![vec![0, 1]],
    );
    let moves = order(&d, true);
    assert_eq!(moves.len(), 1);
    assert!(matches!(moves[0], ListMoveUnion::ListRuin(_)));
}

#[test]
fn endpoint_waiting_for_a_fixed_predecessor_moves_inside_the_block() {
    // Moving task 3 to the front would violate 0 -> 3. Swapping it with
    // task 2 alone leaves task 1 on the path to the long final operation.
    let tasks = [5, 2, 2, 1, 10]
        .into_iter()
        .enumerate()
        .map(|(i, duration)| Task {
            duration,
            next: match i {
                0 => Some(3),
                3 => Some(4),
                _ => None,
            },
        })
        .collect();
    let mut d = create_director(tasks, vec![vec![0, 1, 2, 3], vec![4]]);
    let ordinary = order(&d, false);
    let guided = order(&d, true);
    assert_eq!(makespan(d.working_solution()), Some(20));
    let undo = guided[0].do_move(&mut d);
    assert_eq!(d.working_solution().machines[0].tasks, [0, 3, 1, 2]);
    assert_eq!(makespan(d.working_solution()), Some(16));
    guided[0].undo_move(&mut d, undo);
    assert_eq!(makespan(d.working_solution()), Some(20));
    let mut baseline = move_debug_order(ordinary);
    let mut promoted = move_debug_order(guided);
    baseline.sort();
    promoted.sort();
    assert_eq!(baseline, promoted);
}

#[test]
fn first_shift_advances_both_tied_tails_when_no_swap_can() {
    use ListMoveUnion::{ListChange, ListSwap};
    let tasks = [3, 1, 4, 9, 5]
        .into_iter()
        .zip([None, Some(3), Some(4), None, None])
        .map(|(duration, next)| Task { duration, next })
        .collect();
    let routes = vec![vec![0, 1, 2], vec![3], vec![4]];
    let mut d = scored(create_director(tasks, routes));
    assert_eq!(d.calculate_score(), HardSoftScore::of(0, -13));
    let moves = order(&d, true);
    assert!(matches!(&moves[0], ListChange(m)
        if m.source_position() == 0 && m.dest_position() == 3));
    for (i, candidate) in moves.iter().enumerate() {
        if !matches!(candidate, ListChange(_) | ListSwap(_)) {
            continue;
        }
        let undo = candidate.do_move(&mut d);
        let span = makespan(d.working_solution()).unwrap();
        assert_eq!(span < 13, i == 0);
        assert_eq!(d.calculate_score(), HardSoftScore::of(0, -(span as i64)));
        candidate.undo_move(&mut d, undo);
        assert_eq!(d.calculate_score(), HardSoftScore::of(0, -13));
    }
}

#[test]
fn shared_prefix_outranks_a_larger_gain_on_only_one_branch() {
    // Both paths start with 0 -> 1 -> 2. Advancing 4 past 3 shortens
    // one branch by seven but leaves the path through 6 untouched.
    let tasks = [2, 1, 1, 7, 1, 10, 18]
        .into_iter()
        .enumerate()
        .map(|(i, duration)| Task {
            duration,
            next: match i {
                1 => Some(2),
                2 => Some(6),
                4 => Some(5),
                _ => None,
            },
        })
        .collect();
    let mut d = create_director(tasks, vec![vec![0, 1], vec![2, 3, 4], vec![5], vec![6]]);
    let ordinary = order(&d, false);
    let guided = order(&d, true);
    assert_eq!(makespan(d.working_solution()), Some(22));
    let undo = guided[0].do_move(&mut d);
    assert_eq!(makespan(d.working_solution()), Some(20));
    assert_eq!(d.working_solution().machines[0].tasks, [1, 0]);
    guided[0].undo_move(&mut d, undo);
    assert_eq!(makespan(d.working_solution()), Some(22));
    let mut baseline = move_debug_order(ordinary);
    let mut promoted = move_debug_order(guided);
    baseline.sort();
    promoted.sort();
    assert_eq!(baseline, promoted);
}

#[test]
fn endpoint_can_cross_idle_time_without_delaying_the_next_release() {
    // Task 1 waits for 4. Inserting task 2 before 0 uses that idle time;
    // an outgoing edge from 0 to a long tail can instead forbid the delay
    // from paying off, even though the same insertion remains legal.
    for (tail, expected, span) in [(0, [2, 0, 1], 11), (15, [0, 2, 1], 20)] {
        let tasks = [5, 2, 1, 10, 8, tail]
            .into_iter()
            .enumerate()
            .map(|(i, duration)| Task {
                duration,
                next: match i {
                    0 => Some(5),
                    2 => Some(3),
                    4 => Some(1),
                    _ => None,
                },
            })
            .collect();
        let mut d = create_director(tasks, vec![vec![0, 1, 2], vec![3], vec![4], vec![5]]);
        let ordinary = order(&d, false);
        let guided = order(&d, true);
        assert_eq!(makespan(d.working_solution()), Some(21));
        let undo = guided[0].do_move(&mut d);
        assert_eq!(d.working_solution().machines[0].tasks, expected);
        assert_eq!(makespan(d.working_solution()), Some(span));
        guided[0].undo_move(&mut d, undo);
        assert_eq!(makespan(d.working_solution()), Some(21));
        let mut baseline = move_debug_order(ordinary);
        let mut promoted = move_debug_order(guided);
        baseline.sort();
        promoted.sort();
        assert_eq!(baseline, promoted);
    }
}

#[test]
fn interrupted_precedence_open_retries_the_entire_seeded_order() {
    struct Stop {
        polls: usize,
        at: usize,
    }
    impl crate::stats::choice::Observe for Stop {
        fn stopped(&mut self) -> bool {
            self.polls += 1;
            assert!(self.polls <= self.at, "continued after cancellation");
            self.polls == self.at
        }
    }
    let d = create_director(
        [5, 2, 2, 1, 10, 0, 20]
            .into_iter()
            .enumerate()
            .map(|(i, duration)| Task {
                duration,
                next: match i {
                    0 => Some(3),
                    3 => Some(4),
                    _ => None,
                },
            })
            .collect(),
        vec![vec![0, 1, 2, 3], vec![4], vec![5, 6]],
    );
    let mut d = scored(d);
    d.calculate_score();
    let p = d.working_solution();
    let timing = |descriptor| Some(d.precedence_timing(descriptor).unwrap());
    for guided in [false, true] {
        let open = || {
            observed_cursor(
                p,
                MoveStreamContext::new(0, 0, Some(8)).with_adaptive_defaults(guided),
            )
        };
        let mut baseline = open();
        let mut count = Stop {
            polls: 0,
            at: usize::MAX,
        };
        let first = baseline.pull_with_timing(&mut count, timing).unwrap();
        assert!(count.polls > p.tasks.len());
        let mut expected = vec![first];
        expected.extend(std::iter::from_fn(|| baseline.next_owned_candidate(p)));
        let expected = move_debug_order(expected);
        for at in 1..=count.polls {
            let mut cursor = open();
            let mut stop = Stop { polls: 0, at };
            assert!(cursor.pull_with_timing(&mut stop, timing).is_none());
            assert_eq!(stop.polls, at);
            let actual = std::iter::from_fn(|| cursor.pull_with_timing(&mut (), timing)).collect();
            assert_eq!(move_debug_order(actual), expected, "poll {at}");
        }
    }
}

fn observed_cursor(
    p: &Plan,
    context: MoveStreamContext,
) -> PrecedenceCursor<Plan, NativePrecedenceEmitter<Plan, usize>> {
    let graph = build_precedence_route_graph(
        p,
        &(0..p.tasks.len()).collect::<Vec<_>>(),
        successors,
        entity_count,
        list_len,
        list_get,
    );
    let analysis =
        critical_analysis_from_graph(p.tasks.iter().map(|t| t.duration as i64).collect(), graph);
    let emitter = NativePrecedenceEmitter::new(
        element_count,
        index_to_element,
        successors,
        entity_count,
        list_len,
        list_get,
        list_remove,
        list_insert,
        list_set,
        list_reverse,
        ruin_remove,
        list_insert,
        None,
        sublist_remove,
        sublist_insert,
        "tasks",
        0,
    );
    PrecedenceCursor::new(analysis, context, emitter, 0)
}
