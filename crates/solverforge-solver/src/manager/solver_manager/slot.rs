use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Condvar, Mutex};

use solverforge_config::SolverConfigOverride;
use solverforge_core::domain::PlanningSolution;
use tokio::sync::mpsc;

use super::problem_change::ProblemChangeQueue;
use super::types::{
    SolverEvent, SolverEventMetadata, SolverLifecycleState, SolverSnapshot, SolverStatus,
    SolverTerminalReason,
};
use crate::manager::solution_manager::ScoreAnalysis;
use crate::stats::{CandidateTraceTelemetry, SolverTelemetry};

pub(super) const SLOT_FREE: u8 = 0;
pub(super) const SLOT_SOLVING: u8 = 1;
pub(super) const SLOT_PAUSE_REQUESTED: u8 = 2;
pub(super) const SLOT_PAUSED: u8 = 3;
pub(super) const SLOT_COMPLETED: u8 = 4;
pub(super) const SLOT_CANCELLED: u8 = 5;
pub(super) const SLOT_FAILED: u8 = 6;

const SLOT_VISIBLE: u8 = 0;
const SLOT_DELETED: u8 = 1;
const SLOT_DELETING: u8 = 2;

/// How `SolverManager::analyze_snapshot` analyzes a job's snapshots. The
/// solve binds it once its configuration is resolved; a solve that binds
/// nothing leaves [`Self::Analyzable`].
pub(super) enum SnapshotAnalysisBinding<S: PlanningSolution> {
    /// The solution type's `Analyzable::analyze`.
    Analyzable,
    /// The analysis of the constraint provider the solve selected.
    Bound(fn(&S) -> ScoreAnalysis<S::Score>),
    /// The solve ran with `score_director.constraint_match_enabled = false`.
    Disabled,
}

impl<S: PlanningSolution> Clone for SnapshotAnalysisBinding<S> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<S: PlanningSolution> Copy for SnapshotAnalysisBinding<S> {}

pub(super) struct JobRecord<S: PlanningSolution> {
    pub(super) terminal_reason: Option<SolverTerminalReason>,
    pub(super) event_sequence: u64,
    pub(super) latest_snapshot_revision: Option<u64>,
    pub(super) current_score: Option<S::Score>,
    pub(super) best_score: Option<S::Score>,
    pub(super) telemetry: SolverTelemetry,
    /// Bounded diagnostic detail is intentionally detached from ordinary
    /// status/event/snapshot telemetry. Fetch it explicitly through
    /// `SolverManager::get_telemetry_detail` so progress publication
    /// never deep-clones the trace prefix.
    pub(super) candidate_trace_detail: Option<CandidateTraceTelemetry>,
    pub(super) checkpoint_available: bool,
    pub(super) snapshots: Vec<SolverSnapshot<S>>,
    pub(super) problem_changes: ProblemChangeQueue<S>,
    pub(super) snapshot_analysis: SnapshotAnalysisBinding<S>,
    /// The override the job's solve applies to its configuration.
    pub(super) config_override: Option<SolverConfigOverride>,
}

impl<S: PlanningSolution> JobRecord<S> {
    pub(super) const fn new() -> Self {
        Self {
            terminal_reason: None,
            event_sequence: 0,
            latest_snapshot_revision: None,
            current_score: None,
            best_score: None,
            telemetry: SolverTelemetry::new_const(),
            candidate_trace_detail: None,
            checkpoint_available: false,
            snapshots: Vec::new(),
            problem_changes: ProblemChangeQueue::new(),
            snapshot_analysis: SnapshotAnalysisBinding::Analyzable,
            config_override: None,
        }
    }

    pub(super) fn reset(&mut self) {
        self.terminal_reason = None;
        self.event_sequence = 0;
        self.latest_snapshot_revision = None;
        self.current_score = None;
        self.best_score = None;
        self.telemetry = SolverTelemetry::default();
        self.candidate_trace_detail = None;
        self.checkpoint_available = false;
        self.snapshots.clear();
        self.problem_changes.reset();
        self.snapshot_analysis = SnapshotAnalysisBinding::Analyzable;
        self.config_override = None;
    }

