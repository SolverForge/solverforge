use super::*;
use crate::heuristic::selector::move_selector::MoveStreamContext;
use crate::phase::construction::grouped_scalar::FAMILY_COUNT;
use crate::stats::choice::Ledger;
use solverforge_core::{ConstraintRef, ImpactType};
use solverforge_scoring::stream::collection_extract::{source, ChangeSource};
use solverforge_scoring::{Director, IncrementalUniConstraint};

#[test]
fn only_committed_guided_opens_read_penalties() {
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
    let selector =
        crate::builder::selector::GroupedScalarSelector::new(group, None, Some(8), false);

    let constraint = IncrementalUniConstraint::new(
        ConstraintRef::new("", "Avoid two"),
        ImpactType::Penalty,
        source(
            (|p: &Plan| p.values.as_slice()) as fn(&Plan) -> &[Option<usize>],
            ChangeSource::Descriptor(0),
        ),
        |_: &Plan, v: &Option<usize>| *v == Some(2),
        |_: &Option<usize>| SoftScore::of(1),
        false,
    );
    let mut director = ScoreDirector::new(
        Plan {
            values: vec![Some(0), Some(0), Some(2)],
            score: None,
        },
        (constraint,),
    );
    assert_eq!(director.calculate_score(), SoftScore::of(-1));
    let mut pool = None;
    let committed = MoveStreamContext::default().at_generation(0);
    let mut work = Ledger::new(vec![vec![FAMILY_COUNT]], 1);
    for (context, adaptive, expected, reads) in [
        (committed, true, &[2usize][..], 3),
        (committed, true, &[2], 0),
        (committed.preview(), true, &[], 0),
        (committed, false, &[], 0),
        (committed.at_generation(1), true, &[], 0),
        (committed.at_generation(2), true, &[2], 3),
    ] {
        let mut cursor = selector.open_cursor_with_retained_state(&mut pool, &director, context);

        work.learn_family = adaptive;
        work.protect_effects = adaptive;
        let mut inspected = 0;
        let id = cursor
            .pull_group(
                director.working_solution(),
                &mut || false,
                &mut work,
                |descriptor, subset, rows| {
                    inspected = director.penalized_rows(descriptor, subset, rows);
                    inspected
                },
            )
            .expect("ordinary discovery remains reachable");
        assert!(cursor.candidate(id).is_some());
        assert_eq!(inspected, reads);
        pool = cursor.into_pooled_assignment();
        assert_eq!(pool.as_ref().unwrap().guide_penalties, !expected.is_empty());
        if !expected.is_empty() {
            let active = work.penalties.active(0).unwrap();
            assert_eq!(active.len(), expected.len());
            assert!(active.contains(&2));
        }
    }

    // Two commits between guided steps, with repeated notifications on one row.
    let mut revision = committed.at_generation(2).committed_generation.unwrap();
    for (row, value) in [(2, 0), (1, 2)] {
        director.before_variable_changed(0, row);
        director.working_solution_mut().values[row] = Some(value);
        director.after_variable_changed(0, row);
        work.penalties.commit(Some(revision), |index| {
            index.changed(0, row, true);
            index.changed(0, row, true);
        });
        revision = revision.checked_add(1).unwrap();
        assert!(work.penalties.active(0).is_none());
    }
    let reads = work
        .penalties
        .refresh(revision, 0, |descriptor, subset, rows| {
            assert_eq!(subset.unwrap(), [1, 2]);
            director.penalized_rows(descriptor, subset, rows)
        });
    assert_eq!(reads, 2);
    let active = work.penalties.active(0).unwrap();
    assert_eq!(active.len(), 1);
    assert!(active.contains(&1));
    // A list write can invalidate scalar shadows beyond its owner.
    work.penalties
        .commit(Some(revision), |index| index.changed(1, 0, false));
    assert!(work.penalties.active(0).is_none());
    assert_eq!(
        work.penalties.refresh(
            revision.checked_add(1).unwrap(),
            0,
            |descriptor, subset, rows| {
                assert!(subset.is_none());
                director.penalized_rows(descriptor, subset, rows)
            }
        ),
        3
    );
}
