use super::*;

#[test]
fn splice_boundaries_and_descendants_match_reconstruction() {
    for size in [8, 64, 512] {
        let mut p = Plan {
            tasks: (0..size)
                .map(|i| Task {
                    duration: 1 + i % 7,
                    next: None,
                    owner: None,
                })
                .collect(),
            routes: vec![Route {
                tasks: (0..size).collect(),
            }],
            score: None,
        };
        let mut c = constraint();
        let mut score = c.initialize(&p);
        for start in [0, size / 2, size - 2] {
            for _ in 0..2 {
                c.on_retract(&p, 0, 0);
                p.routes[0].tasks.swap(start, start + 1);
                score = score + c.on_insert(&p, 0, 0);
                let mut fresh = constraint();
                assert_eq!(score, fresh.initialize(&p));
                let state = c.state.as_ref().unwrap();
                assert_eq!(state.finishes, fresh.state.as_ref().unwrap().finishes);
                assert_eq!(state.scratch_assignment_keys.len(), 2);
                let boundaries = if start == 0 || start + 2 == size {
                    2
                } else {
                    3
                };
                assert_eq!(state.scratch_edge_keys.len(), 2 * boundaries);
            }
        }
        for pos in [0, size / 2, size - 1] {
            for remove in [true, false] {
                c.on_retract(&p, 0, 0);
                let route = &mut p.routes[0].tasks;
                if remove {
                    assert_eq!(route.remove(pos), pos);
                } else {
                    route.insert(pos, pos);
                }
                score = score + c.on_insert(&p, 0, 0);
                let mut fresh = constraint();
                assert_eq!(score, fresh.initialize(&p));
                let state = c.state.as_ref().unwrap();
                assert_eq!(state.finishes, fresh.state.as_ref().unwrap().finishes);
                assert_eq!(state.scratch_assignment_keys.len(), 1);
                assert_eq!(
                    state.scratch_edge_keys.len(),
                    if pos == 0 || pos + 1 == size { 1 } else { 3 }
                );
            }
        }
    }
}

#[test]
fn acyclic_graph_route_change_uses_incremental_descendant_refresh() {
    let mut state = graph_state(4, vec![2, 3, 5, 7], &[(0, 1), (1, 2), (0, 3)]);
    assert_eq!(state.cycle_penalty, 0);
    assert_eq!(state.makespan, 10);

    let mut change = RouteChange::default();
    if state.remove_edge((1, 2)) {
        change.removed_edges.push((1, 2));
    }

    assert_eq!(
        state.refresh_graph_after_route_change(&mut change),
        GraphRefreshKind::Incremental { visited: 1 }
    );
    assert_eq!(state.cycle_penalty, 0);
    assert_eq!(state.earliest[2], 0);
    assert_eq!(state.earliest[3], 2);
    assert_eq!(state.makespan, 9);
}

#[test]
fn cycle_introducing_route_change_marks_cyclic_without_graph_rebuild() {
    let mut state = graph_state(3, vec![1, 1, 1], &[(0, 1), (1, 2)]);
    assert_eq!(state.cycle_penalty, 0);
    assert_eq!(state.makespan, 3);

    let mut change = RouteChange::default();
    if state.add_edge((2, 0)) {
        change.added_edges.push((2, 0));
    }

    assert_eq!(
        state.refresh_graph_after_route_change(&mut change),
        GraphRefreshKind::CycleDetected
    );
    assert_eq!(state.cycle_penalty, 3);
    assert_eq!(state.makespan, 0);
}

#[test]
fn cycle_retraction_recovers_cached_acyclic_state_without_graph_rebuild() {
    let mut state = graph_state(3, vec![1, 1, 1], &[(0, 1), (1, 2)]);

    let mut cycle_change = RouteChange::default();
    if state.add_edge((2, 0)) {
        cycle_change.added_edges.push((2, 0));
    }
    assert_eq!(
        state.refresh_graph_after_route_change(&mut cycle_change),
        GraphRefreshKind::CycleDetected
    );
    assert_eq!(state.cycle_penalty, 3);
    assert_eq!(state.makespan, 0);

    let mut undo_change = RouteChange::default();
    if state.remove_edge((2, 0)) {
        undo_change.removed_edges.push((2, 0));
    }
    assert_eq!(
        state.refresh_graph_after_route_change(&mut undo_change),
        GraphRefreshKind::CycleRecovered
    );
    assert_eq!(state.cycle_penalty, 0);
    assert_eq!(state.earliest, vec![0, 1, 2]);
    assert_eq!(state.makespan, 3);
}

