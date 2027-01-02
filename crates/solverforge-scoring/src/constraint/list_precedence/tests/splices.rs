use super::*;
use crate::ListSplice;
use std::cell::Cell;

mod random;
mod shared_downstream;

thread_local! {
    static READS: Cell<usize> = const { Cell::new(0) };
}

fn measured() -> ListPrecedenceMakespanConstraint<Plan> {
    let mut c = owner_constraint();
    c.list_get = |p, owner, pos| {
        READS.set(READS.get() + 1);
        list_get(p, owner, pos).filter(|&node| node != usize::MAX)
    };
    c
}

fn cut(owner: usize, start: usize, removed: usize, inserted: usize) -> ListSplice {
    ListSplice {
        owner,
        start,
        removed,
        inserted,
    }
}

fn long_plan(size: usize) -> Plan {
    Plan {
        tasks: (0..size * 2)
            .map(|i| Task {
                duration: i % 7 + 1,
                next: None,
                owner: Some(i / size),
            })
            .collect(),
        routes: vec![
            Route {
                tasks: (0..size).collect(),
            },
            Route {
                tasks: (size..size * 2).collect(),
            },
        ],
        score: None,
    }
}

#[test]
fn far_cuts_read_only_replacements_on_trial_undo_and_commit() {
    for size in [16, 512] {
        let mut p = long_plan(size);
        p.tasks[2].next = Some(size);
        let mut d = ScoreDirector::new(p, (measured(),));
        let initial = d.calculate_score();
        for undo in [false, true, false] {
            READS.set(0);
            d.before_variable_changed(0, 0);
            let route = &mut d.working_solution_mut().routes[0].tasks;
            let cuts = if undo {
                let item = route.remove(size - 2);
                route.insert(2, item);
                [cut(0, 2, 0, 1), cut(0, size - 2, 1, 0)]
            } else {
                let item = route.remove(2);
                route.insert(size - 2, item);
                [cut(0, 2, 1, 0), cut(0, size - 1, 0, 1)]
            };
            d.after_list_splices(0, &cuts);
            let score = d.calculate_score();
            assert_eq!(READS.get(), 1);
            assert_eq!(Director::fresh_score(&d), Some(score));
            assert_eq!(score == initial, undo);
        }
    }
}

#[test]
fn distant_swaps_stop_retiming_at_a_tied_path() {
    for size in [16, 512] {
        let mut p = long_plan(size);
        for task in &mut p.tasks {
            task.duration = 1;
        }
        // Task 2 cannot start before time 2 even when moved left. The delay
        // reaches task 4, whose new finish ties the fixed release of 5 at 6.
        p.tasks[size + 1].next = Some(2);
        p.tasks[size + 5].next = Some(5);
        let far = size - 3;
        let cuts = [cut(0, 1, 2, 2), cut(0, far, 2, 2)];
        let mut c = measured();
        let mut score = c.initialize(&p);
        for undo in [false, true, false] {
            READS.set(0);
            c.on_retract(&p, 0, 0);
            p.routes[0].tasks.swap(1, 2);
            p.routes[0].tasks.swap(far, far + 1);
            c.prepare_list_splices(&p, 0, &cuts);
            score = score + c.on_insert(&p, 0, 0);
            assert_eq!(READS.get(), 4);
            let state = c.state.as_ref().unwrap();
            assert_eq!(state.probe_visits, 2);
            assert_eq!(state.scratch_queue.len(), 8);
            let mut visits = state.scratch_queue.to_vec();
            visits.sort_unstable();
            assert_eq!(visits, [1, 2, 3, 4, 5, far, far + 1, far + 2]);
            assert_eq!(state.finishes[4], if undo { 5 } else { 6 });
            assert_eq!(state.earliest[5], 6);
            let rebuilt = c.build_state(&p);
            assert_eq!(score, rebuilt.score);
            assert_eq!(state.earliest, rebuilt.earliest);
            assert_eq!(state.finishes, rebuilt.finishes);
            assert_eq!(state.makespan, rebuilt.makespan);
        }
    }
}

