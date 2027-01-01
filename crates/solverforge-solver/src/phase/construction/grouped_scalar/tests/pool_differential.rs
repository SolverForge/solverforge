//! T10 reference differential for the solve-owned pooled assignment base.
//!
//! Random commit/step/replacement sequence: after every step the maintained
//! (pooled) base must equal a freshly rebuilt base, and the pooled step's
//! candidate stream must match a rebuilt step cursor's stream exactly (same
//! edits, same order). Replacement changes the row count, forcing the
//! structural rebuild branch.

use crate::planning::scalar::target::ScalarTarget;

use super::*;

#[path = "pool_differential/provider.rs"]
mod provider;

use crate::builder::context::scalar::group::bind_scalar_groups;
use crate::heuristic::selector::move_selector::MoveCursor;
use crate::planning::ScalarGroup;
use std::any::TypeId;

#[derive(Clone, Debug)]
struct PoolPlan {
    values: Vec<Option<usize>>,
    score: Option<SoftScore>,
}

impl PlanningSolution for PoolPlan {
    type Score = SoftScore;

    fn score(&self) -> Option<Self::Score> {
        self.score
    }

    fn set_score(&mut self, score: Option<Self::Score>) {
        self.score = score;
    }
}

fn pool_group() -> crate::builder::ScalarGroupBinding<PoolPlan> {
    bind_pool(ScalarGroup::assignment(
        "pool_group",
        ScalarTarget::from_descriptor_index(0, "value"),
    ))
}

fn bind_pool(declaration: ScalarGroup<PoolPlan>) -> crate::builder::ScalarGroupBinding<PoolPlan> {
    let slot = ScalarVariableSlot::new(
        0,
        0,
        "Row",
        |plan: &PoolPlan| plan.values.len(),
        "value",
        |plan, entity, _| plan.values[entity],
        |plan, entity, _, value| plan.values[entity] = value,
        ValueSource::CountableRange { from: 0, to: 3 },
        true,
    );
    let mut group = bind_scalar_groups(vec![declaration], &[slot])
        .into_iter()
        .next()
        .expect("one binding");
    group
        .assignment_mut()
        .expect("assignment binding")
        .target_mut()
        .set_construction_binding_index(0);
    group
}

/// Every candidate's (entity, to_value) rows in pull order.
fn pooled_stream<S: PlanningSolution>(
    cursor: &mut crate::builder::selector::GroupedScalarCursor<'_, S>,
    solution: &S,
) -> Vec<Vec<(usize, Option<usize>)>> {
    let mut stream = Vec::new();
    while let Some(id) = cursor.next_candidate(solution) {
        let mov = cursor.take_candidate(id);
        let rows = mov
            .edits()
            .iter()
            .map(|edit| (edit.entity_index, edit.to_value))
            .collect();
        stream.push(rows);
    }
    stream
}

#[test]
fn exhausted_assignment_reopens_without_rebuilding_until_pool_reset() {
    use crate::heuristic::selector::move_selector::MoveStreamContext;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static READS: AtomicUsize = AtomicUsize::new(0);
    let target = ScalarTarget::from_descriptor_index(0, "value");
    let declaration =
        ScalarGroup::assignment("pool_group", target).with_required_entity(|_: &PoolPlan, _| {
            READS.fetch_add(1, Ordering::Relaxed);
            true
        });
    let groups = [bind_pool(declaration)];
    let selector = crate::builder::selector::GroupedScalarSelector::new(0, None, None, false);
    let empty = crate::builder::selector::GroupedScalarSelector::new(0, None, Some(0), false);
    let context = MoveStreamContext::default().at_generation(0);
    let plan = PoolPlan {
        values: vec![None; 3],
        score: None,
    };
    let descriptor = SolutionDescriptor::new("PoolPlan", TypeId::of::<PoolPlan>());
    let director = ScoreDirector::simple(plan, descriptor, |_, _| 1);
    let solution = director.working_solution();
    for _ in 0..2 {
        let mut pool = None;
        let mut drain = |source: &crate::builder::selector::GroupedScalarSelector, reads: usize| {
            let mut cursor = source.open_group(&groups, &mut pool, &director, context);
            let edits = pooled_stream(&mut cursor, solution);
            assert!(cursor.next_candidate(solution).is_none());
            pool = cursor.into_pooled_assignment();
            assert!(pool.is_some());
            assert_eq!(READS.swap(0, Ordering::Relaxed), reads);
            edits
        };
        let cold = drain(&selector, 3);
        assert!(!cold.is_empty());
        assert!(drain(&empty, 0).is_empty());
        assert_eq!(drain(&selector, 0), cold);
    }
}

