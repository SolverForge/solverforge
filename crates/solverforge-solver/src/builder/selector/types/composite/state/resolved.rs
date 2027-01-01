//! Short-lived product leaf. Only indexed draws need a reconstructed view.
use super::super::{Move, RuntimeScalarMove, SequentialMoveCarrier};
use crate::heuristic::r#move::list_kernel::{GroupView, RepairBudget, RuinUndo};
use crate::heuristic::r#move::{MoveAffectedEntity, MoveTabuSignature};
use solverforge_core::domain::PlanningSolution;
use solverforge_scoring::Director;
use std::borrow::Cow;

pub(crate) enum Resolved<'v, S: PlanningSolution, M: SequentialMoveCarrier<S>> {
    Direct(&'v M),
    Group(&'v M, GroupView<'v>),
    Pillar(RuntimeScalarMove<'v, S>),
}
impl<'v, S: PlanningSolution, M: SequentialMoveCarrier<S>> Resolved<'v, S, M> {
    pub(crate) fn direct(&self) -> &'v M {
        let Self::Direct(m) = self else {
            unreachable!("indexed leaf outside product")
        };
        m
    }
    pub(crate) fn entity_parts(&self) -> (&[usize], &[usize]) {
        match self {
            Self::Direct(m) | Self::Group(m, _) => m.entity_parts(),
            Self::Pillar(m) => m.entity_slices(),
        }
    }
    pub(crate) fn check<D: Director<S>, F: Fn() -> bool>(
        &self,
        d: &mut D,
        b: &mut RepairBudget<'_, F>,
    ) -> bool {
        match self {
            Self::Direct(m) => m.trial_doable(d, b),
            _ => self.is_doable_with_working_preview(d),
        }
    }
    pub(crate) fn trial<D: Director<S>, F: Fn() -> bool>(
        &self,
        d: &mut D,
        b: &mut RepairBudget<'_, F>,
    ) -> M::Undo {
        match self {
            Self::Direct(m) => m.trial(d, b),
            _ => self.do_move(d),
        }
    }
    pub(crate) fn rollback<D: Director<S>>(&self, d: &mut D, u: M::Undo, r: &mut Option<RuinUndo>) {
        match self {
            Self::Direct(m) => m.undo_trial(d, u, r),
            _ => self.undo_move(d, u),
        }
    }
}
impl<S: PlanningSolution, M: SequentialMoveCarrier<S>> std::fmt::Debug for Resolved<'_, S, M> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.telemetry_label())
    }
}
impl<S: PlanningSolution, M: SequentialMoveCarrier<S>> Move<S> for Resolved<'_, S, M> {
    type Undo = M::Undo;
    fn do_move<D: Director<S>>(&self, d: &mut D) -> Self::Undo {
        match self {
            Self::Direct(m) => m.do_move(d),
            Self::Group(m, v) => m.group_apply(*v, d),
            Self::Pillar(m) => M::pack_scalar(m.do_move(d)),
        }
    }
    fn undo_move<D: Director<S>>(&self, d: &mut D, u: Self::Undo) {
        match self {
            Self::Direct(m) => m.undo_move(d, u),
            Self::Group(m, v) => m.group_undo(*v, d),
            Self::Pillar(m) => m.undo_move(d, M::unpack_scalar(u)),
        }
    }
    fn left_solution_unchanged(&self, u: &Self::Undo) -> bool {
        matches!(self, Self::Direct(m) if m.left_solution_unchanged(u))
    }
    fn left_lists_reversed<D: Director<S>>(&self, u: &Self::Undo, d: &D) -> bool {
        matches!(self, Self::Direct(m) if m.left_lists_reversed(u,d))
    }
    fn is_doable<D: Director<S>>(&self, d: &D) -> bool {
        match self {
            Self::Direct(m) => m.is_doable(d),
            Self::Group(m, v) => m.group_doable(*v, d),
            Self::Pillar(m) => m.is_doable(d),
        }
    }
    fn is_doable_with_working_preview<D: Director<S>>(&self, d: &mut D) -> bool {
        match self {
            Self::Direct(m) => m.is_doable_with_working_preview(d),
            Self::Group(m, v) => m.group_doable(*v, d),
            Self::Pillar(m) => m.is_doable_with_working_preview(d),
        }
    }
    fn descriptor_index(&self) -> usize {
        match self {
            Self::Direct(m) | Self::Group(m, _) => m.descriptor_index(),
            Self::Pillar(m) => m.descriptor_index(),
        }
    }
    fn entity_indices(&self) -> &[usize] {
        match self {
            Self::Direct(m) | Self::Group(m, _) => m.entity_indices(),
            Self::Pillar(m) => m.entity_indices(),
        }
    }
    fn variable_name(&self) -> &str {
        match self {
            Self::Direct(m) | Self::Group(m, _) => m.variable_name(),
            Self::Pillar(m) => m.variable_name(),
        }
    }
    fn telemetry_label(&self) -> &'static str {
        match self {
            Self::Direct(m) | Self::Group(m, _) => m.telemetry_label(),
            Self::Pillar(m) => m.telemetry_label(),
        }
    }
    fn requires_hard_improvement(&self) -> bool {
        match self {
            Self::Direct(m) | Self::Group(m, _) => m.requires_hard_improvement(),
            Self::Pillar(m) => m.requires_hard_improvement(),
        }
    }
    fn requires_score_improvement(&self) -> bool {
        match self {
            Self::Direct(m) | Self::Group(m, _) => m.requires_score_improvement(),
            Self::Pillar(m) => m.requires_score_improvement(),
        }
    }
    fn tabu_signature<D: Director<S>>(&self, d: &D) -> Cow<'_, MoveTabuSignature> {
        match self {
            Self::Direct(m) => m.tabu_signature(d),
            Self::Group(m, v) => Cow::Owned(m.group_signature(*v, d)),
            Self::Pillar(m) => m.tabu_signature(d),
        }
    }
    fn candidate_trace_identity(&self) -> Option<crate::stats::CandidateTraceIdentity> {
        match self {
            Self::Direct(m) => m.candidate_trace_identity(),
            Self::Group(m, v) => Some(m.group_identity(*v)),
            Self::Pillar(m) => m.candidate_trace_identity(),
        }
    }
    fn for_each_affected_entity<V: FnMut(MoveAffectedEntity<'_>)>(&self, v: &mut V) {
        match self {
            Self::Direct(m) | Self::Group(m, _) => m.for_each_affected_entity(v),
            Self::Pillar(m) => m.for_each_affected_entity(v),
        }
    }
}
