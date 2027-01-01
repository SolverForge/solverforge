use super::*;
use crate::builder::context::scalar::group::bind_scalar_groups;
use crate::builder::{ScalarGroupBindingKind, ScalarVariableSlot, ValueSource};
use crate::planning::scalar::target::ScalarTarget;
use crate::planning::{ScalarGroup, ScalarGroupLimits};
use solverforge_core::score::SoftScore;

use crate::heuristic::selector::move_selector::MoveCursor;
use solverforge_core::domain::SolutionDescriptor;
use solverforge_scoring::ScoreDirector;
use std::any::TypeId;
use std::sync::atomic::{AtomicUsize, Ordering};

static CLONES: AtomicUsize = AtomicUsize::new(0);

struct Plan {
    values: Vec<Option<usize>>,
    score: Option<SoftScore>,
}

impl Clone for Plan {
    fn clone(&self) -> Self {
        CLONES.fetch_add(1, Ordering::Relaxed);
        Self {
            values: self.values.clone(),
            score: self.score,
        }
    }
}

fn fixture(name: &'static str) -> (ScalarAssignmentBinding<Plan>, Plan) {
    fixture_with(name, |s| s)
}

fn fixture_with(
    name: &'static str,
    configure: impl FnOnce(ScalarGroup<Plan>) -> ScalarGroup<Plan>,
) -> (ScalarAssignmentBinding<Plan>, Plan) {
    let slot = ScalarVariableSlot::new(
        0,
        0,
        "Row",
        |plan: &Plan| plan.values.len(),
        "value",
        |plan, entity, _| plan.values[entity],
        |plan, entity, _, value| plan.values[entity] = value,
        ValueSource::EntitySlice {
            values_for_entity: |_, _, _| &[0, 1, 2, 3],
        },
        true,
    );
    let spec = ScalarGroup::assignment(name, ScalarTarget::from_descriptor_index(0, "value"))
        .with_sequence_key(|_: &Plan, row, _| Some(row));
    let mut group = bind_scalar_groups(vec![configure(spec)], &[slot]).remove(0);
    group
        .assignment_mut()
        .expect("assignment binding")
        .target_mut()
        .set_construction_binding_index(0);
    let ScalarGroupBindingKind::Assignment(binding) = group.kind else {
        panic!("expected assignment");
    };
    let plan = Plan {
        values: vec![Some(0), Some(0), None, Some(2), Some(3), Some(2)],
        score: None,
    };

    (binding, plan)
}

#[test]
fn capacity_open_stops_on_many_keys_or_one_crowded_key() {
    let (binding, mut plan) = fixture_with("capacity", |s| {
        s.with_capacity_key(|_, _, value| Some(value))
    });
    let options =
        ScalarAssignmentMoveOptions::for_selector(ScalarGroupLimits::new(), None, usize::MAX, 0);
    let family = AssignmentMoveFamily::Capacity;
    for width in [1, 2, 1024] {
        plan.values = (0..1024).map(|i| Some(i / width)).collect();
        let state = ScalarAssignmentState::new(&binding, &plan);
        let mut cursor = ScalarAssignmentMoveCursor::<_, false>::from_family_range_with_state(
            options, family, family, false, state,
        );
        let before = cursor.state.index_snapshot();
        let mut polls = 0;
        let mut stop = || {
            polls += 1;
            polls >= 3
        };
        assert!(
            cursor
                .open_family_cursor(&binding, &plan, family, options, &mut stop, &mut ())
                .is_none(),
            "width={width}"
        );
        assert_eq!(polls, 3);
        assert_eq!(cursor.state.index_snapshot(), before);
        assert!(cursor
            .open_family_cursor(&binding, &plan, family, options, &mut || false, &mut ())
            .is_some());
    }
}