#[test]
fn cycle_introduced_with_removed_edges_recovers_by_full_rebuild() {
    let mut state = graph_state(3, vec![10, 10, 1], &[(0, 1), (1, 2)]);
    assert_eq!(state.makespan, 21);

    let mut cycle_change = RouteChange::default();
    if state.remove_edge((0, 1)) {
        cycle_change.removed_edges.push((0, 1));
    }
    if state.add_edge((2, 1)) {
        cycle_change.added_edges.push((2, 1));
    }
    assert_eq!(
        state.refresh_graph_after_route_change(&mut cycle_change),
        GraphRefreshKind::CycleDetected
    );
    assert_eq!(state.cycle_penalty, 3);
    assert!(state.cycle_added_edges.is_empty());

    let mut undo_change = RouteChange::default();
    if state.remove_edge((2, 1)) {
        undo_change.removed_edges.push((2, 1));
    }
    assert_eq!(
        state.refresh_graph_after_route_change(&mut undo_change),
        GraphRefreshKind::Full
    );
    assert_eq!(state.cycle_penalty, 0);
    assert_eq!(state.earliest, vec![0, 0, 10]);
    assert_eq!(state.makespan, 11);
}

#[test]
fn paired_notifications_preserve_unchanged_edges() {
    let mut constraint = constraint();
    let mut solution = four_task_plan(vec![vec![0, 1, 2]]);
    constraint.initialize(&solution);
    constraint.on_retract(&solution, 0, 0);
    solution.routes[0].tasks = vec![0, 1, 3];
    constraint.on_insert(&solution, 0, 0);
    let state = constraint.state.as_ref().unwrap();
    assert_eq!(state.scratch_route_change.removed_edges, vec![(1, 2)]);
    assert_eq!(state.scratch_route_change.added_edges, vec![(1, 3)]);
    assert_eq!(state.score, constraint.evaluate(&solution));
}

#[test]
fn interleaved_retractions_score_only_inserted_owners() {
    let mut constraint = constraint();
    let mut solution = four_task_plan(vec![vec![0, 1], vec![2, 3]]);
    let initial = constraint.initialize(&solution);
    constraint.on_retract(&solution, 0, 0);
    constraint.on_retract(&solution, 1, 0);
    solution.routes[0].tasks = vec![0, 2];
    let first = initial + constraint.on_insert(&solution, 0, 0);
    solution.routes[1].tasks.clear();
    assert_eq!(first, constraint.evaluate(&solution));
    solution.routes[1].tasks = vec![1, 3];
    let second = first + constraint.on_insert(&solution, 1, 0);
    assert_eq!(second, constraint.evaluate(&solution));
}

#[test]
fn paired_trials_and_undo_match_fresh_scores() {
    let original = vec![0, 1, 2, 3];
    let mut director = ScoreDirector::new(
        four_task_plan(vec![original.clone(), Vec::new()]),
        (constraint(),),
    );
    let baseline = director.calculate_score();
    for route in [vec![0, 1, 3], vec![3, 2, 1, 0], vec![0, 0, 1], Vec::new()] {
        director.before_variable_changed(0, 0);
        director.working_solution_mut().routes[0].tasks = route;
        director.after_variable_changed(0, 0);
        assert_eq!(
            Director::fresh_score(&director),
            Some(director.calculate_score())
        );
        director.before_variable_changed(0, 0);
        director.working_solution_mut().routes[0].tasks = original.clone();
        director.after_variable_changed(0, 0);
        assert_eq!(director.calculate_score(), baseline);
        assert_eq!(Director::fresh_score(&director), Some(baseline));
    }
}

#[test]
fn deferred_seed_generations_survive_refresh_and_clear_only_on_wrap() {
    let mut state = graph_state(4, vec![1; 4], &[(0, 1), (1, 2)]);
    let change = RouteChange {
        removed_edges: vec![(0, 1), (0, 1)],
        ..RouteChange::default()
    };
    state.defer_removed_edges(&change);
    assert_eq!(state.deferred_seeds, vec![1]);
    let generation = state.deferred_seed_stamp;
    state.clear_deferred_seeds();
    assert_eq!(state.deferred_seed_seen[1], generation);
    assert_eq!(state.deferred_seed_stamp, generation);
    state.defer_removed_edges(&change);
    assert_eq!(state.deferred_seeds, vec![1]);
    assert_eq!(state.deferred_seed_stamp, generation + 1);
    state.clear_deferred_seeds();
    state.deferred_seed_stamp = usize::MAX;
    state.deferred_seed_seen.fill(1);
    state.defer_removed_edges(&change);
    assert_eq!(state.deferred_seed_stamp, 1);
    assert_eq!(state.deferred_seeds, vec![1]);
    assert_eq!(state.deferred_seed_seen, vec![0, 1, 0, 0]);
}

