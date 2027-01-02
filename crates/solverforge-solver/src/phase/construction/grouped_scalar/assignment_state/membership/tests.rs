use super::*;
use crate::builder::context::scalar::group::bind_scalar_groups;
use crate::builder::{ScalarGroupBindingKind, ScalarVariableSlot, ValueSource};
use crate::planning::scalar::target::ScalarTarget;
use crate::planning::ScalarGroup;
use solverforge_core::domain::PlanningSolution;
use solverforge_core::score::SoftScore;

#[derive(Clone)]
struct Plan([Option<usize>; 4]);

impl PlanningSolution for Plan {
    type Score = SoftScore;
    fn score(&self) -> Option<SoftScore> {
        None
    }
    fn set_score(&mut self, _: Option<SoftScore>) {}
}

#[test]
fn unchanged_capacity_keeps_conflict_keys_but_rechecks_global_order() {
    let slot = row_slot();
    let spec = ScalarGroup::assignment("pairs", ScalarTarget::from_descriptor_index(0, "value"))
        .with_capacity_key(|_: &Plan, i, _| Some(i / 2))
        .with_entity_order(|p, i| {
            if p.0[0] == Some(1) {
                -(i as i64)
            } else {
                i as i64
            }
        });
    let ScalarGroupBindingKind::Assignment(group) =
        bind_scalar_groups(vec![spec], &[slot]).remove(0).kind
    else {
        unreachable!()
    };
    let mut plan = Plan([Some(0); 4]);
    let mut state = ScalarAssignmentState::new(&group, &plan);
    state
        .prepare_capacity_conflicts(&group, &plan, &mut || false)
        .unwrap();
    plan.0[0] = Some(1);
    state.refresh_placement(&group, &plan, &[(0, Some(1))]);
    assert_eq!(state.capacity_conflict(0).unwrap(), [0, 1]);
    assert_eq!(state.capacity_conflict(1).unwrap(), [2, 3]);
    state
        .prepare_capacity_conflicts(&group, &plan, &mut || false)
        .unwrap();
    assert_eq!(state.capacity_conflict(0).unwrap(), [3, 2]);
    assert_eq!(state.capacity_conflict(1).unwrap(), [1, 0]);
    plan.0[0] = None;
    state.refresh_placement(&group, &plan, &[(0, None)]);
    assert!(state.capacity_conflict(0).is_none());
}

fn row_slot() -> ScalarVariableSlot<Plan> {
    ScalarVariableSlot::new(
        0,
        0,
        "Row",
        |p: &Plan| p.0.len(),
        "value",
        |p, i, _| p.0[i],
        |p, i, _, v| p.0[i] = v,
        ValueSource::CountableRange { from: 0, to: 2 },
        true,
    )
}

#[test]
fn metadata_only_updates_preserve_sequence_runs_until_rekeyed() {
    let slot = row_slot();
    let spec = ScalarGroup::assignment("runs", ScalarTarget::from_descriptor_index(0, "value"))
        .with_capacity_key(|p: &Plan, i, _| Some(if i == 1 && p.0[3].is_some() { 4 } else { i }))
        .with_required_entity(|p, i| i == 1 && p.0[3] == Some(1))
        .with_sequence_key(|_, i, _| (i < 3).then_some(i));
    let ScalarGroupBindingKind::Assignment(group) =
        bind_scalar_groups(vec![spec], &[slot]).remove(0).kind
    else {
        unreachable!()
    };
    let mut plan = Plan([Some(0), Some(0), Some(0), None]);
    let mut state = ScalarAssignmentState::new(&group, &plan);
    let mut work = crate::stats::choice::Ledger::new(vec![vec![0]], 1);
    state
        .assigned_by_pressure(&group, &plan, false, &mut work, &mut || false)
        .unwrap();
    assert_eq!(&state.run_lengths[..3], &[3; 3]);
    for value in [Some(0), Some(1)] {
        plan.0[3] = value;
        state.refresh_rows(&group, &plan, [(1, Some(0)), (3, value)], false);
        assert_eq!(state.rows[1].capacity(), Some(4));
        assert_eq!(state.is_required(1), value == Some(1));
        work.meter.probes = 0;
        let order = state
            .assigned_by_pressure(&group, &plan, true, &mut work, &mut || false)
            .unwrap();
        assert_eq!(work.meter.probes, 0);
        let mut rebuilt = ScalarAssignmentState::new(&group, &plan);
        assert_eq!(
            order,
            rebuilt
                .assigned_by_pressure(&group, &plan, true, &mut work, &mut || false)
                .unwrap()
        );
    }
    plan.0[1] = Some(1);
    state.refresh_rows(&group, &plan, [(1, Some(1))], false);
    assert_eq!(&state.run_lengths[..3], &[0; 3]);
    assert_eq!(state.assigned_count(0), 2);
    assert_eq!(state.assigned_count(1), 2);
}

#[test]
fn index_members_keep_their_order_through_trial_commit_and_undo() {
    let slot = row_slot();
    let spec = ScalarGroup::assignment("members", ScalarTarget::from_descriptor_index(0, "value"))
        .with_capacity_key(|_: &Plan, _, value| Some(value))
        .with_sequence_key(|_, i, _| Some(i / 2));
    let ScalarGroupBindingKind::Assignment(group) =
        bind_scalar_groups(vec![spec], &[slot]).remove(0).kind
    else {
        unreachable!()
    };
    let mut plan = Plan([Some(0), Some(0), Some(0), None]);
    let mut state = ScalarAssignmentState::new(&group, &plan);
    let before = state.index_snapshot();
    assert_eq!(state.capacity_occupants(0), [0, 1, 2]);
    assert_eq!(state.sequence_members(0, 0), [0, 1]);
    assert_eq!(state.sequence_members(0, 1), [2]);

    for (value, feasible) in [(0, false), (1, true)] {
        assert_eq!(
            state.assignment_feasible_after_edits(&group, &plan, &[(3, Some(value))]),
            feasible
        );
        assert_eq!(state.index_snapshot(), before);
    }

    plan.0[0] = Some(1);
    state.refresh_rows(&group, &plan, [(0, Some(1))], false);
    assert_eq!(state.capacity_occupants(0), [1, 2]);
    assert_eq!(state.capacity_occupants(1), [0]);
    assert_eq!(state.sequence_members(0, 0), [1]);
    assert_eq!(state.sequence_members(1, 0), [0]);
    let committed = state.index_snapshot();
    assert_ne!(committed, before);
    assert_eq!(
        committed,
        ScalarAssignmentState::new(&group, &plan).index_snapshot()
    );

    // Row 0 returns ahead of the members that stayed.
    plan.0[0] = Some(0);
    state.refresh_rows(&group, &plan, [(0, Some(0))], false);
    assert_eq!(state.capacity_occupants(0), [0, 1, 2]);
    assert_eq!(state.sequence_members(0, 0), [0, 1]);
    assert_eq!(state.index_snapshot(), before);
}
