use std::borrow::Cow;

use solverforge_core::domain::{PlanningSolution, SolutionDescriptor};
use solverforge_scoring::{ConstraintMetadata, Director, DirectorScoreState};

/// A speculative working solution over a shared director. The solution is
/// copied on the first write, so a check that rejects before any edit copies
/// nothing; the descriptor and constraint identities stay borrowed from the
/// source. The type names the lifetime rather than the source director, so a
/// preview of a preview keeps the same type.
pub(crate) struct SequentialPreviewDirector<'a, S: PlanningSolution> {
    working_solution: Cow<'a, S>,
    descriptor: &'a SolutionDescriptor,
    constraint_metadata: Vec<ConstraintMetadata<'a>>,
    entity_counts: Vec<Option<usize>>,
    total_entity_count: Option<usize>,
}

impl<'a, S: PlanningSolution> SequentialPreviewDirector<'a, S> {
    pub(crate) fn from_director<D: Director<S>>(score_director: &'a D) -> Self {
        let descriptor = score_director.solution_descriptor();
        let entity_counts = (0..descriptor.entity_descriptor_count())
            .map(|descriptor_index| score_director.entity_count(descriptor_index))
            .collect();

        Self {
            working_solution: Cow::Borrowed(score_director.working_solution()),
            descriptor,
            constraint_metadata: score_director.constraint_metadata(),
            entity_counts,
            total_entity_count: score_director.total_entity_count(),
        }
    }
}

impl<S: PlanningSolution> Director<S> for SequentialPreviewDirector<'_, S> {
    fn working_solution(&self) -> &S {
        &self.working_solution
    }

    fn working_solution_mut(&mut self) -> &mut S {
        self.working_solution.to_mut()
    }

    fn calculate_score(&mut self) -> S::Score {
        panic!("preview directors are only for selector generation")
    }

    fn solution_descriptor(&self) -> &SolutionDescriptor {
        self.descriptor
    }

    fn clone_working_solution(&self) -> S {
        S::clone(&self.working_solution)
    }

    fn before_variable_changed(&mut self, _descriptor_index: usize, _entity_index: usize) {
        self.working_solution.to_mut().set_score(None);
    }

    fn after_variable_changed(&mut self, descriptor_index: usize, entity_index: usize) {
        self.working_solution
            .to_mut()
            .update_entity_shadows(descriptor_index, entity_index);
        self.working_solution.to_mut().set_score(None);
    }

    fn entity_count(&self, descriptor_index: usize) -> Option<usize> {
        self.entity_counts.get(descriptor_index).copied().flatten()
    }

    fn total_entity_count(&self) -> Option<usize> {
        self.total_entity_count
    }

    fn constraint_metadata(&self) -> Vec<ConstraintMetadata<'_>> {
        self.constraint_metadata.to_vec()
    }

    fn is_incremental(&self) -> bool {
        false
    }

    fn snapshot_score_state(&self) -> DirectorScoreState<S::Score> {
        DirectorScoreState {
            solution_score: self.working_solution.score(),
            committed_score: self.working_solution.score(),
            initialized: self.working_solution.score().is_some(),
        }
    }

    fn restore_score_state(&mut self, state: DirectorScoreState<S::Score>) {
        self.working_solution
            .to_mut()
            .set_score(state.solution_score);
    }
}