#[test]
fn owner_route_replacement_diffs_unchanged_prefix_edges() {
    let constraint = constraint();
    let access = constraint.access();
    let mut state = ListPrecedenceState::new(4, 1, vec![1, 1, 1, 1]);
    let mut change = state.take_route_change_scratch();
    state.replace_owner_route_scratch_with(
        &mut change,
        &four_task_plan(vec![vec![0, 1, 2]]),
        0,
        access,
    );
    state.refresh_score_full();

    state.replace_owner_route_scratch_with(
        &mut change,
        &four_task_plan(vec![vec![0, 1, 3]]),
        0,
        access,
    );
    change.added_edges.sort_unstable();
    change.removed_edges.sort_unstable();

    assert_eq!(change.removed_edges, vec![(1, 2)]);
    assert_eq!(change.added_edges, vec![(1, 3)]);
    assert_eq!(state.assigned_counts, vec![1, 1, 0, 1]);
    assert_eq!(state.owner_elements[0], vec![0, 1, 3]);
    assert_eq!(state.successors[0], vec![1]);
    assert_eq!(state.successors[1], vec![3]);
}

#[test]
fn cyclic_state_with_unmatched_change_uses_full_graph_refresh() {
    let mut state = graph_state(4, vec![1, 1, 1, 1], &[(0, 1), (1, 2)]);

    let mut cycle_change = RouteChange::default();
    if state.add_edge((2, 0)) {
        cycle_change.added_edges.push((2, 0));
    }
    assert_eq!(
        state.refresh_graph_after_route_change(&mut cycle_change),
        GraphRefreshKind::CycleDetected
    );

    let mut unrelated_change = RouteChange::default();
    if state.add_edge((2, 3)) {
        unrelated_change.added_edges.push((2, 3));
    }
    assert_eq!(
        state.refresh_graph_after_route_change(&mut unrelated_change),
        GraphRefreshKind::Full
    );
    assert_eq!(state.cycle_penalty, 4);
    assert_eq!(state.makespan, 0);
}
#[test]
fn cycle_recovery_with_an_extra_removal_matches_fresh_score() {
    let mut c = constraint();
    let mut p = four_task_plan(vec![vec![0, 1, 2], vec![3]]);
    p.tasks[2].next = Some(0);
    p.routes[0].tasks.pop();
    let mut score = c.initialize(&p);
    for route in [vec![0, 1, 2], vec![0], vec![0, 1]] {
        c.on_retract(&p, 0, 0);
        p.routes[0].tasks = route;
        score = score + c.on_insert(&p, 0, 0);
        assert_eq!(score, c.evaluate(&p));
    }
}

#[test]
fn interleaved_removal_cannot_restore_stale_cycle_timing() {
    let mut c = constraint();
    let mut p = four_task_plan(vec![vec![0, 1], vec![2], vec![3]]);
    p.tasks[3].next = Some(2);
    p.tasks[0].duration = 9;
    let mut score = c.initialize(&p);
    c.on_retract(&p, 0, 0);
    c.on_retract(&p, 1, 0);
    p.routes[0].tasks.clear();
    p.routes[1].tasks.push(3);
    score = score + c.on_insert(&p, 1, 0);
    assert_eq!(score, c.evaluate(&p));
    c.on_retract(&p, 1, 0);
    p.routes[1].tasks.pop();
    score = score + c.on_insert(&p, 1, 0);
    assert_eq!(score, c.evaluate(&p));
}

#[test]
fn duplicate_assignments_preserve_multiplicity_through_undo() {
    let mut c = constraint();
    let mut p = four_task_plan(vec![vec![0, 0, 0, 0], vec![1, 2, 3]]);
    let mut score = c.initialize(&p);
    for n in [1, 4, 0, 3, 2, 1] {
        c.on_retract(&p, 0, 0);
        p.routes[0].tasks.resize(n, 0);
        score = score + c.on_insert(&p, 0, 0);
        assert_eq!(score, c.evaluate(&p));
    }
}

#[test]
fn assignment_diff_only_counts_changed_middle() {
    let mut c = constraint();
    let mut p = four_task_plan(vec![vec![0, 1, 2, 3]]);
    let score = c.initialize(&p);
    c.on_retract(&p, 0, 0);
    p.routes[0].tasks.swap(1, 2);
    let after = score + c.on_insert(&p, 0, 0);
    assert_eq!(after, c.evaluate(&p));
    assert_eq!(c.state.as_ref().unwrap().scratch_assignment_keys.len(), 2);
}

#[test]
fn a_backward_probe_stops_at_the_old_time_frontier() {
    let mut state = graph_state(6, vec![1; 6], &[(0, 1), (2, 3), (3, 4), (4, 5)]);
    let mut change = RouteChange::default();
    assert!(state.add_edge((1, 2)));
    change.added_edges.push((1, 2));
    state.refresh_graph_after_route_change(&mut change);
    assert_eq!(state.probe_visits, 2);
    assert_eq!(state.makespan, 6);
}

