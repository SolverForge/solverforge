use std::sync::atomic::Ordering;

use solverforge_core::domain::PlanningSolution;

use super::{SolverRuntime, SLOT_SOLVING};
use crate::manager::solver_manager::slot::SLOT_PAUSED;
use crate::manager::{SolverEvent, SolverLifecycleState};
use crate::scope::{ProgressCallback, SolverScope};
use crate::stats::{CandidateTraceTelemetry, SolverTelemetry};

impl<S: PlanningSolution> SolverRuntime<S> {
    pub(crate) fn pause_if_requested<D, ProgressCb>(
        &self,
        solver_scope: &mut SolverScope<'_, S, D, ProgressCb>,
    ) where
        D: solverforge_scoring::Director<S>,
        ProgressCb: ProgressCallback<S>,
    {
        if !self.can_settle_pause() {
            return;
        }

        solver_scope.pause_timers();
        let current_score = solver_scope.current_score().copied();
        let telemetry = solver_scope.stats().snapshot();
        if solver_scope.best_solution_publication_enabled() {
            let solution = solver_scope.score_director().clone_working_solution();
            let best_score = solver_scope.best_score().copied();
            let _ = self.pause_with_snapshot(solution, current_score, best_score, telemetry);
        } else {
            let _ = self.pause_without_snapshot(current_score, telemetry);
        }
        solver_scope.resume_timers();
    }

    /// Whether a pause is requested and no cancel overrides it.
    pub(super) fn can_settle_pause(&self) -> bool {
        self.is_pause_requested() && !self.is_cancel_requested()
    }

    /// Settles a requested pause at this point: retains `solution` as a
    /// snapshot, emits [`SolverEvent::Paused`](crate::SolverEvent::Paused) and
    /// blocks until the job is resumed or cancelled.
    ///
    /// Returns `true` when the job resumed (a `Resumed` event was emitted) and
    /// `false` when no pause was pending, the job was cancelled, or it is
    /// already terminal.
    pub fn pause_with_snapshot(
        &self,
        solution: S,
        current_score: Option<S::Score>,
        best_score: Option<S::Score>,
        telemetry: SolverTelemetry,
    ) -> bool {
        self.publish_pause(current_score, best_score, || (Some(solution), telemetry))
            && self.wait_for_resume().is_some()
    }

    fn pause_without_snapshot(
        &self,
        current_score: Option<S::Score>,
        telemetry: SolverTelemetry,
    ) -> bool {
        self.publish_pause(current_score, None, || (None, telemetry))
            && self.wait_for_resume().is_some()
    }

    pub(super) fn pause_for_completion(
        &self,
        solution: &S,
        current_score: Option<S::Score>,
        best_score: S::Score,
        telemetry: &mut SolverTelemetry,
    ) -> bool {
        // Both revisions own compact telemetry. The diagnostic trace has
        // only one owner, transferred back when the pause ends.
        if !self.publish_pause(current_score, Some(best_score), || {
            let trace = telemetry.take_candidate_trace();
            let mut paused = telemetry.clone();
            paused.candidate_trace = trace;
            (Some(solution.clone()), paused)
        }) {
            return true;
        }
        if let Some(trace) = self.wait_for_resume() {
            telemetry.candidate_trace = trace;
            true
        } else {
            self.cancel_with_telemetry(current_score, Some(best_score), None);
            false
        }
    }

    fn publish_pause(
        &self,
        current_score: Option<S::Score>,
        best_score: Option<S::Score>,
        payload: impl FnOnce() -> (Option<S>, SolverTelemetry),
    ) -> bool {
        self.slot.with_publication(|sender, record| {
            if !self.can_settle_pause() || self.current_state().is_terminal() {
                return false;
            }
            let (solution, telemetry) = payload();
            self.slot.state.store(SLOT_PAUSED, Ordering::SeqCst);
            record.checkpoint_available = solution.is_some();
            record.current_score = current_score;
            record.best_score = best_score;
            let revision = if let Some(solution) = solution {
                Some(record.push_snapshot(crate::manager::SolverSnapshot {
                    job_id: self.job_id,
                    snapshot_revision: 0,
                    lifecycle_state: SolverLifecycleState::Paused,
                    terminal_reason: record.terminal_reason,
                    current_score,
                    best_score,
                    telemetry,
                    solution,
                }))
            } else {
                record.publish_telemetry(telemetry);
                None
            };
            if let Some((sender, metadata)) =
                record.next_event(sender, self.job_id, SolverLifecycleState::Paused, revision)
            {
                let _ = sender.send(SolverEvent::Paused { metadata });
            }
            true
        })
    }

    fn wait_for_resume(&self) -> Option<Option<CandidateTraceTelemetry>> {
        let mut guard = self.slot.pause_gate.lock().unwrap();
        while self.is_pause_requested() && !self.is_cancel_requested() {
            guard = self.slot.pause_condvar.wait(guard).unwrap();
        }
        drop(guard);
        self.slot.with_publication(|sender, record| {
            if self.is_cancel_requested() || self.current_state().is_terminal() {
                return None;
            }
            self.slot.state.store(SLOT_SOLVING, Ordering::SeqCst);
            record.checkpoint_available = false;
            let trace = record.candidate_trace_detail.take();
            if let Some((sender, metadata)) =
                record.next_event(sender, self.job_id, SolverLifecycleState::Solving, None)
            {
                let _ = sender.send(SolverEvent::Resumed { metadata });
            }
            Some(trace)
        })
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::Ordering;
    use std::thread;
    use std::time::{Duration, Instant};

    use solverforge_core::score::SoftScore;

    use super::*;
    use crate::manager::solver_manager::slot::{JobSlot, CONTROL_PAUSE, SLOT_SOLVING};

    #[derive(Clone, Debug)]
    struct PauseTestSolution {
        score: Option<SoftScore>,
    }

    impl PlanningSolution for PauseTestSolution {
        type Score = SoftScore;

        fn score(&self) -> Option<Self::Score> {
            self.score
        }

        fn set_score(&mut self, score: Option<Self::Score>) {
            self.score = score;
        }
    }

    #[test]
    fn incomplete_pause_exposes_no_checkpoint_or_solution_snapshot() {
        let slot = Box::leak(Box::new(JobSlot::<PauseTestSolution>::new()));
        slot.state.store(SLOT_SOLVING, Ordering::Release);
        slot.control.store(CONTROL_PAUSE, Ordering::Release);
        let runtime = SolverRuntime::new(7, slot);
        let worker = thread::spawn(move || {
            runtime.pause_without_snapshot(Some(SoftScore::of(0)), SolverTelemetry::default())
        });

        let deadline = Instant::now() + Duration::from_secs(2);
        while slot.state.load(Ordering::Acquire) != SLOT_PAUSED {
            assert!(Instant::now() < deadline, "pause did not settle");
            thread::yield_now();
        }
        {
            let record = slot.record.lock().unwrap();
            assert!(!record.checkpoint_available);
            assert!(record.latest_snapshot_revision.is_none());
            assert!(record.snapshots.is_empty());
            assert!(record.best_score.is_none());
        }
        // Clearing the request while holding the pause gate means the worker
        // cannot be between its predicate check and its wait: it either has not
        // yet checked (and will see false) or is already waiting (and is woken).
        // This is the same gate discipline `clear_pause_and_wake` uses.
        {
            let _gate = slot.pause_gate.lock().unwrap();
            slot.control.fetch_and(!CONTROL_PAUSE, Ordering::Release);
            slot.pause_condvar.notify_all();
        }
        assert!(worker.join().expect("pause worker must resume"));
    }
}
