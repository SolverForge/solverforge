//! `ConstraintSet` for an [`OrderedConstraintSetChain`], which interleaves its
//! members' results in authored order.

use std::collections::VecDeque;

use solverforge_core::score::Score;
use solverforge_core::ConstraintRef;

use super::super::edit_coupling::{EditCoupling, ListField};
use super::super::incremental::ConstraintSet;
use super::super::metadata::{ConstraintMetadata, ConstraintResult};
use super::{ConstraintSetSource, OrderedConstraintSetChain};
use crate::api::analysis::ConstraintAnalysis;
use crate::constraint::score_sum::{checked, ScoreSum};

impl<S, Sc, Left, Right> ConstraintSet<S, Sc> for OrderedConstraintSetChain<Left, Right>
where
    S: Send + Sync,
    Sc: Score,
    Left: ConstraintSet<S, Sc>,
    Right: ConstraintSet<S, Sc>,
{
    #[inline]
    fn evaluate_all(&self, solution: &S) -> Sc {
        self.left.evaluate_all(solution) + self.right.evaluate_all(solution)
    }

    #[inline]
    fn constraint_count(&self) -> usize {
        self.left.constraint_count() + self.right.constraint_count()
    }

    fn edit_coupling_all(
        &self,
        solution: &S,
        descriptor_index: usize,
        list: ListField<S>,
    ) -> EditCoupling {
        self.left
            .edit_coupling_all(solution, descriptor_index, list)
            .and(
                self.right
                    .edit_coupling_all(solution, descriptor_index, list),
            )
    }

    fn constraint_metadata_entries(&self) -> Vec<ConstraintMetadata<'_>> {
        let mut left = VecDeque::from(self.left.constraint_metadata_entries());
        let mut right = VecDeque::from(self.right.constraint_metadata_entries());
        let mut metadata = Vec::new();
        for source in &self.order {
            match source {
                ConstraintSetSource::Left => {
                    let Some(candidate) = left.pop_front() else {
                        panic!("ordered constraint set source order does not match metadata");
                    };
                    metadata.push(candidate);
                }
                ConstraintSetSource::Right {
                    metadata_entry_count,
                    ..
                } => {
                    for _ in 0..*metadata_entry_count {
                        let Some(candidate) = right.pop_front() else {
                            panic!("ordered constraint set source order does not match metadata");
                        };
                        metadata.push(candidate);
                    }
                }
            }
        }
        assert!(
            left.is_empty() && right.is_empty(),
            "ordered constraint set source order does not consume every metadata entry"
        );
        metadata
    }

    fn evaluate_each<'a>(&'a self, solution: &S) -> Vec<ConstraintResult<'a, Sc>> {
        self.interleave(
            self.left.evaluate_each(solution),
            self.right.evaluate_each(solution),
            "constraint results",
        )
    }

    fn evaluate_detailed<'a>(&'a self, solution: &S) -> Vec<ConstraintAnalysis<'a, Sc>> {
        self.interleave(
            self.left.evaluate_detailed(solution),
            self.right.evaluate_detailed(solution),
            "constraint analyses",
        )
    }

    #[inline]
    fn initialize_all(&mut self, solution: &S) -> Sc {
        self.left.initialize_all(solution) + self.right.initialize_all(solution)
    }

    #[inline]
    fn on_insert_all(&mut self, solution: &S, entity_index: usize, descriptor_index: usize) -> Sc {
        checked(self.on_insert_all_overflowing(solution, entity_index, descriptor_index))
    }

    #[inline]
    fn on_insert_all_overflowing(
        &mut self,
        solution: &S,
        entity_index: usize,
        descriptor_index: usize,
    ) -> (Sc, bool) {
        let mut delta = ScoreSum::new();
        delta.add_parts(self.left.on_insert_all_overflowing(
            solution,
            entity_index,
            descriptor_index,
        ));
        delta.add_parts(self.right.on_insert_all_overflowing(
            solution,
            entity_index,
            descriptor_index,
        ));
        delta.into_parts()
    }

    #[inline]
    fn on_retract_all(&mut self, solution: &S, entity_index: usize, descriptor_index: usize) -> Sc {
        checked(self.on_retract_all_overflowing(solution, entity_index, descriptor_index))
    }

    #[inline]
    fn on_retract_all_overflowing(
        &mut self,
        solution: &S,
        entity_index: usize,
        descriptor_index: usize,
    ) -> (Sc, bool) {
        let mut delta = ScoreSum::new();
        delta.add_parts(self.left.on_retract_all_overflowing(
            solution,
            entity_index,
            descriptor_index,
        ));
        delta.add_parts(self.right.on_retract_all_overflowing(
            solution,
            entity_index,
            descriptor_index,
        ));
        delta.into_parts()
    }

    #[inline]
    fn reset_all(&mut self) {
        self.left.reset_all();
        self.right.reset_all();
    }

    chain_weighted_deltas!();

    fn evaluate_each_weighted<'a>(
        &'a self,
        solution: &S,
        multipliers: &[u32],
    ) -> Vec<ConstraintResult<'a, Sc>> {
        let (left, right) = multipliers.split_at(self.left.constraint_count());
        self.interleave(
            self.left.evaluate_each_weighted(solution, left),
            self.right.evaluate_each_weighted(solution, right),
            "constraint results",
        )
    }

    fn evaluate_detailed_weighted<'a>(
        &'a self,
        solution: &S,
        multipliers: &[u32],
    ) -> Vec<ConstraintAnalysis<'a, Sc>> {
        let (left, right) = multipliers.split_at(self.left.constraint_count());
        self.interleave(
            self.left.evaluate_detailed_weighted(solution, left),
            self.right.evaluate_detailed_weighted(solution, right),
            "constraint analyses",
        )
    }
}