#[test]
fn pooled_assignment_base_matches_rebuild_across_random_sequences() {
    let group = pool_group();
    let crate::builder::ScalarGroupBindingKind::Assignment(ref binding) = group.kind else {
        panic!("expected assignment binding");
    };
    let groups = std::slice::from_ref(&group);
    let selector = crate::builder::selector::GroupedScalarSelector::new(0, None, Some(8), false);
    let mut director = ScoreDirector::simple(
        PoolPlan {
            values: vec![None; 7],
            score: None,
        },
        SolutionDescriptor::new("PoolPlan", TypeId::of::<PoolPlan>()),
        |_, _| 1,
    );

    // Solve-owned slot + deterministic xorshift.
    let mut pool: Option<Box<ScalarAssignmentState>> = None;
    let mut draw: u64 = 0x9E37_79B9_7F4A_7C15;

    for step in 0usize..160 {
        draw = draw
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1_442_695_040_888_963_407);
        let op = (draw >> 33) % 4;
        if op == 0 {
            // Wholesale replacement (partition-merge analogue): change the row
            // count so the structural rebuild branch fires.
            let replacement_rows = ((draw >> 20) % 5) as usize + 5;
            director.working_solution_mut().values = vec![None; replacement_rows];
            pool = None;
        } else if op == 1 {
            // Committed writer: 1-3 random rows change value.
            draw = draw.wrapping_mul(6364136223846793005).wrapping_add(1);
            let touches = ((draw >> 40) % 3) + 1;
            for _ in 0..touches {
                draw = draw.wrapping_mul(6364136223846793005).wrapping_add(1);
                let entity = (draw as usize) % director.working_solution().values.len();
                let next = match (draw >> 24) % 4 {
                    0 => None,
                    value => Some((value - 1) as usize),
                };
                director.working_solution_mut().values[entity] = next;
                draw = draw.wrapping_mul(6364136223846793005).wrapping_add(1);
            }
        } else {
            // Trial-less step: open the pooled cursor, drain its stream
            // exactly, compare to a rebuilt stream; then return the pool.
            let context = crate::heuristic::selector::move_selector::MoveStreamContext::new(
                step as u64,
                0xC0A1_E5CE_AAA0_0002 ^ (step as u64 + 1),
                None,
            );
            let mut pooled_cursor = selector.open_group(groups, &mut pool, &director, context);
            let pooled_rows = pooled_stream(&mut pooled_cursor, director.working_solution());
            pool = pooled_cursor
                .into_pooled_assignment()
                .filter(|state| state.row_count() == director.working_solution().values.len());

            let rebuilt = ScalarAssignmentState::new(binding, director.working_solution());
            if let Some(state) = &pool {
                assert_eq!(
                    state.index_snapshot(),
                    rebuilt.index_snapshot(),
                    "step {step}: maintained base diverged from a fresh rebuild"
                );
            } else {
                // Structural branch replaced the pool; the next step rebuilds
                // from the committed solution.
                pool = Some(Box::new(rebuilt));
            }
            assert!(
                !pooled_rows.is_empty() || step == 0,
                "step {step}: the assignment stream must keep offering candidates"
            );
            let rebuilt_stream = {
                let empty: Option<Box<ScalarAssignmentState>> = None;
                let mut fresh_slot = empty;
                let mut fresh_cursor =
                    selector.open_group(groups, &mut fresh_slot, &director, context);
                let rows = pooled_stream(&mut fresh_cursor, director.working_solution());
                fresh_cursor
                    .into_pooled_assignment()
                    .filter(|state| state.row_count() == director.working_solution().values.len());
                rows
            };
            assert_eq!(
                pooled_rows, rebuilt_stream,
                "step {step}: pooled stream diverged from the rebuilt stream"
            );
        }
    }
}

