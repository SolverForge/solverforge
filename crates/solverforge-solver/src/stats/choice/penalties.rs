//! Phase-local reverse membership. Trials and evaluator replicas never write it.
use solverforge_core::domain::PlanningSolution;
use solverforge_core::fast_hash::{FastMap, FastSet};
use std::num::NonZeroU64;

#[cfg(test)]
mod tests;

#[derive(Default)]
struct Source {
    active: FastSet<usize>,
    dirty: FastSet<usize>,
    initialized: bool,
}

#[derive(Default)]
pub(crate) struct Penalties {
    sources: FastMap<usize, Source>,
    scratch: Vec<usize>,
    subset: Vec<usize>,
    generation: Option<NonZeroU64>,
}

impl Penalties {
    fn synchronize(&mut self, generation: NonZeroU64) {
        if self.generation != Some(generation) {
            // Working-solution replacement or a write outside this phase.
            self.sources.clear();
            self.generation = Some(generation);
        }
    }

    pub(crate) fn refresh(
        &mut self,
        generation: NonZeroU64,
        descriptor: usize,
        query: impl FnOnce(usize, Option<&[usize]>, &mut Vec<usize>) -> usize,
    ) -> usize {
        self.synchronize(generation);
        let source = self.sources.entry(descriptor).or_default();
        let changed = if source.initialized {
            if source.dirty.is_empty() {
                return 0;
            }
            self.subset.clear();
            self.subset.extend(source.dirty.drain());
            self.subset.sort_unstable();
            for row in &self.subset {
                source.active.remove(row);
            }
            Some(self.subset.as_slice())
        } else {
            None
        };
        self.scratch.clear();
        let visits = query(descriptor, changed, &mut self.scratch);
        source.active.extend(self.scratch.drain(..));
        // A nonempty dirty subset with no inspections leaves membership unknown.
        source.initialized = visits != 0;
        if !source.initialized {
            self.sources.remove(&descriptor);
        }
        visits
    }

    pub(crate) fn active(&self, descriptor: usize) -> Option<&FastSet<usize>> {
        self.sources
            .get(&descriptor)
            .filter(|s| s.initialized && s.dirty.is_empty())
            .map(|s| &s.active)
    }

    pub(crate) fn commit(&mut self, previous: Option<NonZeroU64>, visit: impl FnOnce(&mut Self)) {
        if self.sources.is_empty() {
            return;
        }
        if previous.is_none() || previous != self.generation {
            self.sources.clear();
            return;
        }
        self.generation = previous.and_then(|g| NonZeroU64::new(g.get().wrapping_add(1)));
        visit(self);
    }

    pub(crate) fn changed_with_shadows<S: PlanningSolution>(
        &mut self,
        solution: &S,
        descriptor: usize,
        row: usize,
        scalar: bool,
    ) {
        self.changed(descriptor, row, scalar);
        if self.sources.is_empty() {
            return;
        }
        // The director refreshes held elements even for a scalar edit on a list
        // owner. Only a list edit can change the held slice during replay.
        if let Some((source, elements)) = solution.list_shadow_elements(descriptor, row) {
            if S::HAS_CASCADING_SHADOWS {
                // Dependents may belong to other owners of the same source.
                self.sources.remove(&source);
            } else if let Some(index) = self.sources.get_mut(&source) {
                index.dirty.extend(elements.iter().copied());
            }
        }
    }

    pub(crate) fn changed(&mut self, descriptor: usize, row: usize, scalar: bool) {
        if !scalar {
            // List edits can also rewrite shadow rows outside the move's owner set.
            self.sources.clear();
        } else if let Some(source) = self.sources.get_mut(&descriptor) {
            if source.initialized {
                source.dirty.insert(row);
            }
        }
    }
}