#[test]
fn grouped_activation_and_pulls_lend_the_solution_without_cloning() {
    let slot = ScalarVariableSlot::new(
        0,
        0,
        "Row",
        |plan: &Plan| plan.values.len(),
        "value",
        |plan, entity, _| plan.values[entity],
        |plan, entity, _, value| plan.values[entity] = value,
        ValueSource::EntitySlice {
            values_for_entity: |_, _, _| &[1],
        },
        true,
    );
    let mut group = bind_scalar_groups(
        vec![ScalarGroup::assignment(
            "assignment",
            ScalarTarget::from_descriptor_index(0, "value"),
        )
        .with_required_entity(|_: &Plan, _| true)],
        &[slot],
    )
    .remove(0);
    group
        .assignment_mut()
        .expect("assignment binding")
        .target_mut()
        .set_construction_binding_index(0);
    let placer = super::super::placer::ScalarGroupPlacer::new(
        0,
        &group,
        &[],
        ScalarGroupLimits::new(),
        solverforge_config::ConstructionHeuristicType::FirstFit,
        solverforge_config::ConstructionObligation::AssignWhenCandidateExists,
        true,
    );
    let plan = Plan {
        values: vec![None],
        score: None,
    };
    let descriptor = SolutionDescriptor::new("Plan", TypeId::of::<Plan>());
    let director = ScoreDirector::simple(plan, descriptor, |_, _| 1);
    CLONES.store(0, Ordering::Relaxed);
    use crate::phase::construction::{EntityPlacer, EntityPlacerCursor};
    let mut construction = placer.open_cursor(&director);
    let mut placement = construction
        .next_placement(&director, |_| false, || false)
        .expect("required placement");
    placement.candidates_mut().assert_borrows(&group);
    let id = placement
        .candidates_mut()
        .next_candidate(director.working_solution())
        .expect("placement candidate");
    assert!(placement.candidates_mut().candidate(id).is_some());
    assert_eq!(
        CLONES.load(Ordering::Relaxed),
        0,
        "construction must lend too"
    );
    assert_eq!(director.working_solution().values, vec![None]);
    let groups = std::slice::from_ref(&group);
    let selector = crate::builder::selector::GroupedScalarSelector::new(0, None, Some(8), false);
    let mut cursor = selector.open_group(groups, &mut None, &director, Default::default());
    assert_eq!(
        CLONES.load(Ordering::Relaxed),
        0,
        "opening must lend, not snapshot"
    );
    let id = cursor
        .next_candidate(director.working_solution())
        .expect("required candidate");
    assert!(cursor.candidate(id).is_some());
    assert_eq!(
        CLONES.load(Ordering::Relaxed),
        0,
        "activation and generation must lend"
    );
    assert_eq!(director.working_solution().values, vec![None]);
}

impl PlanningSolution for Plan {
    type Score = SoftScore;

    fn score(&self) -> Option<SoftScore> {
        self.score
    }

    fn set_score(&mut self, score: Option<SoftScore>) {
        self.score = score;
    }
}

#[test]
fn required_only_pulls_do_not_build_the_value_sequence_index() {
    let slot = ScalarVariableSlot::new(
        0,
        0,
        "Row",
        |plan: &Plan| plan.values.len(),
        "value",
        |plan, entity, _| plan.values[entity],
        |plan, entity, _, value| plan.values[entity] = value,
        ValueSource::EntitySlice {
            values_for_entity: |_, _, _| &[1],
        },
        true,
    );
    let mut groups = bind_scalar_groups(
        vec![ScalarGroup::assignment(
            "assignment",
            ScalarTarget::from_descriptor_index(0, "value"),
        )
        .with_required_entity(|_: &Plan, _| true)],
        &[slot],
    );
    let ScalarGroupBindingKind::Assignment(binding) = groups.remove(0).kind else {
        panic!("expected assignment binding");
    };
    let solution = Plan {
        values: vec![Some(0), None],
        score: None,
    };
    let mut cursor = ScalarAssignmentMoveCursor::required(
        &binding,
        &solution,
        ScalarAssignmentMoveOptions::for_construction(ScalarGroupLimits::new()),
        Vec::new(),
    );
    assert!(cursor.index_cache.is_none());
    assert!(cursor
        .next_move_with_control(&binding, &solution, &mut || false)
        .is_some());
    assert!(
        cursor.index_cache.is_none(),
        "required-only pulls must not build an unused value-sequence index"
    );
}

