//! One private allowance per evaluator. Rollback never consumes an allowance.
//! `limit` caps score calls, not edits. Ordinary recreate bounds edits by
//! its shrinking set of elements and finite destination lists; grouped
//! repair can impose an additional local allowance on both counters.
use super::RuinUndo;

#[derive(Default)]
pub(crate) struct RepairRecord {
    pub(crate) placements: Option<RuinUndo>,
    pub(crate) scalar_end: Option<usize>,
    pub(crate) scalar_scored: bool,
    pub(crate) scores: u64,
    pub(crate) edits: u64,
}

/// The unmetered specialization is used only outside the compiled trial loop.
pub(crate) trait Control {
    fn poll(&mut self) -> bool {
        true
    }
    fn score(&mut self) -> bool {
        true
    }
    fn edit(&mut self) -> bool {
        true
    }
}
impl Control for () {}

/// Graph scans share the repair's sticky stop without charging edits or scores.
pub(super) struct RepairScan<'a, C>(pub(super) &'a mut C);

impl<C: Control> crate::stats::choice::Observe for RepairScan<'_, C> {
    fn stopped(&mut self) -> bool {
        !self.0.poll()
    }
}

/// Private to the selector and evaluation machinery.
pub struct RepairBudget<'a, F> {
    pub(crate) stop: &'a F,
    pub(crate) limit: Option<u64>,
    pub(crate) record: RepairRecord,
    pub(crate) interrupted: bool,
    pub(crate) incomplete: bool,
    pub(crate) has_placements: bool,
}
impl<'a, F> RepairBudget<'a, F> {
    pub(crate) fn new(stop: &'a F, limit: Option<u64>) -> Self {
        Self {
            stop,
            limit,
            record: RepairRecord::default(),
            interrupted: false,
            incomplete: false,
            has_placements: false,
        }
    }
}
impl<F: Fn() -> bool> Control for RepairBudget<'_, F> {
    fn poll(&mut self) -> bool {
        self.interrupted |= (self.stop)();
        !self.interrupted
    }
    fn score(&mut self) -> bool {
        self.interrupted |= self.limit == Some(self.record.scores);
        if !self.poll() {
            return false;
        }
        self.record.scores += 1;
        true
    }
    fn edit(&mut self) -> bool {
        if !self.poll() {
            return false;
        }
        self.record.edits += 1;
        true
    }
}