#[test]
fn local_splice_propagates_only_until_a_dominating_predecessor() {
    let size = 128;
    for (masked, missed_edge) in [(false, false), (true, false), (false, true)] {
        let mut p = long_plan(size);
        p.routes.push(Route { tasks: vec![] });
        p.tasks[0].owner = None;
        p.tasks[size].next = masked.then_some(1);
        p.tasks[size].duration = 2;
        // Make the edited route determine the makespan even after losing its head.
        p.tasks[size - 1].duration = size;
        let mut c = measured();
        let initial = c.initialize(&p);
        let mut score = initial;
        if missed_edge {
            // Negative control: lose one downstream notification in the cache only.
            assert_eq!(
                c.state.as_mut().unwrap().successors[size / 2].pop(),
                Some(size / 2 + 1)
            );
        }
        for undo in [false, true, false] {
            let (src, dst) = if undo { (2, 0) } else { (0, 2) };
            c.on_retract(&p, src, 0);
            c.on_retract(&p, dst, 0);
            let head = p.routes[src].tasks.remove(0);
            p.routes[dst].tasks.insert(0, head);
            c.prepare_list_splices(&p, 0, &[cut(src, 0, 1, 0), cut(dst, 0, 0, 1)]);
            score = score + c.on_insert(&p, src, 0) + c.on_insert(&p, dst, 0);
            let rebuilt = c.build_state(&p);
            let state = c.state.as_ref().unwrap();
            assert_eq!(rebuilt.score == initial, masked || undo);
            if missed_edge {
                assert_ne!(score, rebuilt.score);
                assert_ne!(state.finishes[size - 1], rebuilt.finishes[size - 1]);
                break;
            }
            assert_eq!(score, rebuilt.score);
            assert_eq!(state.finishes, rebuilt.finishes);
            assert_eq!(state.scratch_queue.len(), if masked { 1 } else { size - 1 });
            assert_eq!(state.probe_visits, usize::from(undo && !masked));
        }
    }
}

#[test]
fn consecutive_zero_duration_swaps_change_critical_rows_without_retiming() {
    // Read the remaining work from the borrowed rows, not the route.
    fn remaining(t: &crate::PrecedenceTiming<'_>, node: usize) -> i64 {
        t.durations[node]
            + t.successors[node]
                .iter()
                .map(|&next| remaining(t, next))
                .max()
                .unwrap_or(0)
    }

    let mut p = long_plan(3);
    for task in &mut p.tasks[..4] {
        task.duration = 0;
    }
    // Both 2 and 3 release 4 at time zero. Only the prefix through 2 on
    // the first machine shares the five-unit tail on the second machine.
    p.tasks[2].next = Some(4);
    p.tasks[4].duration = 2;
    p.tasks[5].duration = 3;
    let mut d = ScoreDirector::new(p, (owner_constraint(),));
    let score = HardSoftScore::of(0, -5);
    assert_eq!(d.calculate_score(), score);

    let check = |timing: crate::PrecedenceTiming<'_>, expected: [i64; 3]| {
        assert_eq!(timing.makespan, 5);
        assert_eq!(timing.earliest, &[0, 0, 0, 0, 0, 2]);
        assert_eq!(timing.successors[3], [4]);
        assert_eq!(timing.successors[4], [5]);
        assert_eq!([0, 1, 2].map(|node| remaining(&timing, node)), expected);
    };
    check(d.precedence_timing(0).unwrap(), [5, 5, 5]);
    for (pos, expected) in [
        (1, [5, 0, 5]),
        (0, [0, 0, 5]),
        (1, [0, 0, 5]),
        (0, [0, 5, 5]),
    ] {
        d.before_variable_changed(0, 0);
        d.working_solution_mut().routes[0].tasks.swap(pos, pos + 1);
        d.after_list_splices(0, &[cut(0, pos, 2, 2)]);
        assert_eq!(d.calculate_score(), score);
        check(d.precedence_timing(0).unwrap(), expected);
    }
}

#[test]
fn cycle_creation_and_recovery() {
    let mut d = ScoreDirector::new(plan(vec![vec![0, 1]]), (measured(),));
    let initial = d.calculate_score();
    for cyclic in [true, false, true, false] {
        READS.set(0);
        d.before_variable_changed(0, 0);
        d.working_solution_mut().routes[0].tasks.reverse();
        d.after_list_splices(0, &[cut(0, 0, 1, 1), cut(0, 1, 1, 1)]);
        let score = d.calculate_score();
        assert_eq!(READS.get(), 2);
        assert_eq!(
            score,
            if cyclic {
                HardSoftScore::of(-3, 0)
            } else {
                initial
            }
        );
        assert_eq!(Director::fresh_score(&d), Some(score));
    }
}

#[test]
fn two_owner_transfer_nets_internal_arcs_and_preserves_pending_routes() {
    for size in [16, 512] {
        let mut p = long_plan(size);
        let mut c = measured();
        let mut score = c.initialize(&p);
        for (src, dst) in [(0, 1), (1, 0), (0, 1)] {
            READS.set(0);
            c.on_retract(&p, src, 0);
            c.on_retract(&p, dst, 0);
            let [a, b] = p.routes.get_disjoint_mut([src, dst]).unwrap();
            b.tasks.splice(3..3, a.tasks.drain(3..6));
            c.prepare_list_splices(&p, 0, &[cut(src, 3, 3, 0), cut(dst, 3, 0, 3)]);
            assert_eq!(READS.get(), 3);
            assert!(c.precedence_timing(0).is_none());
            assert_eq!(c.state.as_ref().unwrap().score, score);
            score = score + c.on_insert(&p, src, 0);
            assert!(c.precedence_timing(0).is_some());
            assert_eq!(c.on_insert(&p, dst, 0), HardSoftScore::ZERO);
            assert_eq!(READS.get(), 3);
            assert_eq!(score, c.evaluate(&p));
            let state = c.state.as_ref().unwrap();
            assert_eq!(state.scratch_edge_keys.len(), 8);
            assert_eq!(state.scratch_route_change.removed_edges.len(), 3);
            assert_eq!(state.scratch_route_change.added_edges.len(), 3);
            assert_eq!(state.finishes, c.build_state(&p).finishes);
        }
    }
}

