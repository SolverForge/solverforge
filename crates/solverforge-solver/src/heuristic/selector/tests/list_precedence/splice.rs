use super::*;
use solverforge_core::ConstraintRef;
use solverforge_scoring::api::constraint_set::ConstraintSetChain;
use solverforge_scoring::{
    ConstraintSetSource, Director, ListPrecedenceMakespanConstraint, ListSplice,
    OrderedConstraintSetChain,
};
use std::cell::Cell;

thread_local! { static READS: Cell<usize> = const { Cell::new(0) }; }

fn counted(name: &str) -> ListPrecedenceMakespanConstraint<Plan> {
    counted_with_edges(name, |p, i, out| successors(p, &i, out))
}

fn counted_with_edges(
    name: &str,
    edges: fn(&Plan, usize, &mut Vec<usize>),
) -> ListPrecedenceMakespanConstraint<Plan> {
    ListPrecedenceMakespanConstraint::new(
        ConstraintRef::new("", name),
        0,
        element_count,
        |p, i| duration(p, &i),
        edges,
        entity_count,
        list_len,
        |plan, owner, position| {
            READS.set(READS.get() + 1);
            list_get(plan, owner, position)
        },
    )
}

#[test]
fn generated_change_separates_cycle_visits_from_downstream_timing() {
    use crate::heuristic::selector::precedence_route::CYCLE_DFS_VISITS;

    for len in [8, 128] {
        for (fixed, omit) in [(false, false), (true, false), (true, true)] {
            // The singleton finishes before task 0. Its edge only matters once
            // task 1 moves ahead of 0, delaying the whole suffix by one.
            let tasks = (0..=len)
                .map(|i| Task {
                    duration: if i == 0 { 2 } else { 1 },
                    next: (fixed && i == len).then_some(1),
                })
                .collect();
            let plan =
                create_director(tasks, vec![(0..len).collect(), vec![len]]).into_working_solution();
            let constraint = if omit {
                // Both scoring paths share this defect; the independent schedule must catch it.
                counted_with_edges("missing edge", |_, _, _| {})
            } else {
                counted("complete")
            };
            let mut d =
                ScoreDirector::with_descriptor(plan, (constraint,), descriptor(), |p, _| {
                    entity_count(p)
                });
            let initial = d.calculate_score();
            assert_eq!(initial, HardSoftScore::of(0, -(len as i64 + 1)));
            let selector = selector();
            CYCLE_DFS_VISITS.set(0);
            let mut cursor = selector.open_cursor(&d);
            let candidate = cursor.next_owned_candidate(d.working_solution()).unwrap();
            assert!(matches!(&candidate, ListMoveUnion::ListChange(m)
                if m.source_position() == 0 && m.dest_position() == 2));
            // Probe 1→0 visits 0; probe 0→2 visits the untouched suffix.
            assert_eq!(CYCLE_DFS_VISITS.replace(0), len - 1);

            let mut trial = None;
            for undo in [false, true, false] {
                READS.set(0);
                if undo {
                    candidate.undo_move(&mut d, trial.take().unwrap());
                } else {
                    trial = Some(candidate.do_move(&mut d));
                }
                let score = d.calculate_score();
                assert_eq!(CYCLE_DFS_VISITS.get(), 0);
                assert_eq!(READS.get(), 1);
                let p = d.working_solution();
                assert_eq!(
                    &p.machines[0].tasks[..2],
                    if undo { &[0, 1] } else { &[1, 0] }
                );
                let span = priority::makespan(p).unwrap();
                assert_eq!(span, len + 1 + usize::from(fixed && !undo));
                assert_eq!(d.fresh_score(), Some(score));
                let timing = d.precedence_timing(0).unwrap();
                let rebuilt = HardSoftScore::of(0, -(span as i64));
                if omit && !undo {
                    assert_eq!(score, initial);
                    assert_ne!(score, rebuilt);
                } else {
                    assert_eq!(score, rebuilt);
                }
                let delay = i64::from(fixed && !omit && !undo);
                for i in 2..len {
                    assert_eq!(timing.earliest[i], i as i64 + 1 + delay);
                }
            }
        }
    }
}

