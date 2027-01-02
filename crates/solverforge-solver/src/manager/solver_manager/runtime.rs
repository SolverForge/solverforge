use std::any::Any;
use std::fmt::{self, Debug};
use std::sync::atomic::{AtomicBool, Ordering};

use solverforge_config::SolverConfig;
use solverforge_core::domain::PlanningSolution;
use tokio::sync::mpsc::UnboundedSender;

use super::slot::{
    JobSlot, SnapshotAnalysisBinding, CONTROL_PAUSE, SLOT_CANCELLED, SLOT_COMPLETED, SLOT_FAILED,
    SLOT_SOLVING,
};
use super::types::{SolverEvent, SolverLifecycleState, SolverTerminalReason};
use crate::manager::solution_manager::ScoreAnalysis;
use crate::stats::SolverTelemetry;

mod pause;
mod problem_change;

/// Preserves a foreign-runtime error object while giving retained solving a
/// stable, displayable failure message.
pub struct SolverPanicPayload {
    message: String,
    payload: Box<dyn Any + Send>,
}

impl SolverPanicPayload {
    /// Wraps a foreign `payload` with the failure `message` the job reports.
    pub fn new(message: impl Into<String>, payload: impl Any + Send) -> Self {
        Self {
            message: message.into(),
            payload: Box::new(payload),
        }
    }

    /// The failure message reported for the job.
    pub fn message(&self) -> &str {
        &self.message
    }

    /// Returns the message and the original payload.
    pub fn into_parts(self) -> (String, Box<dyn Any + Send>) {
        (self.message, self.payload)
    }
}

impl Debug for SolverPanicPayload {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SolverPanicPayload")
            .field("message", &self.message)
            .finish_non_exhaustive()
    }
}

/// Runtime context for a retained solve job.
///
/// This is passed into `Solvable::solve()` so the runtime path can publish
/// lifecycle events, settle exact pauses, and observe cancellation.
pub struct SolverRuntime<S: PlanningSolution> {
    job_id: usize,
    pub(super) slot: &'static JobSlot<S>,
}

impl<S: PlanningSolution> Clone for SolverRuntime<S> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<S: PlanningSolution> Copy for SolverRuntime<S> {}

impl<S: PlanningSolution> Debug for SolverRuntime<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SolverRuntime")
            .field("job_id", &self.job_id)
            .finish()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EventKind {
    Progress,
    Resumed,
    Cancelled,
}

/// Why a completion was not published; its payload is handed back to the caller.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CompletionDeferral {
    Pause,
    Cancel,
    AlreadyTerminal,
}

/// The job's event sender, unless its receiver is gone and a payload copied
/// for the event would only be dropped.
fn live_sender<S: PlanningSolution>(
    sender: Option<UnboundedSender<SolverEvent<S>>>,
) -> Option<UnboundedSender<SolverEvent<S>>> {
    sender.filter(|sender| !sender.is_closed())
}

impl<S: PlanningSolution> SolverRuntime<S> {
    pub(super) fn new(job_id: usize, slot: &'static JobSlot<S>) -> Self {
        Self { job_id, slot }
    }

    /// `config` with the job's [`SolverManager::solve_with_override`]
    /// override applied; unchanged for jobs submitted without one and for
    /// detached solves.
    ///
    /// [`SolverManager::solve_with_override`]: super::SolverManager::solve_with_override
    pub(crate) fn apply_config_override(&self, mut config: SolverConfig) -> SolverConfig {
        // Each job enters the configured run once, before any phase or restart.
        let overrides = self.slot.record.lock().unwrap().config_override.take();
        if let Some(solverforge_config::SolverConfigOverride {
            termination: Some(limits),
        }) = overrides
        {
            config.termination = Some(limits);
        }
        config
    }