#[test]
fn open_donor_arcs_are_not_probed_or_retimed_at_splice_insert() {
    let mut p = long_plan(32);
    p.routes.push(Route { tasks: vec![] });
    for task in &mut p.tasks[..32] {
        task.duration = 0;
    }
    let mut c = measured();
    let mut score = c.initialize(&p);
    for (src, dst) in [(0, 2), (2, 0), (0, 2)] {
        c.on_retract(&p, src, 0);
        c.on_retract(&p, dst, 0);
        p.routes.swap(src, dst);
        c.prepare_list_splices(&p, 0, &[cut(dst, 0, 0, 32)]);
        score = score + c.on_insert(&p, dst, 0);
        let state = c.state.as_ref().unwrap();
        assert_eq!(state.probe_visits, 0);
        assert!(state.scratch_queue.is_empty());
        assert!(state.scratch_route_change.is_empty());
        let rebuilt = c.build_state(&p);
        assert_eq!(score, rebuilt.score);
        assert!(c.precedence_timing(0).is_none());
        assert_eq!(c.on_insert(&p, src, 0), HardSoftScore::ZERO);
        assert_eq!(c.precedence_timing(0).unwrap().earliest, rebuilt.earliest);
    }
}

#[test]
fn timing_stays_unavailable_until_flushed_owner_returns() {
    let mut d = ScoreDirector::new(plan(vec![vec![0], vec![1]]), (constraint(),));
    let initial = d.calculate_score();
    d.before_variable_changed(0, 0);
    d.before_variable_changed(0, 1);
    d.working_solution_mut().routes[0].tasks.clear();
    d.working_solution_mut().routes[1].tasks.push(0);
    d.after_variable_changed(0, 0);
    // The pending second owner closes a cycle with the fixed edge 0 -> 1.
    assert!(d.precedence_timing(0).is_none());
    d.after_list_splices(0, &[cut(1, 1, 0, 1)]);
    assert!(d.precedence_timing(0).is_none());
    assert_eq!(d.fresh_score(), Some(d.calculate_score()));

    d.before_variable_changed(0, 0);
    d.before_variable_changed(0, 1);
    d.working_solution_mut().routes[1].tasks.pop();
    d.working_solution_mut().routes[0].tasks.push(0);
    d.after_list_splices(0, &[cut(0, 0, 0, 1), cut(1, 1, 1, 0)]);
    assert_eq!(d.precedence_timing(0).unwrap().makespan, 5);
    assert_eq!(d.calculate_score(), initial);
}

#[test]
fn interleaved_owners_restore() {
    let mut p = four_task_plan(vec![vec![0, 1], vec![2, 3], vec![usize::MAX, 8, 2]]);
    let mut c = measured();
    let mut score = c.initialize(&p);
    for owner in [2, 0, 1] {
        c.on_retract(&p, owner, 0);
    }
    p.routes[2].tasks.clear();
    p.routes[0].tasks.push(2);
    p.routes[1].tasks.remove(0);
    c.prepare_list_splices(&p, 0, &[cut(0, 2, 0, 1), cut(1, 0, 1, 0)]);
    score = score + c.on_insert(&p, 0, 0) + c.on_insert(&p, 1, 0);
    assert_eq!(score, c.evaluate(&p));
    p.routes[2].tasks.extend([1, usize::MAX, 8, 0]);
    score = score + c.on_insert(&p, 2, 0);
    assert_eq!(score, c.evaluate(&p));
    for replacement in [2, usize::MAX, 8, 3] {
        c.on_retract(&p, 2, 0);
        p.routes[2].tasks[1] = replacement;
        c.prepare_list_splices(&p, 0, &[cut(2, 1, 1, 1)]);
        score = score + c.on_insert(&p, 2, 0);
        assert_eq!(score, c.evaluate(&p));
    }
    c.on_retract(&p, 1, 0);
    c.on_retract(&p, 0, 0);
    p.routes[0].tasks.reverse();
    score = score + c.on_insert(&p, 0, 0);
    p.routes[1].tasks.push(0);
    c.prepare_list_splices(&p, 0, &[cut(1, 1, 0, 1)]);
    score = score + c.on_insert(&p, 1, 0);
    assert_eq!(score, c.evaluate(&p));
}