#[test]
fn pooled_activation_does_not_build_a_discarded_assignment_state() {
    static READS: AtomicUsize = AtomicUsize::new(0);
    let slot = ScalarVariableSlot::new(
        0,
        0,
        "Row",
        |plan: &Plan| plan.values.len(),
        "value",
        |plan, entity, _| plan.values[entity],
        |plan, entity, _, value| plan.values[entity] = value,
        ValueSource::EntitySlice {
            values_for_entity: |_, _, _| &[1],
        },
        true,
    );
    let mut group = bind_scalar_groups(
        vec![ScalarGroup::assignment(
            "assignment",
            ScalarTarget::from_descriptor_index(0, "value"),
        )
        .with_required_entity(|_: &Plan, _| {
            READS.fetch_add(1, Ordering::Relaxed);
            true
        })],
        &[slot],
    )
    .remove(0);
    group
        .assignment_mut()
        .expect("assignment binding")
        .target_mut()
        .set_construction_binding_index(0);
    let groups = std::slice::from_ref(&group);
    let selector = crate::builder::selector::GroupedScalarSelector::new(0, None, Some(8), false);
    let director = ScoreDirector::simple(
        Plan {
            values: vec![None; 8],
            score: None,
        },
        SolutionDescriptor::new("Plan", TypeId::of::<Plan>()),
        |_, _| 1,
    );
    let mut pool = None;
    let committed =
        crate::heuristic::selector::move_selector::MoveStreamContext::default().at_generation(0);
    for (context, expected) in [
        (committed, 8),
        (committed, 0),
        (committed.at_generation(1), 8),
        (committed.preview(), 8),
        (committed, 8),
    ] {
        let mut cursor = selector.open_group(groups, &mut pool, &director, context);
        let id = cursor.next_candidate(director.working_solution()).unwrap();
        assert_eq!(union_edit_rows(&cursor.take_candidate(id)), [(0, Some(1))]);
        pool = cursor.into_pooled_assignment();
        assert!(pool.is_some());
        assert_eq!(READS.swap(0, Ordering::Relaxed), expected);
    }
}

#[test]
fn reassignment_prices_each_assigned_row_once_and_rotates_ties() {
    static KEYS: AtomicUsize = AtomicUsize::new(0);
    let slot = ScalarVariableSlot::new(
        0,
        0,
        "Row",
        |plan: &Plan| plan.values.len(),
        "value",
        |plan, entity, _| plan.values[entity],
        |plan, entity, _, value| plan.values[entity] = value,
        ValueSource::EntitySlice {
            values_for_entity: |_, _, _| &[1],
        },
        true,
    );
    let mut group = bind_scalar_groups(
        vec![ScalarGroup::assignment(
            "assignment",
            ScalarTarget::from_descriptor_index(0, "value"),
        )
        .with_sequence_key(|_: &Plan, row, _| Some(row))
        .with_entity_order(|_, row| {
            KEYS.fetch_add(1, Ordering::Relaxed);
            if row == 5 {
                i64::MIN
            } else {
                0
            }
        })],
        &[slot],
    )
    .remove(0);
    group
        .assignment_mut()
        .expect("assignment binding")
        .target_mut()
        .set_construction_binding_index(0);
    let ScalarGroupBindingKind::Assignment(binding) = group.kind else {
        panic!("expected assignment");
    };
    let plan = Plan {
        values: vec![Some(0), Some(0), None, Some(2), Some(3), Some(2)],
        score: None,
    };
    let options = ScalarAssignmentMoveOptions::for_selector(ScalarGroupLimits::new(), None, 16, 0);
    let mut cursor = ScalarAssignmentMoveCursor::new(&binding, &plan, options);
    let mut storage = None;
    for offset in [0, 1, 4, 5, usize::MAX] {
        let mut expected = [0, 1, 5, 3, 4];
        expected.rotate_left(offset % 5);
        let mut work = crate::stats::choice::Ledger::new(vec![vec![0]], 1);
        cursor.state.guide_penalties = false;
        if offset == 4 || offset == usize::MAX {
            cursor.state.guide_penalties = true;
            work.penalties
                .refresh(std::num::NonZeroU64::MIN, 0, |_, _, rows| {
                    rows.extend([2, 3]); // 2 is unassigned and ineligible.
                    6
                });
            let first = expected.iter().position(|&i| i == 3).unwrap();
            expected[..=first].rotate_right(1);
        }
        KEYS.store(0, Ordering::Relaxed);
        let mut family = cursor
            .open_family_cursor(
                &binding,
                &plan,
                AssignmentMoveFamily::Reassignment,
                ScalarAssignmentMoveOptions {
                    entity_offset: offset,
                    ..options
                },
                &mut || false,
                &mut work,
            )
            .unwrap();
        let mut edits = Vec::new();
        while let Some(mov) = next_family_move::<false, _, _>(
            &mut family,
            None,
            &binding,
            &plan,
            &mut cursor.state,
            &mut cursor.edit_scratch,
            &mut || false,
        ) {
            edits.push(union_edit_rows(&mov));
        }
        assert_eq!(edits, expected.map(|row| vec![(row, Some(1))]));
        assert_eq!(KEYS.load(Ordering::Relaxed), 5);
        assert_eq!(work.meter.pressure_keys, 5);
        assert!(work.meter.comparisons > 0);
        let current = cursor.state.pressure_storage();
        assert!(current.1 >= 5);
        assert_eq!(*storage.get_or_insert(current), current);
    }
}