#[test]
fn simultaneous_edges_match_rebuild_even_with_tied_or_saturated_times() {
    let edges = [(0, 1), (0, 2), (1, 2), (1, 0), (2, 0), (2, 1)];
    let subset = |mask: usize| {
        edges
            .iter()
            .enumerate()
            .filter_map(|(i, &edge)| (mask & (1 << i) != 0).then_some(edge))
            .collect::<Vec<_>>()
    };
    for times in [[0, 0, 0], [1, 2, 3], [i64::MAX, 1, 1]] {
        for before in 0..8 {
            for after in 0..64 {
                let mut state = graph_state(3, times.to_vec(), &subset(before));
                let mut change = RouteChange::default();
                for edge in subset(before & !after) {
                    assert!(state.remove_edge(edge));
                    change.removed_edges.push(edge);
                }
                for edge in subset(after & !before) {
                    assert!(state.add_edge(edge));
                    change.added_edges.push(edge);
                }
                state.refresh_graph_after_route_change(&mut change);
                let fresh = graph_state(3, times.to_vec(), &subset(after));
                assert_eq!(state.cycle_penalty, fresh.cycle_penalty);
                assert_eq!(state.makespan, fresh.makespan);
                if fresh.cycle_penalty == 0 {
                    assert_eq!(state.finishes, fresh.finishes);
                }
            }
        }
    }
}

#[test]
fn unchanged_edges_are_not_retimed() {
    let mut state = graph_state(6, vec![1, 9, 1, 1, 1, 1], &[(1, 2), (2, 3), (3, 4), (4, 5)]);
    let mut change = RouteChange::default();
    assert!(state.add_edge((0, 2)));
    change.added_edges.push((0, 2));
    assert_eq!(
        state.refresh_graph_after_route_change(&mut change),
        GraphRefreshKind::Incremental { visited: 1 }
    );
    assert_eq!(state.probe_visits, 0);
    assert_eq!(state.makespan, 13);
    change.added_edges.clear();
    assert!(state.remove_edge((1, 2)));
    change.removed_edges.push((1, 2));
    assert_eq!(
        state.refresh_graph_after_route_change(&mut change),
        GraphRefreshKind::Incremental { visited: 4 }
    );
    assert_eq!(state.probe_visits, 0);
    let fresh = graph_state(6, vec![1, 9, 1, 1, 1, 1], &[(0, 2), (2, 3), (3, 4), (4, 5)]);
    assert_eq!(state.finishes, fresh.finishes);
    assert_eq!(state.makespan, fresh.makespan);
}

#[test]
fn dropping_the_only_latest_finish_does_not_scan_unrelated_components() {
    for size in [63usize, 4096, 4097] {
        let edge = (0, size - 1);
        let mut state = graph_state(size, vec![1; size], &[edge]);
        for remove in [true, false, true] {
            let mut change = RouteChange::default();
            if remove {
                assert!(state.remove_edge(edge));
                change.removed_edges.push(edge);
            } else {
                assert!(state.add_edge(edge));
                change.added_edges.push(edge);
            }
            state.finish_reads = 0;
            assert_eq!(
                state.refresh_graph_after_route_change(&mut change),
                GraphRefreshKind::Incremental { visited: 1 }
            );
            assert_eq!(state.makespan, if remove { 1 } else { 2 });
            assert_eq!(state.makespan, *state.finishes.iter().max().unwrap());
            assert!(
                state.finish_reads <= 2 * (1 + size.ilog2() as usize),
                "{} reads for {size} nodes",
                state.finish_reads
            );
        }
    }
}

#[test]
fn changed_start_with_unchanged_finish_stops_before_fanout() {
    let n = 257;
    let mut times = vec![1; n];
    times[0] = 3;
    times[1] = i64::MAX - 2;
    times[2] = 5;
    let mut edges = (3..n).map(|child| (1, child)).collect::<Vec<_>>();
    edges.extend([(0, 1), (2, 1)]);
    let mut state = graph_state(n, times.clone(), &edges);
    for (edge, visited) in [((2, 1), 1), ((0, 1), n - 2)] {
        let mut change = RouteChange::default();
        assert_eq!(edges.pop(), Some(edge));
        assert!(state.remove_edge(edge));
        change.removed_edges.push(edge);
        state.finish_reads = 0;
        let refresh = state.refresh_graph_after_route_change(&mut change);
        let rebuilt = graph_state(n, times.clone(), &edges);
        assert_eq!(state.earliest, rebuilt.earliest);
        assert_eq!(state.finishes, rebuilt.finishes);
        assert_eq!(state.makespan, rebuilt.makespan);
        assert_eq!(refresh, GraphRefreshKind::Incremental { visited });
        if visited == 1 {
            assert_eq!(state.finish_reads, 0);
        }
    }
}
