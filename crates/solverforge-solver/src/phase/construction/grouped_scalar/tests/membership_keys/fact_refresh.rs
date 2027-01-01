use super::*;
use crate::builder::selector::GroupedScalarSelector;
use crate::heuristic::selector::move_selector::{MoveCursor, MoveStreamContext};
use solverforge_core::domain::SolutionDescriptor;
use solverforge_scoring::ScoreDirector;
use std::any::TypeId;

#[test]
fn pooled_fact_only_changes_match_rebuilt_membership_and_position_order() {
    const CAPACITY: usize = 1;
    const SEQUENCE: usize = 2;
    const REQUIRED: usize = 3;
    const POSITION: usize = 4;
    static READS: AtomicUsize = AtomicUsize::new(0);
    let slot = ScalarVariableSlot::new(
        0,
        0,
        "Row",
        |p: &Plan| p.values.len(),
        "value",
        |p, i, _| p.values[i],
        |p, i, _, v| p.values[i] = v,
        ValueSource::CountableRange { from: 0, to: 3 },
        true,
    );
    let declaration =
        ScalarGroup::assignment("facts", ScalarTarget::from_descriptor_index(0, "value"))
            .with_capacity_key(|p: &Plan, i, v| {
                Some(i * 3 + v + 100 * usize::from(p.key_epoch == CAPACITY))
            })
            .with_sequence_key(|p, i, _| Some(i + usize::from(p.key_epoch == SEQUENCE)))
            .with_required_entity(|p, i| p.key_epoch == REQUIRED && i == 3)
            .with_position_key(|p, i| {
                if p.key_epoch == POSITION {
                    -(i as i64)
                } else {
                    i as i64
                }
            });
    let mut groups = bind_scalar_groups(vec![declaration], &[slot]);
    groups[0]
        .assignment_mut()
        .unwrap()
        .target_mut()
        .set_construction_binding_index(0);
    let selector = GroupedScalarSelector::new(0, None, Some(4096), false);
    let values = [Some(0), Some(1), Some(2), None];
    let mut director = ScoreDirector::simple(
        Plan {
            values: values.into(),
            key_epoch: 0,
            sequence_reads: &READS,
            capacity_reads: &READS,
        },
        SolutionDescriptor::new("Plan", TypeId::of::<Plan>()),
        |p, _| p.values.len(),
    );
    let mut pool = None;
    // Restore the baseline between changes so no other key can trigger a refresh.
    for (generation, epoch) in [0, CAPACITY, 0, SEQUENCE, 0, REQUIRED, 0, POSITION, 0]
        .into_iter()
        .enumerate()
    {
        director.working_solution_mut().key_epoch = epoch;
        let plan = director.working_solution();
        assert_eq!(plan.values, values);
        let context = MoveStreamContext::default().at_generation(generation as u64);
        let mut warm = selector.open_group(&groups, &mut pool, &director, context);
        let mut cold = selector.open_group(&groups, &mut None, &director, context);
        let mut count = 0;
        loop {
            let id = warm.next_candidate(plan);
            assert_eq!(id, cold.next_candidate(plan));
            let Some(id) = id else { break };
            let actual = warm.take_candidate(id);
            let expected = cold.take_candidate(id);
            assert!(actual
                .edits()
                .iter()
                .map(|e| (e.entity_index, e.to_value))
                .eq(expected
                    .edits()
                    .iter()
                    .map(|e| (e.entity_index, e.to_value))));
            count += 1;
        }
        assert!(count > 0);
        pool = warm.into_pooled_assignment();
        let fresh = cold.into_pooled_assignment();
        let retained = pool.as_deref().unwrap().as_ref().unwrap();
        let rebuilt = fresh.as_deref().unwrap().as_ref().unwrap();
        assert_eq!(retained.index_snapshot(), rebuilt.index_snapshot());
        assert_eq!(retained.rows, rebuilt.rows);
        assert_eq!(retained.required, rebuilt.required);
        assert_eq!(retained.required_count, usize::from(epoch == REQUIRED));
        let order = &retained.positions.as_ref().unwrap().entities;
        assert_eq!(order, &rebuilt.positions.as_ref().unwrap().entities);
        assert_eq!(
            order,
            if epoch == POSITION {
                &[2, 1, 0]
            } else {
                &[0, 1, 2]
            }
        );
    }
}
