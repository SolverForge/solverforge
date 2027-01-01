use super::*;

#[test]
fn placement_rekeys_untouched_rows_after_shadow_change() {
    use super::super::super::assignment_stream::{ResumeScratch, ScalarAssignmentMoveCursor};
    static READS: AtomicUsize = AtomicUsize::new(0);
    let mut plan = Plan {
        values: vec![Some(0), Some(1), None, None],
        key_epoch: 0,
        sequence_reads: &READS,
        capacity_reads: &READS,
    };
    let group = binding();
    let options = ScalarAssignmentMoveOptions::for_construction(ScalarGroupLimits::new());
    let mut cursor = ScalarAssignmentMoveCursor::required(&group, &plan, options, Vec::new());
    plan.values[2] = Some(2);
    plan.key_epoch = 1;
    VALUE_READS.with(|n| n.set(0));
    assert!(cursor.resume_after_placement(&group, &plan, &[2], 2, &mut ResumeScratch::default()));
    assert_eq!(VALUE_READS.with(std::cell::Cell::get), 1);
    let state = cursor.into_state();
    let fresh = ScalarAssignmentState::new(&group, &plan);
    assert_eq!(state.index_snapshot(), fresh.index_snapshot());
    assert_eq!(state.required, fresh.required);
}

#[test]
fn placement_rechecks_optional_rows_and_newly_assigned_suffix_keys() {
    static READS: AtomicUsize = AtomicUsize::new(0);
    let group = binding();
    let mut plan = Plan {
        values: vec![None; 128],
        key_epoch: 0,
        sequence_reads: &READS,
        capacity_reads: &READS,
    };
    let mut required = vec![true; 128];
    required[6] = false;
    let mut state = ScalarAssignmentState::retaining_required(&group, &plan, required);
    assert_eq!(state.placement_prefix, 7);
    plan.key_epoch = 1;
    plan.values[99] = Some(2);
    assert!(state.refresh_placement(&group, &plan, &[(99, Some(2))]));
    assert!(state.is_required(6));
    assert!(state.only_required());
    assert_eq!(state.placement_prefix, 100);
    plan.key_epoch = 2;
    plan.values[0] = Some(1);
    state.refresh_placement(&group, &plan, &[(0, Some(1))]);
    assert!(state.only_required());
    assert_eq!(state.recorded_sequence_key(99), Some(6));
    assert_eq!(
        state.index_snapshot(),
        ScalarAssignmentState::new(&group, &plan).index_snapshot()
    );
}

#[test]
fn requirement_only_changes_restore_the_all_required_fast_path() {
    static READS: AtomicUsize = AtomicUsize::new(0);
    let group = binding();
    let mut plan = Plan {
        values: vec![None],
        key_epoch: 0,
        sequence_reads: &READS,
        capacity_reads: &READS,
    };
    let mut state = ScalarAssignmentState::new(&group, &plan);
    for epoch in [1, 2, 3] {
        plan.key_epoch = epoch;
        state.refresh_rows(&group, &plan, [(0, None)], false);
        let fresh = ScalarAssignmentState::new(&group, &plan);
        assert_eq!(state.only_required(), epoch % 2 == 1);
        assert_eq!(state.only_required(), fresh.only_required());
        assert_eq!(state.required, fresh.required);
    }
}