#[test]
fn timing_skips_disabled_slots_and_cyclic_graphs() {
    use solverforge_scoring::ConstraintSet;
    let mut plan = Plan {
        tasks: vec![
            Task {
                duration: 3,
                next: Some(1),
            },
            Task {
                duration: 0,
                next: None,
            },
        ],
        machines: vec![Machine { tasks: vec![0, 1] }],
        score: None,
    };
    let alternative = ListPrecedenceMakespanConstraint::new(
        ConstraintRef::new("", "alternative"),
        0,
        element_count,
        |_, _| 5,
        |p, i, out| successors(p, &i, out),
        entity_count,
        list_len,
        list_get,
    );
    let mut set = (
        counted("first"),
        ConstraintSetChain::new(alternative, counted("last")),
    );
    set.initialize_all(&plan);
    for (weights, expected) in [
        ([0, 0, 0], None),
        ([0, 2, 1], Some(10)),
        ([0, 0, 1], Some(3)),
        ([1, 1, 1], Some(3)),
    ] {
        assert_eq!(
            set.precedence_timing_all(0, Some(&weights))
                .map(|view| view.makespan),
            expected
        );
    }
    for cyclic in [true, false] {
        set.on_retract_all(&plan, 0, 0);
        plan.machines[0].tasks.reverse();
        set.prepare_list_splices_all(
            &plan,
            0,
            &[ListSplice {
                owner: 0,
                start: 0,
                removed: 2,
                inserted: 2,
            }],
        );
        set.on_insert_all(&plan, 0, 0);
        assert_eq!(set.precedence_timing_all(0, None).is_none(), cyclic);
    }
}

#[test]
fn simultaneous_splices_reach_every_nested_terminal() {
    for size in [64, 1024] {
        let plan = Plan {
            tasks: (0..size * 2)
                .map(|i| Task {
                    duration: i + 1,
                    next: None,
                })
                .collect(),
            machines: vec![
                Machine {
                    tasks: (0..size).collect(),
                },
                Machine {
                    tasks: (size..size * 2).collect(),
                },
            ],
            score: None,
        };
        let constraints = OrderedConstraintSetChain::new(
            (counted("left"),),
            ConstraintSetChain::new(counted("first"), counted("second")),
            vec![
                ConstraintSetSource::Left,
                ConstraintSetSource::Right {
                    constraint_count: 2,
                    metadata_entry_count: 2,
                },
            ],
        );
        let mut director =
            ScoreDirector::with_descriptor(plan, constraints, descriptor(), |p, _| entity_count(p));
        assert!(director.precedence_timing(0).is_none());

        let initial = director.calculate_score();
        assert!(director.precedence_timing(1).is_none());
        let timing = director.precedence_timing(0).unwrap();
        assert_eq!(timing.earliest[1], 1);
        assert_eq!(timing.successors[0], [1]);
        assert_eq!(timing.durations[1], 2);

        let pos = size / 2;
        for undo in [false, true] {
            READS.set(0);
            director.before_variable_changed(0, 0);
            assert!(director.precedence_timing(0).is_none());

            director.before_variable_changed(0, 1);
            let (left, right) = director.working_solution_mut().machines.split_at_mut(1);
            std::mem::swap(&mut left[0].tasks[pos], &mut right[0].tasks[pos]);
            director.after_list_splices(
                0,
                &[0, 1].map(|owner| ListSplice {
                    owner,
                    start: pos,
                    removed: 1,
                    inserted: 1,
                }),
            );
            let actual = director.calculate_score();
            let timing = director.precedence_timing(0).unwrap();
            assert_eq!(
                timing.successors[pos - 1],
                [if undo { pos } else { size + pos }]
            );
            assert_eq!(timing.makespan * -3, actual.soft());

            let reads = READS.get();
            assert_eq!(Some(actual), director.fresh_score());
            assert_eq!(actual == initial, undo);
            assert!(reads <= 3 * 2 * 3, "{reads} reads at length {size}");
        }
    }
}
