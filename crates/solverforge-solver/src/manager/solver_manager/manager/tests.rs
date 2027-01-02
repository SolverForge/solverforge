use solverforge_core::score::SoftScore;

use super::*;
use crate::manager::SolverTerminalReason;
use crate::stats::SolverTelemetry;

/// Spare capacity survives in place and is lost by a clone of an empty `Vec`.
const SPARE: usize = 16;

/// Publishes progress, then returns on cancel without a terminal event.
#[derive(Clone, Debug)]
struct ReturnsOnCancel;

impl PlanningSolution for ReturnsOnCancel {
    type Score = SoftScore;

    fn score(&self) -> Option<Self::Score> {
        None
    }

    fn set_score(&mut self, _score: Option<Self::Score>) {}
}

impl Solvable for ReturnsOnCancel {
    fn solve(
        self,
        runtime: SolverRuntime<Self>,
        _provenance: Option<QualifiedCandidateTraceRunProvenance>,
    ) -> RuntimeBuildResult<()> {
        runtime.emit_progress(
            Some(SoftScore::of(2)),
            Some(SoftScore::of(3)),
            SolverTelemetry {
                step_count: 7,
                selector_telemetry: Vec::with_capacity(SPARE),
                ..SolverTelemetry::default()
            },
        );
        while !runtime.is_cancel_requested() {
            std::thread::yield_now();
        }
        Ok(())
    }
}

#[test]
fn cancelled_return_keeps_the_published_telemetry_in_place() {
    static MANAGER: SolverManager<ReturnsOnCancel> = SolverManager::new();
    let (job_id, mut events) = MANAGER.solve(ReturnsOnCancel).unwrap();
    assert!(matches!(
        events.blocking_recv(),
        Some(SolverEvent::Progress { .. })
    ));
    MANAGER.cancel(job_id).unwrap();

    let Some(SolverEvent::Cancelled { metadata }) = events.blocking_recv() else {
        panic!("expected a cancelled event");
    };
    assert_eq!(metadata.job_id, job_id);
    assert_eq!(metadata.event_sequence, 2);
    assert_eq!(metadata.lifecycle_state, SolverLifecycleState::Cancelled);
    assert_eq!(
        metadata.terminal_reason,
        Some(SolverTerminalReason::Cancelled)
    );
    assert_eq!(metadata.current_score, Some(SoftScore::of(2)));
    assert_eq!(metadata.best_score, Some(SoftScore::of(3)));
    assert_eq!(metadata.telemetry.step_count, 7);

    let record = MANAGER.slots[job_id].record.lock().unwrap();
    assert_eq!(record.telemetry(), &metadata.telemetry);
    assert!(record.telemetry().selector_telemetry.capacity() >= SPARE);
}
