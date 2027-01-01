//! Random ruin samples can refer to the same frozen permutation. Only the
//! first draw transfers it; outstanding and future draws keep its store ID live.
use super::{CandidateId, RuntimeScalarCursorState, RuntimeScalarNeighborhoodCursor};
use solverforge_core::domain::PlanningSolution;

#[derive(Default)]
pub(super) struct Draw {
    // Indexed by draw ordinal. None once retired.
    pub(super) source: Option<usize>,
    // Indexed by source ordinal, independently of the draw in this slot.
    pub(super) remaining: usize,
    pub(super) stored: Option<CandidateId>,
}

impl<S: PlanningSolution> RuntimeScalarNeighborhoodCursor<'_, S> {
    fn pending(&self, id: CandidateId) -> bool {
        matches!(&self.state, RuntimeScalarCursorState::RuinRecreate(cursor) if !cursor.schedule.is_empty() && id.index() >= cursor.offset)
    }

    fn schedule(&self) -> &[Draw] {
        match &self.state {
            RuntimeScalarCursorState::RuinRecreate(cursor) => &cursor.schedule,
            _ => &[],
        }
    }

    fn schedule_mut(&mut self) -> &mut [Draw] {
        match &mut self.state {
            RuntimeScalarCursorState::RuinRecreate(cursor) => &mut cursor.schedule,
            _ => &mut [],
        }
    }

    pub(crate) fn bind_draw(&mut self, draw: CandidateId, stored: CandidateId) {
        let schedule = self.schedule_mut();
        let source = schedule[draw.index()].source.expect("live first draw");
        debug_assert!(schedule[source].stored.is_none());
        schedule[source].stored = Some(stored);
    }

    pub(crate) fn draw_source(&self, id: CandidateId) -> Option<CandidateId> {
        if self.pending(id) {
            return None;
        }
        let schedule = self.schedule();
        if schedule.is_empty() {
            return Some(id);
        }
        schedule[schedule.get(id.index())?.source?].stored
    }

    pub(crate) fn release_draw(&mut self, id: CandidateId) -> Option<(CandidateId, bool)> {
        if self.pending(id) {
            return None;
        }
        let schedule = self.schedule_mut();
        if schedule.is_empty() {
            return Some((id, true));
        }
        let source = schedule.get_mut(id.index())?.source.take()?;
        let entry = &mut schedule[source];
        let stored = entry.stored?;
        entry.remaining -= 1;
        Some((stored, entry.remaining == 0))
    }

    pub(crate) fn select_source(&mut self, stored: CandidateId) {
        let entry = self
            .schedule_mut()
            .iter_mut()
            .find(|entry| entry.stored == Some(stored))
            .expect("selected draw must have a stored source");
        entry.stored = None;
        entry.remaining = 0;
    }
}
