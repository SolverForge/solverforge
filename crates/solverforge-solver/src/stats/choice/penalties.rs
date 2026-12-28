//! Phase-local reverse membership. Trials and evaluator replicas never write it.
use solverforge_core::fast_hash::{FastMap, FastSet};
use std::num::NonZeroU64;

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
        source.initialized = visits != 0 || changed.is_some();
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