    pub(super) fn push_snapshot(&mut self, mut snapshot: SolverSnapshot<S>) -> u64 {
        let next = self.latest_snapshot_revision.unwrap_or(0) + 1;
        snapshot.snapshot_revision = next;
        self.latest_snapshot_revision = Some(next);
        self.snapshots.push(snapshot);
        next
    }

    /// Replaces public telemetry while moving optional bounded diagnostic
    /// detail into the job-owned detail store. The stored telemetry is
    /// trace-free and safe to clone into events and snapshots.
    ///
    /// Detail belongs to this exact telemetry publication. In particular, a
    /// compact telemetry update must clear the previous trace rather than
    /// returning it with later scores, lifecycle state, or event sequence.
    pub(super) fn publish_telemetry(&mut self, mut telemetry: SolverTelemetry) {
        self.candidate_trace_detail = telemetry.take_candidate_trace();
        self.telemetry = telemetry;
        debug_assert!(self.telemetry.candidate_trace.is_none());
    }

    /// Like [`Self::publish_telemetry`], but accepts detail that was detached
    /// before a compact telemetry value had to be reused (pause/resume).
    pub(super) fn publish_telemetry_with_candidate_trace(
        &mut self,
        telemetry: SolverTelemetry,
        candidate_trace: Option<CandidateTraceTelemetry>,
    ) {
        debug_assert!(telemetry.candidate_trace.is_none());
        self.candidate_trace_detail = candidate_trace;
        self.telemetry = telemetry;
    }

    /// Clears diagnostic detail before a public lifecycle publication which
    /// has no telemetry payload of its own. This preserves the same exact
    /// publication invariant as [`Self::publish_telemetry`].
    pub(super) fn clear_candidate_trace_detail(&mut self) {
        self.candidate_trace_detail = None;
    }

    /// Advances the event sequence and pairs `delivery` with the event's
    /// metadata. Without a delivery the sequence still advances, but no
    /// telemetry is copied.
    pub(super) fn next_event<D>(
        &mut self,
        delivery: Option<D>,
        job_id: usize,
        lifecycle_state: SolverLifecycleState,
        snapshot_revision: Option<u64>,
    ) -> Option<(D, SolverEventMetadata<S::Score>)> {
        let Some(delivery) = delivery else {
            self.event_sequence += 1;
            return None;
        };
        let metadata = self.next_metadata(job_id, lifecycle_state, snapshot_revision);
        Some((delivery, metadata))
    }

    fn next_metadata(
        &mut self,
        job_id: usize,
        lifecycle_state: SolverLifecycleState,
        snapshot_revision: Option<u64>,
    ) -> SolverEventMetadata<S::Score> {
        self.event_sequence += 1;
        SolverEventMetadata {
            job_id,
            event_sequence: self.event_sequence,
            lifecycle_state,
            terminal_reason: self.terminal_reason,
            telemetry: self.telemetry.clone(),
            current_score: self.current_score,
            best_score: self.best_score,
            snapshot_revision: snapshot_revision.or(self.latest_snapshot_revision),
        }
    }

    pub(super) fn status(
        &self,
        job_id: usize,
        lifecycle_state: SolverLifecycleState,
    ) -> SolverStatus<S::Score> {
        SolverStatus {
            job_id,
            lifecycle_state,
            terminal_reason: self.terminal_reason,
            checkpoint_available: self.checkpoint_available,
            event_sequence: self.event_sequence,
            latest_snapshot_revision: self.latest_snapshot_revision,
            current_score: self.current_score,
            best_score: self.best_score,
            telemetry: self.telemetry.clone(),
        }
    }
}

/// `JobSlot::control` bit requesting a pause at the next safe point.
pub(super) const CONTROL_PAUSE: u8 = 1;
/// `JobSlot::control` bit announcing queued real-time problem changes.
pub(super) const CONTROL_PROBLEM_CHANGE: u8 = 1 << 1;