#[test]
fn external_change_invalidates_membership() {
    use crate::stats::choice::Ledger;
    let group = pool_group();
    let ScalarGroupBindingKind::Assignment(ref binding) = group.kind else {
        unreachable!()
    };
    let groups = std::slice::from_ref(&group);
    let selector = crate::builder::selector::GroupedScalarSelector::new(0, None, None, false);
    let plan = |values| PoolPlan {
        values,
        score: None,
    };
    let director = ScoreDirector::simple(
        plan(vec![Some(0), Some(1), None]),
        SolutionDescriptor::new("PoolPlan", TypeId::of::<PoolPlan>()),
        |p, _| p.values.len(),
    );
    let mut scope = SolverScope::new(director);
    scope.start_solving();
    let mut pool = None;
    let mut work = Ledger::new(vec![vec![selector.family_count()]], 1);
    work.protect_effects = true;
    // Same-size writes cannot be detected by the structural row-count check.
    for (step, expected) in [
        [Some(0), Some(1), None],
        [Some(2), None, Some(1)],
        [Some(1), None, Some(2)],
    ]
    .into_iter()
    .enumerate()
    {
        match step {
            1 => {
                scope.replace_working_solution_and_reinitialize(plan(expected.into()));
            }
            2 => {
                let change = crate::ClosureProblemChange::<PoolPlan, _>::new("swap rows", |d| {
                    d.working_solution_mut().values.swap(0, 2)
                });
                scope.apply_problem_changes(vec![Box::new(change)]).unwrap();
            }
            _ => {}
        }
        let solution = scope.working_solution();
        assert_eq!(solution.values, expected);
        let context =
            MoveStreamContext::default().at_generation(scope.working_solution_generation());
        let mut warm = selector.open_group(groups, &mut pool, scope.score_director(), context);
        work.start_step();
        work.meter.index_rows = 0;
        let mut stream = Vec::new();
        while let Some(id) =
            warm.pull_group(solution, &mut || false, &mut work, |_, _, _| 0, |_, _| 0)
        {
            let mov = warm.take_candidate(id);
            stream.push(
                mov.edits()
                    .iter()
                    .map(|e| (e.entity_index, e.to_value))
                    .collect::<Vec<_>>(),
            );
        }
        assert!(!stream.is_empty());
        assert_eq!(work.meter.index_rows, 3);
        pool = warm.into_pooled_assignment();
        assert_eq!(
            pool.as_ref().unwrap().index_snapshot(),
            ScalarAssignmentState::new(binding, solution).index_snapshot()
        );
        let mut cold = selector.open_group(groups, &mut None, scope.score_director(), context);
        assert_eq!(stream, pooled_stream(&mut cold, solution));
    }
}

