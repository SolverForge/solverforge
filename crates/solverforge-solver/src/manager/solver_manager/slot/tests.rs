use solverforge_core::score::SoftScore;

use super::*;
use crate::test_utils::TestSolution;

const JOB_ID: usize = 5;

#[test]
fn undelivered_events_advance_the_sequence_without_metadata() {
    let slot = JobSlot::<TestSolution>::new();
    let (sender, receiver) = mpsc::unbounded_channel();
    assert!(slot.try_initialize(&mut Some(sender)));

    slot.with_publication(|sender, record| {
        assert_eq!(sender.as_ref().unwrap().strong_count(), 1);
        let (_, metadata) = record
            .next_event(sender, JOB_ID, SolverLifecycleState::Solving, None)
            .expect("a live receiver gets metadata");
        assert_eq!(metadata.event_sequence, 1);
    });
    drop(receiver);
    slot.with_publication(|sender, record| {
        assert!(sender.is_none());
        assert!(record
            .next_event(sender, JOB_ID, SolverLifecycleState::Solving, None)
            .is_none());
        assert_eq!(record.event_sequence, 2);
    });
}

#[test]
fn cancelling_a_returned_solve_leaves_a_terminal_job_unchanged() {
    let slot = JobSlot::<TestSolution>::new();
    let (sender, mut events) = mpsc::unbounded_channel();
    assert!(slot.try_initialize(&mut Some(sender)));
    slot.record.lock().unwrap().best_score = Some(SoftScore::of(4));

    slot.cancel_returned_solve(JOB_ID);
    slot.cancel_returned_solve(JOB_ID);

    let SolverEvent::Cancelled { metadata } = events.try_recv().unwrap() else {
        panic!("expected a cancelled event");
    };
    assert_eq!(metadata.job_id, JOB_ID);
    assert_eq!(metadata.event_sequence, 1);
    assert_eq!(metadata.best_score, Some(SoftScore::of(4)));
    assert!(events.try_recv().is_err());
    assert_eq!(slot.record.lock().unwrap().event_sequence, 1);
}