pub(super) struct JobSlot<S: PlanningSolution> {
    pub(super) state: AtomicU8,
    pub(super) visibility: AtomicU8,
    pub(super) terminate: AtomicBool,
    /// Pending worker control requests as a `CONTROL_*` bitmask, so the
    /// solver's safe points observe pause and queued problem changes with one
    /// atomic load. `CONTROL_PAUSE` is set by `pause` and cleared under the
    /// pause gate; `CONTROL_PROBLEM_CHANGE` is set and cleared under the
    /// publication lock together with the problem-change queue.
    pub(super) control: AtomicU8,
    pub(super) worker_running: AtomicBool,
    publication: Mutex<()>,
    sender: Mutex<Option<mpsc::UnboundedSender<SolverEvent<S>>>>,
    pub(super) record: Mutex<JobRecord<S>>,
    pub(super) pause_gate: Mutex<()>,
    pub(super) pause_condvar: Condvar,
}

impl<S: PlanningSolution> JobSlot<S> {
    pub(super) const fn new() -> Self {
        Self {
            state: AtomicU8::new(SLOT_FREE),
            visibility: AtomicU8::new(SLOT_VISIBLE),
            terminate: AtomicBool::new(false),
            control: AtomicU8::new(0),
            worker_running: AtomicBool::new(false),
            publication: Mutex::new(()),
            sender: Mutex::new(None),
            record: Mutex::new(JobRecord::new()),
            pause_gate: Mutex::new(()),
            pause_condvar: Condvar::new(),
        }
    }

    /// The job's event sender, unless its receiver is gone.
    fn live_sender(&self) -> Option<mpsc::UnboundedSender<SolverEvent<S>>> {
        let sender = self.sender.lock().unwrap();
        sender
            .as_ref()
            .filter(|sender| !sender.is_closed())
            .cloned()
    }

    /// Runs `f` under the publication lock. The sender is `None` when no
    /// receiver can observe an event.
    pub(super) fn with_publication<R>(
        &self,
        f: impl FnOnce(Option<mpsc::UnboundedSender<SolverEvent<S>>>, &mut JobRecord<S>) -> R,
    ) -> R {
        let _publication = self.publication.lock().unwrap();
        let sender = self.live_sender();
        let mut record = self.record.lock().unwrap();
        f(sender, &mut record)
    }

    /// Ends a job whose solve returned on a cancel request without a terminal
    /// event, keeping its last published scores and telemetry in place. A
    /// no-op once the job is terminal.
    pub(super) fn cancel_returned_solve(&self, job_id: usize) {
        self.with_publication(|sender, record| {
            if self
                .raw_state()
                .is_none_or(SolverLifecycleState::is_terminal)
            {
                return;
            }
            self.state.store(SLOT_CANCELLED, Ordering::SeqCst);
            record.terminal_reason = Some(SolverTerminalReason::Cancelled);
            record.checkpoint_available = false;
            record.clear_candidate_trace_detail();
            if let Some((sender, metadata)) =
                record.next_event(sender, job_id, SolverLifecycleState::Cancelled, None)
            {
                let _ = sender.send(SolverEvent::Cancelled { metadata });
            }
        });
    }

    /// Clears the pause request and wakes a paused worker while holding the
    /// pause gate. `wait_for_resume` tests and waits on `CONTROL_PAUSE`
    /// under this same gate, so a resume or cancel that lands between the
    /// worker's predicate check and its wait cannot be lost.
    pub(super) fn clear_pause_and_wake(&self) {
        let _gate = self.pause_gate.lock().unwrap();
        self.control.fetch_and(!CONTROL_PAUSE, Ordering::SeqCst);
        self.pause_condvar.notify_all();
    }

