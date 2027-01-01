//! Public pair references and private retained products share candidate dispatch.
use super::*;
use crate::builder::selector::types::{CompositionView, SequentialMoveCarrier};

macro_rules! candidate_move {
    ($view:ident, $carrier:ident $(, $nested:ident)?) => {
        impl<S, M> Move<S> for $view<'_, S, M>
        where
            S: PlanningSolution,
            M: $carrier<S>,
        {
            type Undo = MoveCandidateUndo<M::Undo>;

            fn is_doable<D: Director<S>>(&self, score_director: &D) -> bool {
                match self {
                    Self::Borrowed(mov) => mov.is_doable(score_director),
                    Self::Sequential(mov) => mov.is_doable(score_director),
                }
            }

            fn is_doable_with_working_preview<D: Director<S>>(&self, score_director: &mut D) -> bool {
                match self {
                    Self::Borrowed(mov) => mov.is_doable_with_working_preview(score_director),
                    Self::Sequential(mov) => mov.is_doable_with_working_preview(score_director),
                }
            }

            fn do_move<D: Director<S>>(&self, score_director: &mut D) -> Self::Undo {
                match self {
                    Self::Borrowed(mov) => MoveCandidateUndo::Borrowed(mov.do_move(score_director)),
                    Self::Sequential(mov) => {
                        let (first, second) = mov.do_move(score_director);
                        MoveCandidateUndo::Sequential { first, second }
                    }
                }
            }

            fn undo_move<D: Director<S>>(&self, score_director: &mut D, undo: Self::Undo) {
                match (self, undo) {
                    (Self::Borrowed(mov), MoveCandidateUndo::Borrowed(undo)) => {
                        mov.undo_move(score_director, undo);
                    }
                    (Self::Sequential(mov), MoveCandidateUndo::Sequential { first, second }) => {
                        mov.undo_move(score_director, (first, second));
                    }
                    _ => panic!("move candidate undo shape must match candidate shape"),
                }
            }

            fn descriptor_index(&self) -> usize {
                match self {
                    Self::Borrowed(mov) => mov.descriptor_index(),
                    Self::Sequential(mov) => mov.descriptor_index(),
                }
            }

            fn entity_indices(&self) -> &[usize] {
                match self {
                    Self::Borrowed(mov) => mov.entity_indices(),
                    Self::Sequential(mov) => mov.entity_indices(),
                }
            }

            fn variable_name(&self) -> &str {
                match self {
                    Self::Borrowed(mov) => mov.variable_name(),
                    Self::Sequential(mov) => mov.variable_name(),
                }
            }

            fn candidate_trace_identity(&self) -> Option<crate::stats::CandidateTraceIdentity> {
                match self {
                    Self::Borrowed(mov) => mov.candidate_trace_identity(),
                    Self::Sequential(mov) => mov.candidate_trace_identity(),
                }
            }

            fn telemetry_label(&self) -> &'static str {
                match self {
                    Self::Borrowed(mov) => mov.telemetry_label(),
                    Self::Sequential(mov) => mov.telemetry_label(),
                }
            }

            fn requires_hard_improvement(&self) -> bool {
                match self {
                    Self::Borrowed(mov) => mov.requires_hard_improvement(),
                    Self::Sequential(mov) => mov.requires_hard_improvement(),
                }
            }

            fn requires_score_improvement(&self) -> bool {
                match self {
                    Self::Borrowed(mov) => mov.requires_score_improvement(),
                    Self::Sequential(mov) => mov.requires_score_improvement(),
                }
            }

            fn left_solution_unchanged(&self, undo: &Self::Undo) -> bool {
                match (self, undo) {
                    (Self::Borrowed(mov), MoveCandidateUndo::Borrowed(undo)) => {
                        mov.left_solution_unchanged(undo)
                    }
                    (Self::Sequential(mov), MoveCandidateUndo::Sequential { first, second }) => {
                        $( !mov.$nested() && )? mov.first().left_solution_unchanged(first)
                            && mov.second().left_solution_unchanged(second)
                    }
                    _ => panic!("move candidate undo shape must match candidate shape"),
                }
            }

            fn left_lists_reversed<D: Director<S>>(&self, undo: &Self::Undo, score_director: &D) -> bool {
                match (self, undo) {
                    (Self::Borrowed(mov), MoveCandidateUndo::Borrowed(undo)) => {
                        mov.left_lists_reversed(undo, score_director)
                    }
                    (Self::Sequential(mov), MoveCandidateUndo::Sequential { first, second }) => {
                        $( !mov.$nested() && )? mov.first().left_lists_reversed(first, score_director)
                            && mov.second().left_lists_reversed(second, score_director)
                    }
                    _ => panic!("move candidate undo shape must match candidate shape"),
                }
            }

            fn tabu_signature<D: Director<S>>(
                &self,
                score_director: &D,
            ) -> Cow<'_, crate::heuristic::r#move::MoveTabuSignature> {
                match self {
                    Self::Borrowed(mov) => mov.tabu_signature(score_director),
                    Self::Sequential(mov) => mov.tabu_signature(score_director),
                }
            }

            fn for_each_affected_entity<V: FnMut(crate::heuristic::r#move::MoveAffectedEntity<'_>)>(
                &self,
                visitor: &mut V,
            ) {
                match self {
                    Self::Borrowed(mov) => mov.for_each_affected_entity(visitor),
                    Self::Sequential(mov) => mov.for_each_affected_entity(visitor),
                }
            }
        }
    };
}

candidate_move!(MoveCandidateRef, Move);
candidate_move!(CompositionView, SequentialMoveCarrier, is_nested);
