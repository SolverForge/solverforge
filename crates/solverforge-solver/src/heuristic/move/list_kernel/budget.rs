//! One private allowance per evaluator. Rollback never consumes an allowance.
//! `limit` caps score calls. Edit windows nest inside the parent allowance
//! without reserving scores or charging unused insertion positions.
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
    fn with_edits<T>(&mut self, _count: u64, run: impl FnOnce(&mut Self) -> T) -> T {
        run(self)
    }
    fn remaining_scores(&self) -> Option<u64> {
        None
    }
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
    edit_limit: u64,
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
            edit_limit: u64::MAX,
            record: RepairRecord::default(),
            interrupted: false,
            incomplete: false,
            has_placements: false,
        }
    }
}
impl<F: Fn() -> bool> Control for RepairBudget<'_, F> {
    fn with_edits<T>(&mut self, count: u64, run: impl FnOnce(&mut Self) -> T) -> T {
        let parent = self.edit_limit;
        self.edit_limit = parent.min(self.record.edits.saturating_add(count));
        let result = run(self);
        self.edit_limit = parent;
        result
    }
    fn remaining_scores(&self) -> Option<u64> {
        self.limit
            .map(|limit| limit.saturating_sub(self.record.scores))
    }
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
        self.interrupted |= self.record.edits >= self.edit_limit;
        if !self.poll() {
            return false;
        }
        self.record.edits += 1;
        true
    }
}