    /// Claims a free slot and initializes every public record field under the
    /// same publication lock used by status/detail readers.  A reader can
    /// therefore never observe `SOLVING` paired with the previous job's
    /// telemetry or diagnostic prefix.
    pub(super) fn try_initialize(&self, sender: mpsc::UnboundedSender<SolverEvent<S>>) -> bool {
        let _publication = self.publication.lock().unwrap();
        if self.state.load(Ordering::Acquire) != SLOT_FREE {
            return false;
        }
        self.terminate.store(false, Ordering::Release);
        self.control.store(0, Ordering::Release);
        self.worker_running.store(true, Ordering::Release);
        self.visibility.store(SLOT_VISIBLE, Ordering::Release);
        *self.sender.lock().unwrap() = Some(sender);
        self.record.lock().unwrap().reset();
        self.state.store(SLOT_SOLVING, Ordering::Release);
        true
    }

    /// Reuses this slot for a fresh detached synchronous solve.
    ///
    /// `SolverRuntime::detached` keeps one leaked slot per solution type and
    /// thread instead of leaking a new allocation per solve; this resets it to
    /// the pristine free state.
    pub(super) fn reset_for_detached_reuse(&self) {
        let _publication = self.publication.lock().unwrap();
        self.reset_locked();
    }

    fn reset_locked(&self) {
        self.terminate.store(false, Ordering::Release);
        self.control.store(0, Ordering::Release);
        self.worker_running.store(false, Ordering::Release);
        *self.sender.lock().unwrap() = None;
        self.record.lock().unwrap().reset();
        self.state.store(SLOT_FREE, Ordering::Release);
        self.visibility.store(SLOT_VISIBLE, Ordering::Release);
    }

    pub(super) fn worker_exited(&self) {
        let _publication = self.publication.lock().unwrap();
        self.worker_running.store(false, Ordering::Release);
        if self.visibility.load(Ordering::Acquire) == SLOT_DELETED {
            self.visibility.store(SLOT_DELETING, Ordering::Release);
            self.reset_locked();
        }
    }

    pub(super) fn try_reset_deleted(&self) {
        let _publication = self.publication.lock().unwrap();
        if !self.worker_running.load(Ordering::Acquire)
            && self.visibility.load(Ordering::Acquire) == SLOT_DELETED
        {
            self.visibility.store(SLOT_DELETING, Ordering::Release);
            self.reset_locked();
        }
    }

    /// Atomically removes a terminal job from the public lifecycle surface.
    ///
    /// `None` means the slot is already hidden/free; `Some(state)` means it
    /// is still visible but not terminal.  The manager maps those outcomes to
    /// its public error type without reopening a state/record race.
    pub(super) fn delete_terminal(&self) -> Result<(), Option<SolverLifecycleState>> {
        let _publication = self.publication.lock().unwrap();
        if self.visibility.load(Ordering::Acquire) != SLOT_VISIBLE {
            return Err(None);
        }
        let Some(state) = self.raw_state() else {
            return Err(None);
        };
        if !state.is_terminal() {
            return Err(Some(state));
        }
        self.visibility.store(SLOT_DELETED, Ordering::Release);
        *self.sender.lock().unwrap() = None;
        Ok(())
    }

    pub(super) fn raw_state(&self) -> Option<SolverLifecycleState> {
        match self.state.load(Ordering::Acquire) {
            SLOT_SOLVING => Some(SolverLifecycleState::Solving),
            SLOT_PAUSE_REQUESTED => Some(SolverLifecycleState::PauseRequested),
            SLOT_PAUSED => Some(SolverLifecycleState::Paused),
            SLOT_COMPLETED => Some(SolverLifecycleState::Completed),
            SLOT_CANCELLED => Some(SolverLifecycleState::Cancelled),
            SLOT_FAILED => Some(SolverLifecycleState::Failed),
            _ => None,
        }
    }

    pub(super) fn public_state(&self) -> Option<SolverLifecycleState> {
        if self.visibility.load(Ordering::Acquire) != SLOT_VISIBLE {
            return None;
        }

        self.raw_state()
    }
}

#[cfg(test)]
mod tests;