#[test]
fn global_callback_sees_new_state_without_an_assignment_change() {
    let group = bind_pool(
        ScalarGroup::assignment(
            "pool_group",
            ScalarTarget::from_descriptor_index(0, "value"),
        )
        .with_required_entity(|p: &PoolPlan, row| p.score.is_some() && row == 2)
        .with_capacity_key(|p: &PoolPlan, row, value| {
            Some(row * 10 + value + 100 * usize::from(p.score.is_some()))
        })
        .with_sequence_key(|p: &PoolPlan, row, _| Some(row + usize::from(p.score.is_some()))),
    );
    let groups = std::slice::from_ref(&group);
    let selector = crate::builder::selector::GroupedScalarSelector::new(0, None, None, false);
    let crate::builder::ScalarGroupBindingKind::Assignment(ref binding) = group.kind else {
        unreachable!()
    };
    let mut director = ScoreDirector::simple(
        PoolPlan {
            values: vec![Some(0), Some(1), None],
            score: None,
        },
        SolutionDescriptor::new("PoolPlan", TypeId::of::<PoolPlan>()),
        |_, _| 1,
    );
    let mut pool = None;
    for score in [None, Some(SoftScore::default()), None] {
        director.working_solution_mut().score = score;
        let solution = director.working_solution();
        let mut cursor = selector.open_group(groups, &mut pool, &director, Default::default());
        let stream = pooled_stream(&mut cursor, solution);
        pool = cursor.into_pooled_assignment();
        let retained = pool.as_ref().unwrap();
        let rebuilt = ScalarAssignmentState::new(binding, solution);
        assert_eq!(retained.index_snapshot(), rebuilt.index_snapshot());
        assert_eq!(retained.is_required(2), rebuilt.is_required(2));
        let mut cold = selector.open_group(groups, &mut None, &director, Default::default());
        assert_eq!(stream, pooled_stream(&mut cold, solution));
    }
}
#[test]
fn retained_index_matches_rebuild_after_each_writer() {
    use crate::heuristic::selector::move_selector::MoveStreamContext;
    use crate::stats::choice::Ledger;
    let group = pool_group();
    let crate::builder::ScalarGroupBindingKind::Assignment(ref binding) = group.kind else {
        unreachable!()
    };
    let groups = std::slice::from_ref(&group);
    let selector = crate::builder::selector::GroupedScalarSelector::new(0, None, Some(8), false);
    for size in [4, 64, 4096] {
        let mut director = ScoreDirector::simple(
            PoolPlan {
                values: vec![Some(0); size],
                score: None,
            },
            SolutionDescriptor::new("PoolPlan", TypeId::of::<PoolPlan>()),
            |_, _| 1,
        );
        let mut pool = None;
        let mut w = Ledger::new(vec![vec![selector.family_count()]], 1);
        w.protect_effects = true;
        for (generation, expected) in [(0, size), (1, 1), (2, 2), (4, size), (5, size)] {
            let context = MoveStreamContext::default().at_generation(generation);
            let plan = director.working_solution_mut();
            plan.values[0] = Some(generation as usize % 3);
            if generation == 2 {
                plan.values[size - 1] = None;
            }
            if generation == 5 {
                plan.values[1] = Some(2);
            }
            let solution = director.working_solution();
            let mut cursor = selector.open_group(groups, &mut pool, &director, context);
            w.start_step();
            w.meter.index_rows = 0;
            cursor.pull_group(solution, &mut || false, &mut w, |_, _, _| 0, |_, _| 0);
            pool = cursor.into_pooled_assignment();
            assert_eq!(
                w.meter.index_rows, expected as u128,
                "generation {generation}"
            );
            let rebuilt = ScalarAssignmentState::new(binding, solution);
            assert_eq!(
                pool.as_ref().unwrap().index_snapshot(),
                rebuilt.index_snapshot()
            );
            w.membership.begin(context.committed_generation);
            w.membership.touch(0, 0, true);
            w.membership.touch(0, 0, true);
            if generation == 1 {
                w.membership.touch(0, size - 1, true);
            }
            if generation == 4 {
                w.membership.touch(0, 1, false);
            }
        }
    }
}
#[test]
fn retained_window_stream_matches_cold_identities_and_trial_scores() {
    use crate::heuristic::r#move::Move;
    use solverforge_core::{ConstraintRef, ImpactType};
    use solverforge_scoring::stream::collection_extract::{source, ChangeSource};
    use solverforge_scoring::IncrementalUniConstraint;
    let declaration =
        ScalarGroup::assignment("windows", ScalarTarget::from_descriptor_index(0, "worker"))
            .with_position_key(|p: &AssignmentPlan, i| {
                if p.assignments[1] == Some(2) {
                    -(i as i64)
                } else {
                    (i % 2) as i64
                }
            })
            .with_sequence_key(|p, i, _| {
                if p.assignments[1].is_none() && i % 2 == 0 {
                    None
                } else {
                    Some(i / 2 + usize::from(p.assignments[1] == Some(2)))
                }
            });
    let group = bind_test_assignment(&descriptor(), candidates, declaration);
    let groups = std::slice::from_ref(&group);
    let selector = crate::builder::selector::GroupedScalarSelector::new(0, None, Some(4096), false);
    let constraint = IncrementalUniConstraint::new(
        ConstraintRef::new("", "Avoid two"),
        ImpactType::Penalty,
        source(
            (|p: &AssignmentPlan| p.assignments.as_slice())
                as fn(&AssignmentPlan) -> &[Option<usize>],
            ChangeSource::Descriptor(0),
        ),
        |_: &AssignmentPlan, v: &Option<usize>| *v == Some(2),
        |_: &Option<usize>| SoftScore::of(1),
        false,
    );
    let mut director = ScoreDirector::new(
        AssignmentPlan {
            assignments: vec![Some(9), Some(0), Some(1), Some(2), Some(1), Some(0)],
            candidates: vec![vec![0, 1, 2]; 6],
            pinned_assignment: Some(9),
            score: None,
        },
        (constraint,),
    );
    let score = |p: &AssignmentPlan| {
        SoftScore::of(-(p.assignments.iter().filter(|&&v| v == Some(2)).count() as i64))
    };
    assert_eq!(director.calculate_score(), SoftScore::of(-1));
    let mut pool = None;
    for (generation, value) in [Some(0), Some(1), Some(2), None, Some(0)]
        .into_iter()
        .enumerate()
    {
        director.before_variable_changed(0, 1);
        director.working_solution_mut().assignments[1] = value;
        director.after_variable_changed(0, 1);
        let base = director.working_solution().assignments.clone();
        let baseline = director.calculate_score();
        assert_eq!(baseline, score(director.working_solution()));
        let context =
            MoveStreamContext::new(generation as u64, 187, None).at_generation(generation as u64);
        let mut warm = selector.open_group(groups, &mut pool, &director, context);
        let mut cold = selector.open_group(groups, &mut None, &director, context);
        let mut compound = false;
        loop {
            let id = warm.next_candidate(director.working_solution());
            assert_eq!(id, cold.next_candidate(director.working_solution()));
            let Some(id) = id else { break };
            let mov = warm.take_candidate(id);
            let reference = cold.take_candidate(id);
            assert_eq!(
                mov.candidate_trace_identity().unwrap(),
                reference.candidate_trace_identity().unwrap()
            );
            let pinned = crate::pinning::move_changes_pinned(&mov, &director);
            assert_eq!(
                pinned,
                reference.edits().iter().any(|e| e.entity_index == 0)
            );
            if pinned {
                continue;
            }
            assert!(mov.is_doable(&director));
            compound |= mov.edits().len() > 1;
            let undo = mov.do_move(&mut director);
            assert_eq!(director.working_solution().assignments[0], Some(9));
            assert_eq!(
                director.calculate_score(),
                score(director.working_solution())
            );
            mov.undo_move(&mut director, undo);
            assert_eq!(director.working_solution().assignments, base);
            assert_eq!(director.calculate_score(), baseline);
        }
        assert!(compound);
        pool = warm.into_pooled_assignment();
        assert!(pool.as_ref().unwrap().axes.is_some());
        assert!(pool.as_ref().unwrap().positions.is_some());
    }
}
