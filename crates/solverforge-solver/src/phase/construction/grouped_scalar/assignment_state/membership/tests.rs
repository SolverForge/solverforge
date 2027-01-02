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
    let slot = ScalarVariableSlot::new(
        0,
        0,
        "Row",
        |p: &Plan| p.0.len(),
        "value",
        |p, i, _| p.0[i],
        |p, i, _, v| p.0[i] = v,
        ValueSource::CountableRange { from: 0, to: 2 },
        true,
    );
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
