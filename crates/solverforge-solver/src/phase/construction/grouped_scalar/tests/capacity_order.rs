use super::{ScalarAssignmentBinding, ScalarAssignmentState};
use crate::builder::context::scalar::group::bind_scalar_groups;
use crate::builder::{ScalarGroupBindingKind, ScalarVariableSlot, ValueSource};
use crate::phase::control::GENERATION_POLL_INTERVAL;
use crate::planning::scalar::target::ScalarTarget;
use crate::planning::ScalarGroup;
use solverforge_core::domain::PlanningSolution;
use solverforge_core::score::SoftScore;
use std::cell::Cell;

const SIZE: usize = 4 * GENERATION_POLL_INTERVAL;

thread_local! {
    static READS: Cell<usize> = const { Cell::new(0) };
}

#[derive(Clone)]
struct Plan {
    values: Vec<Option<usize>>,
    pairs: bool,
    reverse: bool,
}

impl PlanningSolution for Plan {
    type Score = SoftScore;
    fn score(&self) -> Option<SoftScore> {
        None
    }
    fn set_score(&mut self, _: Option<SoftScore>) {}
}

fn fixture(pairs: bool) -> (ScalarAssignmentBinding<Plan>, Plan, ScalarAssignmentState) {
    let slot = ScalarVariableSlot::new(
        0,
        0,
        "Row",
        |plan: &Plan| plan.values.len(),
        "value",
        |plan, row, _| plan.values[row],
        |plan, row, _, value| plan.values[row] = value,
        ValueSource::EntitySlice {
            values_for_entity: |_, _, _| &[0],
        },
        true,
    );
    let spec = ScalarGroup::assignment("capacity", ScalarTarget::from_descriptor_index(0, "value"))
        .with_capacity_key(|plan: &Plan, row, _| Some(if plan.pairs { row / 2 } else { 0 }))
        .with_entity_order(|plan, row| {
            READS.set(READS.get() + 1);
            let rank = if plan.pairs { row / 2 } else { row } as i64;
            if plan.reverse {
                -rank
            } else {
                rank
            }
        });
    let ScalarGroupBindingKind::Assignment(binding) =
        bind_scalar_groups(vec![spec], &[slot]).remove(0).kind
    else {
        panic!("expected assignment");
    };
    let plan = Plan {
        values: vec![Some(0); if pairs { 2 * SIZE } else { SIZE }],
        pairs,
        reverse: false,
    };
    let mut state = ScalarAssignmentState::new(&binding, &plan);
    state
        .prepare_capacity_conflicts(&binding, &plan, &mut || false)
        .unwrap();
    READS.set(0);
    (binding, plan, state)
}

fn interrupt_sort(
    binding: &ScalarAssignmentBinding<Plan>,
    plan: &mut Plan,
    state: &mut ScalarAssignmentState,
) {
    plan.reverse = true;
    // The ascending input is already a heap under reversed ranks. Pass the
    // validation and heap construction reads to stop during extraction.
    let limit = plan.values.len() + 2 * SIZE + GENERATION_POLL_INTERVAL;
    assert!(state
        .prepare_capacity_conflicts(binding, plan, &mut || READS.get() >= limit)
        .is_none());
    assert!(READS.get() < limit + 2 * GENERATION_POLL_INTERVAL);
}

fn assert_partial_permutation(rows: &[usize]) {
    assert_eq!(rows.len(), SIZE);
    assert!(!rows.is_sorted());
    assert!(!rows.iter().rev().is_sorted());
    let mut seen = [false; SIZE];
    for &row in rows {
        assert!(!std::mem::replace(&mut seen[row], true));
    }
}

#[test]
fn capacity_member_sort_stops_in_place_and_retries() {
    let (binding, mut plan, mut state) = fixture(false);
    let storage = state.capacity_occupants(0).as_ptr();
    interrupt_sort(&binding, &mut plan, &mut state);
    assert_eq!(state.capacity_conflict(0).unwrap().as_ptr(), storage);
    assert_partial_permutation(state.capacity_occupants(0));
    state
        .prepare_capacity_conflicts(&binding, &plan, &mut || false)
        .unwrap();
    let members = state.capacity_conflict(0).unwrap();
    assert_eq!(members.as_ptr(), storage);
    assert!(members.iter().copied().eq((0..SIZE).rev()));
}

#[test]
fn capacity_key_sort_stops_in_place_and_retries_with_row_ties() {
    let (binding, mut plan, mut state) = fixture(true);
    let storage = state.conflict_keys.as_ref().unwrap().as_ptr();
    interrupt_sort(&binding, &mut plan, &mut state);
    let keys = state.conflict_keys.as_ref().unwrap();
    assert_eq!(keys.as_ptr(), storage);
    assert_partial_permutation(keys);
    for key in 0..SIZE {
        assert_eq!(state.capacity_occupants(key), [2 * key, 2 * key + 1]);
    }
    state
        .prepare_capacity_conflicts(&binding, &plan, &mut || false)
        .unwrap();
    assert_eq!(state.conflict_keys.as_ref().unwrap().as_ptr(), storage);
    for (pos, key) in (0..SIZE).rev().enumerate() {
        assert_eq!(
            state.capacity_conflict(pos).unwrap(),
            [2 * key, 2 * key + 1]
        );
    }
}

#[test]
fn capacity_ordered_key_validation_stops_between_chunks() {
    let (binding, plan, mut state) = fixture(true);
    let limit = plan.values.len() + GENERATION_POLL_INTERVAL;
    assert!(state
        .prepare_capacity_conflicts(&binding, &plan, &mut || READS.get() >= limit)
        .is_none());
    assert_eq!(READS.get(), limit);
    state
        .prepare_capacity_conflicts(&binding, &plan, &mut || false)
        .unwrap();
    assert!(state.conflict_keys.unwrap().into_iter().eq(0..SIZE));
}
