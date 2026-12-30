//! One owned move carrier for compiled local-search leaves.

use crate::heuristic::r#move::list_kernel::{Control, RepairBudget, RuinUndo};
use std::borrow::Cow;
use std::fmt::{self, Debug};

use solverforge_core::domain::PlanningSolution;
use solverforge_core::score::Score;
use solverforge_scoring::Director;

use crate::builder::selector::types::SequentialMoveCarrier;
use crate::heuristic::r#move::{
    CompoundScalarMove, Move, MoveAffectedEntity, MoveTabuSignature, RuntimeCompoundMove,
    SequentialCompositeMove,
};
use crate::heuristic::selector::nearby_list_change::CrossEntityDistanceMeter;
use crate::heuristic::selector::scalar_neighborhood::RuntimeScalarMove;
use crate::stats::CandidateTraceIdentity;

use super::super::RuntimeListMove;

/// Fully concrete carrier for scalar, list, assignment-group, provider, and
/// selected Cartesian moves. It is the only carrier produced by compiled
/// local-search lowering; no second selector union is rebuilt beside it.
#[allow(clippy::large_enum_variant)]
pub(crate) enum RuntimeNeighborhoodMove<'a, S, V, DM, IDM>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    S::Score: Score,
    V: Clone + PartialEq + Send + Sync + Debug + 'static,
    DM: Clone + Send + Sync + Debug + CrossEntityDistanceMeter<S>,
    IDM: Clone + Send + Sync + Debug + CrossEntityDistanceMeter<S>,
{
    Scalar(RuntimeScalarMove<'a, S>),
    List(RuntimeListMove<'a, S, V, DM, IDM>),
    Grouped(CompoundScalarMove<'a, S>),
    Provider(RuntimeCompoundMove<'a, S>),
    // Internal flat-store coordinate resolved before lending a product.
    Draw(usize),
    Sequential(SequentialCompositeMove<S, Self>),
}

pub(crate) enum RuntimeNeighborhoodMoveUndo<'a, S, V, DM, IDM>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    S::Score: Score,
    V: Clone + PartialEq + Send + Sync + Debug + 'static,
    DM: Clone + Send + Sync + Debug + CrossEntityDistanceMeter<S>,
    IDM: Clone + Send + Sync + Debug + CrossEntityDistanceMeter<S>,
{
    Indexed(Vec<Self>),
    Leaf(RuntimeNeighborhoodLeafUndo<'a, S, V, DM, IDM>),
    Sequential(Vec<RuntimeNeighborhoodLeafUndo<'a, S, V, DM, IDM>>),
}

pub(crate) enum RuntimeNeighborhoodLeafUndo<'a, S, V, DM, IDM>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    S::Score: Score,
    V: Clone + PartialEq + Send + Sync + Debug + 'static,
    DM: Clone + Send + Sync + Debug + CrossEntityDistanceMeter<S>,
    IDM: Clone + Send + Sync + Debug + CrossEntityDistanceMeter<S>,
{
    Scalar(<RuntimeScalarMove<'a, S> as Move<S>>::Undo),
    List(<RuntimeListMove<'a, S, V, DM, IDM> as Move<S>>::Undo),
    Grouped(<CompoundScalarMove<'a, S> as Move<S>>::Undo),
    Provider(<RuntimeCompoundMove<'a, S> as Move<S>>::Undo),
}

impl<'a, S, V, DM, IDM> Debug for RuntimeNeighborhoodMove<'a, S, V, DM, IDM>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    S::Score: Score,
    V: Clone + PartialEq + Send + Sync + Debug + 'static,
    DM: Clone + Send + Sync + Debug + CrossEntityDistanceMeter<S>,
    IDM: Clone + Send + Sync + Debug + CrossEntityDistanceMeter<S>,
{
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Draw(i) => formatter.debug_tuple("Draw").field(i).finish(),
            Self::Scalar(mov) => formatter
                .debug_tuple("RuntimeNeighborhoodMove::Scalar")
                .field(mov)
                .finish(),
            Self::List(mov) => formatter
                .debug_tuple("RuntimeNeighborhoodMove::List")
                .field(mov)
                .finish(),
            Self::Grouped(mov) => formatter
                .debug_tuple("RuntimeNeighborhoodMove::Grouped")
                .field(mov)
                .finish(),
            Self::Provider(mov) => formatter
                .debug_tuple("RuntimeNeighborhoodMove::Provider")
                .field(mov)
                .finish(),
            Self::Sequential(mov) => formatter
                .debug_tuple("RuntimeNeighborhoodMove::Sequential")
                .field(mov)
                .finish(),
        }
    }
}

impl<'a, S, V, DM, IDM> Move<S> for RuntimeNeighborhoodMove<'a, S, V, DM, IDM>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    S::Score: Score,
    V: Clone + PartialEq + Send + Sync + Debug + 'static,
    DM: Clone + Send + Sync + Debug + CrossEntityDistanceMeter<S>,
    IDM: Clone + Send + Sync + Debug + CrossEntityDistanceMeter<S>,
{
    type Undo = RuntimeNeighborhoodMoveUndo<'a, S, V, DM, IDM>;

    fn is_doable<D: Director<S>>(&self, score_director: &D) -> bool {
        match self {
            Self::Scalar(mov) => mov.is_doable(score_director),
            Self::List(mov) => mov.is_doable(score_director),
            Self::Grouped(mov) => mov.is_doable(score_director),
            Self::Draw(_) => unreachable!("unresolved draw"),
            Self::Provider(mov) => mov.is_doable(score_director),
            Self::Sequential(mov) => mov.is_doable(score_director),
        }
    }

    fn is_doable_with_working_preview<D: Director<S>>(&self, score_director: &mut D) -> bool {
        match self {
            Self::Scalar(mov) => mov.is_doable_with_working_preview(score_director),
            Self::List(mov) => mov.is_doable_with_working_preview(score_director),
            Self::Grouped(mov) => mov.is_doable_with_working_preview(score_director),
            Self::Draw(_) => unreachable!("unresolved draw"),
            Self::Provider(mov) => mov.is_doable_with_working_preview(score_director),
            Self::Sequential(mov) => mov.is_doable_with_working_preview(score_director),
        }
    }

    fn do_move<D: Director<S>>(&self, score_director: &mut D) -> Self::Undo {
        if matches!(self, Self::Sequential(_)) {
            let mut trail = Vec::with_capacity(self.leaf_count());
            self.apply_to_trail(score_director, &mut trail);
            RuntimeNeighborhoodMoveUndo::Sequential(trail)
        } else {
            RuntimeNeighborhoodMoveUndo::Leaf(self.apply_leaf(score_director))
        }
    }

    fn undo_move<D: Director<S>>(&self, score_director: &mut D, undo: Self::Undo) {
        self.rollback(score_director, undo, None);
    }

    fn descriptor_index(&self) -> usize {
        match self {
            Self::Scalar(mov) => mov.descriptor_index(),
            Self::List(mov) => mov.descriptor_index(),
            Self::Grouped(mov) => mov.descriptor_index(),
            Self::Draw(_) => unreachable!("unresolved draw"),
            Self::Provider(mov) => mov.descriptor_index(),
            Self::Sequential(mov) => mov.descriptor_index(),
        }
    }

    fn entity_indices(&self) -> &[usize] {
        match self {
            Self::Scalar(mov) => mov.entity_indices(),
            Self::List(mov) => mov.entity_indices(),
            Self::Grouped(mov) => mov.entity_indices(),
            Self::Draw(_) => unreachable!("unresolved draw"),
            Self::Provider(mov) => mov.entity_indices(),
            Self::Sequential(mov) => mov.entity_indices(),
        }
    }

    fn variable_name(&self) -> &str {
        match self {
            Self::Scalar(mov) => mov.variable_name(),
            Self::List(mov) => mov.variable_name(),
            Self::Grouped(mov) => mov.variable_name(),
            Self::Draw(_) => unreachable!("unresolved draw"),
            Self::Provider(mov) => mov.variable_name(),
            Self::Sequential(mov) => mov.variable_name(),
        }
    }

    fn telemetry_label(&self) -> &'static str {
        match self {
            Self::Scalar(mov) => mov.telemetry_label(),
            Self::List(mov) => mov.telemetry_label(),
            Self::Grouped(mov) => mov.telemetry_label(),
            Self::Draw(_) => unreachable!("unresolved draw"),
            Self::Provider(mov) => mov.telemetry_label(),
            Self::Sequential(mov) => mov.telemetry_label(),
        }
    }

    /// A leaf answers for itself; a sequential trail answers `false`.
    fn left_solution_unchanged(&self, undo: &Self::Undo) -> bool {
        match (self, undo) {
            (
                Self::Scalar(mov),
                RuntimeNeighborhoodMoveUndo::Leaf(RuntimeNeighborhoodLeafUndo::Scalar(undo)),
            ) => mov.left_solution_unchanged(undo),
            (
                Self::List(mov),
                RuntimeNeighborhoodMoveUndo::Leaf(RuntimeNeighborhoodLeafUndo::List(undo)),
            ) => mov.left_solution_unchanged(undo),
            (
                Self::Grouped(mov),
                RuntimeNeighborhoodMoveUndo::Leaf(RuntimeNeighborhoodLeafUndo::Grouped(undo)),
            ) => mov.left_solution_unchanged(undo),
            _ => false,
        }
    }

    /// A list leaf answers for itself; every other move answers `false`.
    fn left_lists_reversed<D: Director<S>>(&self, undo: &Self::Undo, score_director: &D) -> bool {
        match (self, undo) {
            (
                Self::List(mov),
                RuntimeNeighborhoodMoveUndo::Leaf(RuntimeNeighborhoodLeafUndo::List(undo)),
            ) => mov.left_lists_reversed(undo, score_director),
            _ => false,
        }
    }

    fn requires_hard_improvement(&self) -> bool {
        match self {
            Self::Scalar(mov) => mov.requires_hard_improvement(),
            Self::List(mov) => mov.requires_hard_improvement(),
            Self::Grouped(mov) => mov.requires_hard_improvement(),
            Self::Draw(_) => unreachable!("unresolved draw"),
            Self::Provider(mov) => mov.requires_hard_improvement(),
            Self::Sequential(mov) => mov.requires_hard_improvement(),
        }
    }

    fn requires_score_improvement(&self) -> bool {
        match self {
            Self::Scalar(mov) => mov.requires_score_improvement(),
            Self::List(mov) => mov.requires_score_improvement(),
            Self::Grouped(mov) => mov.requires_score_improvement(),
            Self::Draw(_) => unreachable!("unresolved draw"),
            Self::Provider(mov) => mov.requires_score_improvement(),
            Self::Sequential(mov) => mov.requires_score_improvement(),
        }
    }

    fn tabu_signature<D: Director<S>>(&self, score_director: &D) -> Cow<'_, MoveTabuSignature> {
        match self {
            Self::Scalar(mov) => mov.tabu_signature(score_director),
            Self::List(mov) => mov.tabu_signature(score_director),
            Self::Grouped(mov) => mov.tabu_signature(score_director),
            Self::Draw(_) => unreachable!("unresolved draw"),
            Self::Provider(mov) => mov.tabu_signature(score_director),
            Self::Sequential(mov) => mov.tabu_signature(score_director),
        }
    }

    fn candidate_trace_identity(&self) -> Option<CandidateTraceIdentity> {
        match self {
            Self::Scalar(mov) => mov.candidate_trace_identity(),
            Self::List(mov) => mov.candidate_trace_identity(),
            Self::Grouped(mov) => mov.candidate_trace_identity(),
            Self::Draw(_) => unreachable!("unresolved draw"),
            Self::Provider(mov) => mov.candidate_trace_identity(),
            Self::Sequential(mov) => mov.candidate_trace_identity(),
        }
    }

    fn for_each_affected_entity<W: FnMut(MoveAffectedEntity<'_>)>(&self, visitor: &mut W) {
        match self {
            Self::Scalar(mov) => mov.for_each_affected_entity(visitor),
            Self::List(mov) => mov.for_each_affected_entity(visitor),
            Self::Grouped(mov) => mov.for_each_affected_entity(visitor),
            Self::Draw(_) => unreachable!("unresolved draw"),
            Self::Provider(mov) => mov.for_each_affected_entity(visitor),
            Self::Sequential(mov) => mov.for_each_affected_entity(visitor),
        }
    }
}

impl<'a, S, V, DM, IDM> RuntimeNeighborhoodMove<'a, S, V, DM, IDM>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    S::Score: Score,
    V: Clone + PartialEq + Send + Sync + Debug + 'static,
    DM: Clone + Send + Sync + Debug + CrossEntityDistanceMeter<S>,
    IDM: Clone + Send + Sync + Debug + CrossEntityDistanceMeter<S>,
{
    fn leaf_count(&self) -> usize {
        match self {
            Self::Sequential(mov) => mov.children().iter().map(Self::leaf_count).sum(),
            _ => 1,
        }
    }

    fn trial_to_trail<D: Director<S>, F: Fn() -> bool>(
        &self,
        director: &mut D,
        trail: &mut Vec<RuntimeNeighborhoodLeafUndo<'a, S, V, DM, IDM>>,
        budget: &mut RepairBudget<'_, F>,
    ) -> bool {
        // Each frame either leaves a complete subtree or restores its entry mark.
        // A stopped leaf has no undo, so never walk the unvisited suffix.
        if let Self::Sequential(pair) = self {
            let [left, right] = pair.children();
            if !left.trial_to_trail(director, trail, budget) {
                return false;
            }
            if budget.interrupted || !right.trial_to_trail(director, trail, budget) {
                left.undo_from_trail(director, trail, None);
                return false;
            }
        } else {
            if !budget.poll() {
                return false;
            }
            trail.push(match self {
                Self::List(mov) if mov.is_repair() => {
                    RuntimeNeighborhoodLeafUndo::List(mov.trial(director, budget))
                }
                _ => self.apply_leaf(director),
            });
        }
        true
    }

    fn apply_to_trail<D: Director<S>>(
        &self,
        director: &mut D,
        trail: &mut Vec<RuntimeNeighborhoodLeafUndo<'a, S, V, DM, IDM>>,
    ) {
        if let Self::Sequential(mov) = self {
            for child in mov.children() {
                child.apply_to_trail(director, trail);
            }
        } else {
            trail.push(self.apply_leaf(director));
        }
    }

    fn rollback<D: Director<S>>(
        &self,
        score_director: &mut D,
        undo: <Self as Move<S>>::Undo,
        retained: Option<&mut Option<RuinUndo>>,
    ) {
        match undo {
            RuntimeNeighborhoodMoveUndo::Indexed(_) => {
                unreachable!("indexed undo belongs to a borrowed product")
            }
            RuntimeNeighborhoodMoveUndo::Leaf(undo) => {
                self.undo_leaf(score_director, undo, retained)
            }
            RuntimeNeighborhoodMoveUndo::Sequential(mut trail) => {
                if !trail.is_empty() {
                    self.undo_from_trail(score_director, &mut trail, retained);
                }
                assert!(
                    trail.is_empty(),
                    "compiled runtime undo trail must be exhausted"
                );
            }
        }
    }

    fn undo_from_trail<D: Director<S>>(
        &self,
        director: &mut D,
        trail: &mut Vec<RuntimeNeighborhoodLeafUndo<'a, S, V, DM, IDM>>,
        retained: Option<&mut Option<RuinUndo>>,
    ) {
        if let Self::Sequential(mov) = self {
            let [left, right] = mov.children();
            right.undo_from_trail(director, trail, retained);
            left.undo_from_trail(director, trail, None);
        } else {
            self.undo_leaf(
                director,
                trail.pop().expect("every applied leaf has an undo"),
                retained,
            );
        }
    }

    fn apply_leaf<D: Director<S>>(
        &self,
        director: &mut D,
    ) -> RuntimeNeighborhoodLeafUndo<'a, S, V, DM, IDM> {
        match self {
            Self::Scalar(mov) => RuntimeNeighborhoodLeafUndo::Scalar(mov.do_move(director)),
            Self::List(mov) => RuntimeNeighborhoodLeafUndo::List(mov.do_move(director)),
            Self::Grouped(mov) => RuntimeNeighborhoodLeafUndo::Grouped(mov.do_move(director)),
            Self::Provider(mov) => RuntimeNeighborhoodLeafUndo::Provider(mov.do_move(director)),
            Self::Draw(_) | Self::Sequential(_) => unreachable!("not a leaf"),
        }
    }

    fn undo_leaf<D: Director<S>>(
        &self,
        director: &mut D,
        undo: RuntimeNeighborhoodLeafUndo<'a, S, V, DM, IDM>,
        retained: Option<&mut Option<RuinUndo>>,
    ) {
        match (self, undo) {
            (Self::Scalar(mov), RuntimeNeighborhoodLeafUndo::Scalar(undo)) => {
                mov.undo_move(director, undo)
            }
            (Self::List(mov), RuntimeNeighborhoodLeafUndo::List(undo)) => {
                if let Some(retained) = retained {
                    mov.undo_trial(director, undo, retained);
                } else {
                    mov.undo_move(director, undo);
                }
            }
            (Self::Grouped(mov), RuntimeNeighborhoodLeafUndo::Grouped(undo)) => {
                mov.undo_move(director, undo)
            }
            (Self::Provider(mov), RuntimeNeighborhoodLeafUndo::Provider(undo)) => {
                mov.undo_move(director, undo)
            }
            _ => panic!("compiled runtime neighborhood move undo shape must match move kind"),
        }
    }
}

mod carrier;
