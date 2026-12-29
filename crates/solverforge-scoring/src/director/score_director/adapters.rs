use solverforge_core::domain::{PlanningSolution, SolutionDescriptor};
use solverforge_core::score::Score;

use super::descriptor::DirectorDescriptor;
use super::incremental::ScoreDirector;
use super::weight_mode::WeightMode;
use crate::api::constraint_set::{ConstraintMetadata, ConstraintSet, EditCoupling, ListField};
use crate::director::Director;

impl<S, C, Desc, M> std::fmt::Debug for ScoreDirector<S, C, Desc, M>
where
    S: PlanningSolution + std::fmt::Debug,
    S::Score: std::fmt::Debug,
    C: ConstraintSet<S, S::Score>,
    Desc: DirectorDescriptor,
    M: WeightMode,
{
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ScoreDirector")
            .field("initialized", &self.is_initialized())
            .field("cached_score", &self.get_score())
            .field("constraint_count", &self.constraint_count())
            .field("weighted", &M::WEIGHTED)
            .field(
                "forks_replicas",
                &(self.constraint_builder.is_some() && self.solution_descriptor.share().is_some()),
            )
            .finish()
    }
}

impl<S, C, Desc, M> Director<S> for ScoreDirector<S, C, Desc, M>
where
    S: PlanningSolution,
    S::Score: Score,
    C: ConstraintSet<S, S::Score> + Send,
    Desc: DirectorDescriptor + Send,
    M: WeightMode,
{
    fn penalized_rows(
        &self,
        descriptor: usize,
        subset: Option<&[usize]>,
        rows: &mut Vec<usize>,
    ) -> usize {
        rows.clear();
        if !self.initialized {
            return 0;
        }
        let visited = self.constraints.append_penalized_rows_all(
            &self.working_solution,
            descriptor,
            subset,
            self.weight_mode.bound_weights(),
            rows,
        );
        rows.sort_unstable();
        rows.dedup();
        visited
    }
    fn precedence_timing(&self, descriptor: usize) -> Option<crate::PrecedenceTiming<'_>> {
        if !self.initialized {
            return None;
        }
        self.constraints
            .precedence_timing_all(descriptor, self.weight_mode.bound_weights())
    }

    fn penalized_sequences(
        &self,
        descriptor: usize,
        members: &mut Vec<crate::SequenceMember>,
    ) -> usize {
        members.clear();
        if !self.initialized {
            return 0;
        }
        self.constraints.append_penalized_sequences_all(
            descriptor,
            self.weight_mode.bound_weights(),
            members,
        )
    }

    fn working_solution(&self) -> &S {
        self.working_solution()
    }

    fn working_solution_mut(&mut self) -> &mut S {
        self.working_solution_mut()
    }

    fn calculate_score(&mut self) -> S::Score {
        self.calculate_score_impl()
    }

    fn fresh_score(&self) -> Option<S::Score> {
        Some(self.fresh_score_impl())
    }

    fn set_score_assertion(&mut self, enabled: bool) {
        self.score_assertion = enabled;
    }

    fn solution_descriptor(&self) -> &SolutionDescriptor {
        self.solution_descriptor.solution_descriptor()
    }

    fn clone_working_solution(&self) -> S {
        self.clone_working_solution_impl()
    }

    fn before_variable_changed(&mut self, descriptor_index: usize, entity_index: usize) {
        self.before_variable_changed_impl(descriptor_index, entity_index);
    }

    fn after_list_splices(&mut self, descriptor: usize, splices: &[crate::ListSplice]) {
        if !self.initialized || splices.is_empty() {
            return;
        }
        self.constraints
            .prepare_list_splices_all(descriptor, splices);
        for group in splices.chunk_by(|a, b| a.owner == b.owner) {
            self.after_variable_changed_impl(descriptor, group[0].owner);
        }
    }

    fn after_variable_changed(&mut self, descriptor_index: usize, entity_index: usize) {
        self.after_variable_changed_impl(descriptor_index, entity_index);
    }

    fn entity_count(&self, descriptor_index: usize) -> Option<usize> {
        Some((self.entity_counter)(
            &self.working_solution,
            descriptor_index,
        ))
    }

    fn total_entity_count(&self) -> Option<usize> {
        let count: usize = (0..self
            .solution_descriptor
            .solution_descriptor()
            .entity_descriptors
            .len())
            .map(|i| (self.entity_counter)(&self.working_solution, i))
            .sum();
        Some(count)
    }

    fn constraint_metadata(&self) -> Vec<ConstraintMetadata<'_>> {
        self.constraint_metadata()
    }

    fn is_incremental(&self) -> bool {
        true
    }

    fn edit_coupling(&self, descriptor_index: usize, list: ListField<S>) -> EditCoupling {
        self.constraints
            .edit_coupling_all(&self.working_solution, descriptor_index, list)
    }

    fn snapshot_score_state(&self) -> crate::director::DirectorScoreState<S::Score> {
        self.snapshot_score_state_impl()
    }

    fn restore_score_state(&mut self, state: crate::director::DirectorScoreState<S::Score>) {
        self.restore_score_state_impl(state);
    }

    fn reset(&mut self) {
        self.reset_impl();
    }

    fn fork_replica(&self) -> Option<Self> {
        self.fork_replica_impl()
    }

    fn fork_for_solution(&self, solution: S) -> Option<Self> {
        self.fork_for_solution_impl(solution)
    }
}