    /// Creates a runtime handle for synchronous solves that are not retained by
    /// a [`SolverManager`](super::SolverManager).
    ///
    /// Detached runtimes publish lifecycle state into an internal slot without
    /// an event receiver. Retained solves should continue to use
    /// `SolverManager`, which owns reusable slots and event delivery.
    pub fn detached() -> Self {
        /* One shared slot per solution type per thread, cached as a leaked
        `Box<dyn Any>`: the `&'static dyn Any` downcast yields a `&'static
        JobSlot<S>`, so repeated detached solves reuse one allocation instead
        of leaking a fresh slot per call. A `static` inside a generic function
        is shared by every `S`, so the registry holds one slot per type. The
        slot is reset to its pristine free state before every detached solve. */
        thread_local! {
            static DETACHED_SLOTS: std::cell::RefCell<Vec<&'static dyn std::any::Any>> =
                const { std::cell::RefCell::new(Vec::new()) };
        }
        let slot: &'static JobSlot<S> = DETACHED_SLOTS.with(|cell| {
            let mut slots = cell.borrow_mut();
            if let Some(slot) = slots.iter().find_map(|slot| slot.downcast_ref()) {
                return slot;
            }
            let slot: &'static JobSlot<S> = Box::leak(Box::new(JobSlot::new()));
            slots.push(slot);
            slot
        });
        slot.reset_for_detached_reuse();
        slot.state.store(SLOT_SOLVING, Ordering::Release);
        slot.worker_running.store(true, Ordering::Release);
        Self {
            job_id: usize::MAX,
            slot,
        }
    }

    /// Sets how [`SolverManager::analyze_snapshot`](crate::SolverManager::analyze_snapshot)
    /// analyzes this job's snapshots: `Some(analyze)` runs `analyze`, the
    /// analysis of the constraint set the solve scores with; `None` disables
    /// snapshot analysis, so it fails with
    /// [`SolverManagerError::SnapshotAnalysisDisabled`](crate::SolverManagerError::SnapshotAnalysisDisabled).
    /// A solve that never calls this is analyzed with
    /// [`Analyzable::analyze`](crate::Analyzable::analyze).
    ///
    /// `#[planning_solution]` solves bind it from
    /// `score_director.constraint_provider` and
    /// `score_director.constraint_match_enabled` before solving starts.
    pub fn bind_snapshot_analysis(&self, analysis: Option<fn(&S) -> ScoreAnalysis<S::Score>>) {
        self.slot.with_publication(|_, record| {
            record.snapshot_analysis = match analysis {
                Some(analyze) => SnapshotAnalysisBinding::Bound(analyze),
                None => SnapshotAnalysisBinding::Disabled,
            };
        });
    }

    /// The job's slot index; `usize::MAX` for a detached runtime.
    pub fn job_id(&self) -> usize {
        self.job_id
    }

    /// Whether [`SolverManager::cancel`](crate::SolverManager::cancel) was
    /// requested for this job.
    pub fn is_cancel_requested(&self) -> bool {
        self.slot.terminate.load(Ordering::Acquire)
    }

    /// True when any control request (pause or queued problem changes) is
    /// pending. This is the single load solver safe points take on their fast
    /// path; callers decode the request out of line.
    #[inline]
    pub(crate) fn has_pending_control(&self) -> bool {
        self.slot.control.load(Ordering::Acquire) != 0
    }

    pub(crate) fn is_pause_requested(&self) -> bool {
        self.slot.control.load(Ordering::Acquire) & CONTROL_PAUSE != 0
    }

    pub(crate) fn cancel_flag(&self) -> &'static AtomicBool {
        &self.slot.terminate
    }

    /// Publishes a [`SolverEvent::Progress`] with the given scores and telemetry
    /// in the job's current lifecycle state.
    pub fn emit_progress(
        &self,
        current_score: Option<S::Score>,
        best_score: Option<S::Score>,
        telemetry: SolverTelemetry,
    ) {
        self.emit_non_snapshot_event(current_score, best_score, telemetry, EventKind::Progress);
    }

    /// Publishes a new best solution: retains it as the next snapshot and emits
    /// [`SolverEvent::BestSolution`].
    pub fn emit_best_solution(
        &self,
        solution: S,
        current_score: Option<S::Score>,
        best_score: S::Score,
        telemetry: SolverTelemetry,
    ) {
        self.slot.with_publication(|sender, record| {
            let state = self.current_state();
            let terminal_reason = record.terminal_reason;
            record.current_score = current_score;
            record.best_score = Some(best_score);
            record.publish_telemetry(telemetry);

            let delivery = live_sender(sender).map(|sender| (sender, solution.clone()));
            let snapshot_revision = record.push_snapshot(super::types::SolverSnapshot {
                job_id: self.job_id,
                snapshot_revision: 0,
                lifecycle_state: state,
                terminal_reason,
                current_score,
                best_score: Some(best_score),
                telemetry: record.telemetry.clone(),
                solution,
            });

            let metadata = record.next_metadata(self.job_id, state, Some(snapshot_revision));
            if let Some((sender, solution)) = delivery {
                let _ = sender.send(SolverEvent::BestSolution { metadata, solution });
            }
        });
    }

    /// Completes the job with `terminal_reason`: retains the final snapshot and
    /// emits [`SolverEvent::Completed`].
    ///
    /// A pending cancel turns completion into [`Self::emit_cancelled`]; a pending
    /// pause first pauses with this solution as the snapshot and completes after
    /// the job resumes. A no-op once the job is terminal.
    pub fn emit_completed(
        &self,
        mut solution: S,
        current_score: Option<S::Score>,
        best_score: S::Score,
        mut telemetry: SolverTelemetry,
        terminal_reason: SolverTerminalReason,
    ) {
        loop {
            let deferred = self.slot.with_publication(|sender, record| {
                if self.current_state().is_terminal() {
                    return Some((CompletionDeferral::AlreadyTerminal, solution, telemetry));
                }
                if self.is_cancel_requested() {
                    return Some((CompletionDeferral::Cancel, solution, telemetry));
                }
                if self.is_pause_requested()
                    || matches!(
                        self.current_state(),
                        SolverLifecycleState::PauseRequested | SolverLifecycleState::Paused
                    )
                {
                    return Some((CompletionDeferral::Pause, solution, telemetry));
                }

                self.slot.state.store(SLOT_COMPLETED, Ordering::SeqCst);
                record.terminal_reason = Some(terminal_reason);
                record.checkpoint_available = false;
                record.current_score = current_score;
                record.best_score = Some(best_score);
                record.publish_telemetry(telemetry);

                let delivery = live_sender(sender).map(|sender| (sender, solution.clone()));
                let snapshot_revision = record.push_snapshot(super::types::SolverSnapshot {
                    job_id: self.job_id,
                    snapshot_revision: 0,
                    lifecycle_state: SolverLifecycleState::Completed,
                    terminal_reason: Some(terminal_reason),
                    current_score,
                    best_score: Some(best_score),
                    telemetry: record.telemetry.clone(),
                    solution,
                });

                let metadata = record.next_metadata(
                    self.job_id,
                    SolverLifecycleState::Completed,
                    Some(snapshot_revision),
                );
                if let Some((sender, solution)) = delivery {
                    let _ = sender.send(SolverEvent::Completed { metadata, solution });
                }
                None
            });
            let Some((deferral, unpublished_solution, unpublished_telemetry)) = deferred else {
                return;
            };
            solution = unpublished_solution;
            telemetry = unpublished_telemetry;

            match deferral {
                CompletionDeferral::AlreadyTerminal => return,
                CompletionDeferral::Cancel => {
                    self.emit_cancelled(current_score, Some(best_score), telemetry);
                    return;
                }
                CompletionDeferral::Pause => {
                    // The pause snapshot and the later completion each own a copy.
                    if self.can_settle_pause()
                        && self.pause_with_snapshot(
                            solution.clone(),
                            current_score,
                            Some(best_score),
                            telemetry.clone(),
                        )
                    {
                        continue;
                    }
                    if self.is_cancel_requested() {
                        self.emit_cancelled(current_score, Some(best_score), telemetry);
                        return;
                    }
                }
            }
        }
    }

    /// Ends the job as cancelled and emits [`SolverEvent::Cancelled`]; no
    /// snapshot is retained. A no-op once the job is terminal.
    pub fn emit_cancelled(
        &self,
        current_score: Option<S::Score>,
        best_score: Option<S::Score>,
        telemetry: SolverTelemetry,
    ) {
        self.emit_non_snapshot_terminal_event(
            SolverLifecycleState::Cancelled,
            SolverTerminalReason::Cancelled,
            current_score,
            best_score,
            telemetry,
            EventKind::Cancelled,
        );
    }

    /// Ends the job as failed with the `error` message and emits
    /// [`SolverEvent::Failed`]. A no-op once the job is terminal.
    pub fn emit_failed(&self, error: String) {
        self.slot.with_publication(|sender, record| {
            if matches!(
                self.current_state(),
                SolverLifecycleState::Completed
                    | SolverLifecycleState::Cancelled
                    | SolverLifecycleState::Failed
            ) {
                return;
            }
            self.slot.state.store(SLOT_FAILED, Ordering::SeqCst);
            record.terminal_reason = Some(SolverTerminalReason::Failed);
            record.checkpoint_available = false;
            let delivery = live_sender(sender).map(|sender| (sender, error.clone()));
            record.failure_message = Some(error);
            record.clear_candidate_trace_detail();
            let metadata = record.next_metadata(self.job_id, SolverLifecycleState::Failed, None);
            if let Some((sender, error)) = delivery {
                let _ = sender.send(SolverEvent::Failed { metadata, error });
            }
        });
    }

    pub(crate) fn is_terminal(&self) -> bool {
        self.current_state().is_terminal()
    }

    fn current_state(&self) -> SolverLifecycleState {
        self.slot
            .raw_state()
            .expect("runtime accessed a freed job slot")
    }

    fn emit_non_snapshot_event(
        &self,
        current_score: Option<S::Score>,
        best_score: Option<S::Score>,
        telemetry: SolverTelemetry,
        kind: EventKind,
    ) {
        self.slot.with_publication(|sender, record| {
            if kind == EventKind::Resumed && self.is_cancel_requested() {
                return;
            }
            let lifecycle_state = match kind {
                EventKind::Progress => self.current_state(),
                EventKind::Resumed => {
                    self.slot.state.store(SLOT_SOLVING, Ordering::SeqCst);
                    SolverLifecycleState::Solving
                }
                EventKind::Cancelled => unreachable!(),
            };
            record.current_score = current_score;
            record.best_score = best_score;
            record.publish_telemetry(telemetry);
            if lifecycle_state != SolverLifecycleState::Paused {
                record.checkpoint_available = false;
            }
            let metadata = record.next_metadata(self.job_id, lifecycle_state, None);
            let event = match kind {
                EventKind::Progress => SolverEvent::Progress { metadata },
                EventKind::Resumed => SolverEvent::Resumed { metadata },
                EventKind::Cancelled => unreachable!(),
            };
            if let Some(sender) = sender {
                let _ = sender.send(event);
            }
        });
    }

    fn emit_non_snapshot_terminal_event(
        &self,
        lifecycle_state: SolverLifecycleState,
        terminal_reason: SolverTerminalReason,
        current_score: Option<S::Score>,
        best_score: Option<S::Score>,
        telemetry: SolverTelemetry,
        kind: EventKind,
    ) {
        self.slot.with_publication(|sender, record| {
            if self.current_state().is_terminal() {
                return;
            }
            match lifecycle_state {
                SolverLifecycleState::Cancelled => {
                    self.slot.state.store(SLOT_CANCELLED, Ordering::SeqCst);
                }
                SolverLifecycleState::Failed => {
                    self.slot.state.store(SLOT_FAILED, Ordering::SeqCst);
                }
                _ => {}
            }
            record.terminal_reason = Some(terminal_reason);
            record.checkpoint_available = false;
            record.current_score = current_score;
            record.best_score = best_score;
            record.publish_telemetry(telemetry);
            let metadata = record.next_metadata(self.job_id, lifecycle_state, None);
            let event = match kind {
                EventKind::Cancelled => SolverEvent::Cancelled { metadata },
                EventKind::Progress | EventKind::Resumed => unreachable!(),
            };
            if let Some(sender) = sender {
                let _ = sender.send(event);
            }
        });
    }
}

pub(super) fn panic_payload_to_string(payload: Box<dyn Any + Send>) -> String {
    let payload = match payload.downcast::<String>() {
        Ok(message) => return *message,
        Err(payload) => payload,
    };
    let payload = match payload.downcast::<SolverPanicPayload>() {
        Ok(foreign) => return foreign.into_parts().0,
        Err(payload) => payload,
    };
    match payload.downcast_ref::<&'static str>() {
        Some(message) => (*message).to_string(),
        None => "solver panicked with a non-string payload".to_string(),
    }
}

#[cfg(test)]
mod tests;
