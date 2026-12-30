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
    ListPrecedenceMakespanConstraint::new(
        ConstraintRef::new("", name),
        0,
        element_count,
        |p, i| duration(p, &i),
        |p, i, out| successors(p, &i, out),
        entity_count,
        list_len,
        |plan, owner, position| {
            READS.set(READS.get() + 1);
            list_get(plan, owner, position)
        },
    )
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
