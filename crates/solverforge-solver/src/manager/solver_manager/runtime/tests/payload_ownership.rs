use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use solverforge_core::domain::PlanningSolution;
use solverforge_core::score::SoftScore;
use tokio::sync::mpsc::{self, UnboundedReceiver};

use super::super::{panic_payload_to_string, SolverPanicPayload, SolverRuntime};
use crate::manager::solver_manager::slot::{
    JobSlot, CONTROL_PAUSE, SLOT_PAUSED, SLOT_PAUSE_REQUESTED,
};
use crate::manager::{SolverEvent, SolverLifecycleState, SolverTerminalReason};
use crate::stats::{
    CandidateTraceExecutionPolicy, CandidateTraceHeader, CandidateTracePhasePlan,
    CandidateTraceTelemetry, SolverTelemetry,
};

const JOB_ID: usize = 3;
/// Spare capacity survives a move and is lost by a clone of an empty `Vec`.
const SPARE: usize = 16;

#[derive(Debug)]
struct CountedSolution {
    value: i64,
    clones: &'static AtomicUsize,
}

impl Clone for CountedSolution {
    fn clone(&self) -> Self {
        self.clones.fetch_add(1, Ordering::SeqCst);
        Self {
            value: self.value,
            clones: self.clones,
        }
    }
}

impl PlanningSolution for CountedSolution {
    type Score = SoftScore;

    fn score(&self) -> Option<Self::Score> {
        Some(SoftScore::of(self.value))
    }

    fn set_score(&mut self, _score: Option<Self::Score>) {}
}

struct Job {
    slot: &'static JobSlot<CountedSolution>,
    runtime: SolverRuntime<CountedSolution>,
    events: UnboundedReceiver<SolverEvent<CountedSolution>>,
    clones: &'static AtomicUsize,
}

impl Job {
    fn new() -> Self {
        let slot: &'static JobSlot<CountedSolution> = Box::leak(Box::new(JobSlot::new()));
        let (sender, events) = mpsc::unbounded_channel();
        assert!(slot.try_initialize(sender));
        Self {
            slot,
            runtime: SolverRuntime::new(JOB_ID, slot),
            events,
            clones: Box::leak(Box::new(AtomicUsize::new(0))),
        }
    }

    fn solution(&self, value: i64) -> CountedSolution {
        CountedSolution {
            value,
            clones: self.clones,
        }
    }

    fn clones(&self) -> usize {
        self.clones.load(Ordering::SeqCst)
    }

    fn request_pause(&self) {
        self.slot
            .state
            .store(SLOT_PAUSE_REQUESTED, Ordering::SeqCst);
        self.slot.control.fetch_or(CONTROL_PAUSE, Ordering::SeqCst);
    }

    fn wait_until_paused(&self) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while self.slot.state.load(Ordering::Acquire) != SLOT_PAUSED {
            assert!(Instant::now() < deadline, "pause did not settle");
            thread::yield_now();
        }
    }
}

fn telemetry(step_count: u64) -> SolverTelemetry {
    SolverTelemetry {
        step_count,
        selector_telemetry: Vec::with_capacity(SPARE),
        ..SolverTelemetry::default()
    }
}

fn traced_telemetry(step_count: u64) -> SolverTelemetry {
    let mut trace = CandidateTraceTelemetry::new(
        CandidateTraceHeader::new(
            String::new(),
            CandidateTraceExecutionPolicy::known(
                "test.execution_policy",
                std::iter::empty::<(String, String)>(),
            ),
            CandidateTracePhasePlan::opaque("test.phase_plan"),
            None,
        ),
        SPARE,
    );
    trace.pulls.reserve(SPARE);
    SolverTelemetry {
        candidate_trace: Some(trace),
        ..telemetry(step_count)
    }
}

fn complete(job: &Job, value: i64, telemetry: SolverTelemetry) {
    job.runtime.emit_completed(
        job.solution(value),
        Some(SoftScore::of(value)),
        SoftScore::of(value),
        telemetry,
        SolverTerminalReason::Completed,
    );
}

