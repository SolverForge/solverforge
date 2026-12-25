//! Test-only challenger. No runtime policy or production reward changes.
use crate::heuristic::r#move::MoveAffectedEntity;
use std::num::NonZeroU64;

#[derive(Default)]
struct Commit {
    generation: Option<NonZeroU64>,
    edits: Vec<(usize, usize, String)>,
    path: Vec<(usize, usize)>,
}

#[derive(Default)]
pub(crate) struct Study {
    previous: Commit,
    current: Commit,
    pub(crate) incumbent: bool,
}

impl Study {
    pub(crate) fn begin(&mut self, generation: Option<NonZeroU64>) {
        self.current.generation = generation;
        self.current.edits.clear();
        self.current.path.clear();
    }
    pub(crate) fn edit(&mut self, edit: MoveAffectedEntity<'_>) {
        if self.current.edits.len() < 16 {
            self.current.edits.push((
                edit.descriptor_index,
                edit.entity_index,
                edit.variable_name.to_owned(),
            ));
        }
    }
    pub(crate) fn recipient(&mut self, key: usize, lane: usize, gain: u128) -> Option<usize> {
        self.current.path.push((key, lane));
        if !self.incumbent
            || gain != 4
            || self.previous.generation?.get().checked_add(1)? != self.current.generation?.get()
        {
            return None;
        }
        let (_, prior) = self
            .previous
            .path
            .iter()
            .find(|&&(k, i)| k == key && i != lane)?;
        self.current
            .edits
            .iter()
            .any(|e| self.previous.edits.contains(e))
            .then_some(*prior)
    }
    pub(crate) fn finish(&mut self) {
        std::mem::swap(&mut self.previous, &mut self.current);
        self.incumbent = false;
    }
}
thread_local! {pub(crate) static ENABLED:std::cell::Cell<bool>=const{std::cell::Cell::new(false)};}