fn union_edit_rows(
    mov: &crate::heuristic::r#move::CompoundScalarMove<Plan>,
) -> Vec<(usize, Option<usize>)> {
    mov.edits()
        .iter()
        .map(|edit| (edit.entity_index, edit.to_value))
        .collect()
}

#[test]
fn grouped_ls_cursor_reactivates_from_committed_state_between_steps() {
    let slot = ScalarVariableSlot::new(
        0,
        0,
        "Row",
        |plan: &Plan| plan.values.len(),
        "value",
        |plan, entity, _| plan.values[entity],
        |plan, entity, _, value| plan.values[entity] = value,
        ValueSource::EntitySlice {
            values_for_entity: |_, _, _| &[1],
        },
        true,
    );
    let mut group = bind_scalar_groups(
        vec![ScalarGroup::assignment(
            "assignment",
            ScalarTarget::from_descriptor_index(0, "value"),
        )
        .with_required_entity(|_: &Plan, entity| entity % 2 == 0)],
        &[slot],
    )
    .remove(0);
    group
        .assignment_mut()
        .expect("assignment binding")
        .target_mut()
        .set_construction_binding_index(0);
    let groups = std::slice::from_ref(&group);
    let selector = crate::builder::selector::GroupedScalarSelector::new(0, None, Some(8), false);
    // Two rows: even (required, unassigned), odd (optional, already assigned).
    let mut director = ScoreDirector::simple(
        Plan {
            values: vec![None, Some(1)],
            score: None,
        },
        SolutionDescriptor::new("Plan", TypeId::of::<Plan>()),
        |_, _| 1,
    );

    let mut first = Vec::new();
    let mut first_cursor = selector.open_group(groups, &mut None, &director, Default::default());
    while let Some(id) = first_cursor.next_candidate(director.working_solution()) {
        first.push(union_edit_rows(&first_cursor.take_candidate(id)));
    }
    assert!(
        first
            .iter()
            .flatten()
            .any(|(entity, to_value)| *entity == 0 && *to_value == Some(1)),
        "required row 0 must be offered while it is unassigned"
    );

    // Commit a step: the required row's assignment lands through the funnel.
    // The step loop drops the step cursor first; the reopened step-2 cursor
    // must therefore re-derive its view from the committed working solution.
    director.working_solution_mut().values[0] = Some(1);

    let mut second = Vec::new();
    let mut second_cursor = selector.open_group(groups, &mut None, &director, Default::default());
    while let Some(id) = second_cursor.next_candidate(director.working_solution()) {
        second.push(union_edit_rows(&second_cursor.take_candidate(id)));
    }

    // A stale activation (built before the commit) would still offer the
    // required re-fill of row 0 from None. Only the committed baseline can
    // remove that chain.
    assert!(
        second
            .iter()
            .flatten()
            .all(|(entity, to_value)| !(*entity == 0 && *to_value == Some(1))),
        "the reactivated cursor must not refill the already-committed row: {second:?}"
    );
}
#[path = "index_laziness/discovery.rs"]
mod discovery;
#[path = "index_laziness/families.rs"]
mod families;
#[path = "index_laziness/guidance.rs"]
mod guidance;
#[path = "index_laziness/rematch.rs"]
mod rematch;