#[test]
fn best_solution_is_copied_once_for_the_snapshot_and_the_event() {
    let mut job = Job::new();
    job.runtime.emit_best_solution(
        job.solution(7),
        Some(SoftScore::of(6)),
        SoftScore::of(7),
        telemetry(4),
    );

    assert_eq!(job.clones(), 1);
    let SolverEvent::BestSolution { metadata, solution } = job.events.try_recv().unwrap() else {
        panic!("expected a best-solution event");
    };
    assert_eq!(solution.value, 7);
    assert_eq!(metadata.job_id, JOB_ID);
    assert_eq!(metadata.event_sequence, 1);
    assert_eq!(metadata.snapshot_revision, Some(1));
    assert_eq!(metadata.current_score, Some(SoftScore::of(6)));
    assert_eq!(metadata.best_score, Some(SoftScore::of(7)));
    assert_eq!(metadata.telemetry.step_count, 4);

    let record = job.slot.record.lock().unwrap();
    assert_eq!(record.snapshots.len(), 1);
    assert_eq!(record.snapshots[0].solution.value, 7);
    assert_eq!(record.snapshots[0].telemetry, metadata.telemetry);
    assert_eq!(record.telemetry, metadata.telemetry);
}

#[test]
fn solutions_are_moved_into_snapshots_once_the_receiver_is_gone() {
    let mut job = Job::new();
    job.events.close();
    job.runtime.emit_best_solution(
        job.solution(7),
        Some(SoftScore::of(7)),
        SoftScore::of(7),
        telemetry(1),
    );
    complete(&job, 8, telemetry(2));

    assert_eq!(job.clones(), 0);
    assert!(job.events.try_recv().is_err());
    let record = job.slot.record.lock().unwrap();
    assert_eq!(record.event_sequence, 2);
    assert_eq!(record.latest_snapshot_revision, Some(2));
    let retained: Vec<_> = record
        .snapshots
        .iter()
        .map(|snapshot| (snapshot.snapshot_revision, snapshot.solution.value))
        .collect();
    assert_eq!(retained, [(1, 7), (2, 8)]);
}

#[test]
fn completion_copies_the_solution_once_and_moves_telemetry_and_trace() {
    let mut job = Job::new();
    complete(&job, 9, traced_telemetry(5));

    assert_eq!(job.clones(), 1);
    let SolverEvent::Completed { metadata, solution } = job.events.try_recv().unwrap() else {
        panic!("expected a completed event");
    };
    assert_eq!(solution.value, 9);
    assert_eq!(metadata.event_sequence, 1);
    assert_eq!(metadata.snapshot_revision, Some(1));
    assert_eq!(metadata.lifecycle_state, SolverLifecycleState::Completed);
    assert_eq!(
        metadata.terminal_reason,
        Some(SolverTerminalReason::Completed)
    );
    assert_eq!(metadata.telemetry.step_count, 5);
    assert!(metadata.telemetry.candidate_trace.is_none());

    let record = job.slot.record.lock().unwrap();
    assert_eq!(record.snapshots[0].solution.value, 9);
    assert_eq!(record.snapshots[0].telemetry, metadata.telemetry);
    assert!(record.telemetry.selector_telemetry.capacity() >= SPARE);
    let trace = record.candidate_trace_detail.as_ref().unwrap();
    assert!(trace.pulls.capacity() >= SPARE);
}

#[test]
fn completion_deferred_by_cancel_moves_telemetry_without_copying_the_solution() {
    let mut job = Job::new();
    job.slot.terminate.store(true, Ordering::SeqCst);
    complete(&job, 9, traced_telemetry(5));

    assert_eq!(job.clones(), 0);
    let SolverEvent::Cancelled { metadata } = job.events.try_recv().unwrap() else {
        panic!("expected a cancelled event");
    };
    assert_eq!(metadata.event_sequence, 1);
    assert_eq!(metadata.telemetry.step_count, 5);
    let record = job.slot.record.lock().unwrap();
    assert!(record.snapshots.is_empty());
    assert!(record.telemetry.selector_telemetry.capacity() >= SPARE);
    let trace = record.candidate_trace_detail.as_ref().unwrap();
    assert!(trace.pulls.capacity() >= SPARE);
}

#[test]
fn completion_copies_nothing_for_a_pause_that_cannot_settle() {
    let mut job = Job::new();
    // A cancel landing after the deferral leaves the pause state behind with
    // the pause request already cleared.
    job.slot.state.store(SLOT_PAUSE_REQUESTED, Ordering::SeqCst);
    thread::scope(|scope| {
        scope.spawn(|| complete(&job, 9, telemetry(5)));
        thread::sleep(Duration::from_millis(5));
        job.slot.terminate.store(true, Ordering::SeqCst);
    });

    assert_eq!(job.clones(), 0);
    assert!(matches!(
        job.events.try_recv(),
        Ok(SolverEvent::Cancelled { .. })
    ));
    assert!(job.slot.record.lock().unwrap().snapshots.is_empty());
}

#[test]
fn completion_after_a_pause_keeps_both_snapshots_and_the_event_order() {
    let mut job = Job::new();
    job.request_pause();
    thread::scope(|scope| {
        scope.spawn(|| complete(&job, 9, traced_telemetry(5)));
        job.wait_until_paused();
        // Asserted after the wake, so a failure cannot leave the worker parked.
        let paused = {
            let record = job.slot.record.lock().unwrap();
            (
                record.checkpoint_available,
                record.telemetry.step_count,
                record.candidate_trace_detail.is_some(),
            )
        };
        job.slot.clear_pause_and_wake();
        assert_eq!(paused, (true, 5, true));
    });

    // One copy for the pause snapshot, one for the completed event.
    assert_eq!(job.clones(), 2);
    let mut states = Vec::new();
    while let Ok(event) = job.events.try_recv() {
        let metadata = event.metadata();
        assert_eq!(metadata.telemetry.step_count, 5);
        states.push((
            metadata.event_sequence,
            metadata.lifecycle_state,
            metadata.snapshot_revision,
        ));
    }
    assert_eq!(
        states,
        [
            (1, SolverLifecycleState::Paused, Some(1)),
            (2, SolverLifecycleState::Solving, Some(1)),
            (3, SolverLifecycleState::Completed, Some(2)),
        ]
    );
    let record = job.slot.record.lock().unwrap();
    assert_eq!(record.snapshots.len(), 2);
    assert_eq!(record.snapshots[0].solution.value, 9);
    assert_eq!(record.snapshots[1].solution.value, 9);
    let trace = record.candidate_trace_detail.as_ref().unwrap();
    assert!(trace.pulls.capacity() >= SPARE);
}

#[test]
fn failure_message_reaches_the_record_and_the_event() {
    let mut job = Job::new();
    job.runtime.emit_failed("broken model".to_string());

    let SolverEvent::Failed { metadata, error } = job.events.try_recv().unwrap() else {
        panic!("expected a failed event");
    };
    assert_eq!(error, "broken model");
    assert_eq!(metadata.event_sequence, 1);
    assert_eq!(metadata.terminal_reason, Some(SolverTerminalReason::Failed));
    let record = job.slot.record.lock().unwrap();
    assert_eq!(record.failure_message.as_deref(), Some("broken model"));
}

#[test]
fn failure_message_is_moved_into_the_record_once_the_receiver_is_gone() {
    let mut job = Job::new();
    job.events.close();
    let error = "broken model".to_string();
    let original = error.as_ptr();
    job.runtime.emit_failed(error);

    let record = job.slot.record.lock().unwrap();
    let retained = record.failure_message.as_ref().unwrap();
    assert_eq!(retained, "broken model");
    assert_eq!(retained.as_ptr(), original);
    assert_eq!(record.event_sequence, 1);
}

#[test]
fn panic_messages_are_moved_out_of_their_payloads() {
    let message = "owned panic".to_string();
    let original = message.as_ptr();
    let moved = panic_payload_to_string(Box::new(message));
    assert_eq!(moved, "owned panic");
    assert_eq!(moved.as_ptr(), original);

    let message = "foreign panic".to_string();
    let original = message.as_ptr();
    let moved = panic_payload_to_string(Box::new(SolverPanicPayload::new(message, 41_u8)));
    assert_eq!(moved, "foreign panic");
    assert_eq!(moved.as_ptr(), original);

    assert_eq!(
        panic_payload_to_string(Box::new("static panic")),
        "static panic"
    );
    assert_eq!(
        panic_payload_to_string(Box::new(7_u8)),
        "solver panicked with a non-string payload"
    );
}
