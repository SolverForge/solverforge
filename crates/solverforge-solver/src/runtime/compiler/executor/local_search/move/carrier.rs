use super::*;
use crate::heuristic::r#move::list_kernel::{GroupId, GroupRef, GroupTable, GroupView};

use crate::heuristic::selector::pillar_support::PillarRows;
use crate::heuristic::selector::scalar_neighborhood::RuntimeScalarMoveUndo;
impl<'a, S, V, DM, IDM> SequentialMoveCarrier<S> for RuntimeNeighborhoodMove<'a, S, V, DM, IDM>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    S::Score: Score,
    V: Clone + PartialEq + Send + Sync + Debug + 'static,
    DM: Clone + Send + Sync + Debug + CrossEntityDistanceMeter<S>,
    IDM: Clone + Send + Sync + Debug + CrossEntityDistanceMeter<S>,
{
    fn group_id(&self) -> Option<GroupId> {
        match self {
            Self::List(m) => m.group_id(),
            _ => None,
        }
    }
    fn own_group(self, table: GroupTable) -> Self {
        let Self::List(m) = self else { unreachable!() };
        Self::List(m.own_group(table))
    }
    fn group_view<'v>(&'v self, t: GroupRef<'v>) -> GroupView<'v> {
        let Self::List(m) = self else { unreachable!() };
        m.group_view(t)
    }
    fn group_apply<D: Director<S>>(&self, v: GroupView<'_>, d: &mut D) -> Self::Undo {
        let Self::List(m) = self else { unreachable!() };
        m.group_apply(v, d);
        RuntimeNeighborhoodMoveUndo::Leaf(RuntimeNeighborhoodLeafUndo::List(
            super::super::super::list_leaf::RuntimeListMoveUndo::None,
        ))
    }
    fn group_undo<D: Director<S>>(&self, v: GroupView<'_>, d: &mut D) {
        let Self::List(m) = self else { unreachable!() };
        m.group_undo(v, d)
    }
    fn group_doable<D: Director<S>>(&self, v: GroupView<'_>, d: &D) -> bool {
        let Self::List(m) = self else { unreachable!() };
        m.group_doable(v, d)
    }
    fn group_signature<D: Director<S>>(&self, v: GroupView<'_>, d: &D) -> MoveTabuSignature {
        let Self::List(m) = self else { unreachable!() };
        m.group_signature(v, d)
    }
    fn group_identity(&self, v: GroupView<'_>) -> CandidateTraceIdentity {
        let Self::List(m) = self else { unreachable!() };
        m.group_identity(v)
    }
    fn pillar_id(&self) -> Option<usize> {
        match self {
            Self::Scalar(m) => m.opening_id(),
            _ => None,
        }
    }
    fn pillar<'v>(&'v self, opening: &'v PillarRows<usize>) -> RuntimeScalarMove<'v, S> {
        let Self::Scalar(m) = self else {
            unreachable!()
        };
        m.resolve_pillar(opening)
    }
    fn own_pillar(self, opening: PillarRows<usize>) -> Self {
        let Self::Scalar(m) = self else {
            unreachable!()
        };
        Self::Scalar(m.into_owned_pillar(opening))
    }
    fn pack_scalar(u: RuntimeScalarMoveUndo) -> Self::Undo {
        RuntimeNeighborhoodMoveUndo::Leaf(RuntimeNeighborhoodLeafUndo::Scalar(u))
    }
    fn unpack_scalar(u: Self::Undo) -> RuntimeScalarMoveUndo {
        let RuntimeNeighborhoodMoveUndo::Leaf(RuntimeNeighborhoodLeafUndo::Scalar(u)) = u else {
            unreachable!()
        };
        u
    }
    fn entity_parts(&self) -> (&[usize], &[usize]) {
        match self {
            Self::Scalar(mov) => mov.entity_slices(),
            _ => (self.entity_indices(), &[]),
        }
    }

    fn interval(&self) -> Option<&CompoundScalarMove<'_, S>> {
        match self {
            Self::Grouped(mov) if mov.prefix_ends().is_some() => Some(mov),
            _ => None,
        }
    }
    fn select_prefix(&mut self, end: usize) {
        let Self::Grouped(mov) = self else {
            unreachable!("only grouped moves carry an interval")
        };
        mov.select_prefix(end);
    }
    fn is_repair(&self) -> bool {
        match self {
            Self::Grouped(mov) => mov.prefix_ends().is_some(),
            Self::List(mov) => mov.is_repair(),
            Self::Sequential(pair) => pair.children()[1].is_repair(),
            _ => false,
        }
    }
    fn trial_doable<D: Director<S>, F: Fn() -> bool>(
        &self,
        director: &mut D,
        budget: &mut RepairBudget<'_, F>,
    ) -> bool {
        match self {
            Self::List(mov) => mov.check_legality(director, budget),
            _ => self.is_doable_with_working_preview(director),
        }
    }
    fn trial<D: Director<S>, F: Fn() -> bool>(
        &self,
        director: &mut D,
        budget: &mut RepairBudget<'_, F>,
    ) -> Self::Undo {
        if let Self::List(mov) = self {
            return RuntimeNeighborhoodMoveUndo::Leaf(RuntimeNeighborhoodLeafUndo::List(
                mov.trial(director, budget),
            ));
        }
        if matches!(self, Self::Sequential(_)) {
            let mut trail = Vec::with_capacity(self.leaf_count());
            self.trial_to_trail(director, &mut trail, budget);
            return RuntimeNeighborhoodMoveUndo::Sequential(trail);
        }
        self.do_move(director)
    }
    fn undo_trial<D: Director<S>>(
        &self,
        director: &mut D,
        undo: Self::Undo,
        retained: &mut Option<RuinUndo>,
    ) {
        self.rollback(director, undo, Some(retained));
    }
    fn replay<D: Director<S>>(&self, steps: &RuinUndo, director: &mut D) {
        match self {
            Self::List(mov) => mov.replay(steps, director),
            Self::Sequential(pair) => {
                pair.children()[0].do_move(director);
                pair.children()[1].replay(steps, director);
            }
            _ => unreachable!("repair belongs to a list candidate"),
        }
    }

    fn retained_index(&self) -> Option<usize> {
        if let Self::Draw(i) = self {
            Some(*i)
        } else {
            None
        }
    }
    fn pack_trail(trail: Vec<Self::Undo>) -> Self::Undo {
        RuntimeNeighborhoodMoveUndo::Indexed(trail)
    }
    fn unpack_trail(undo: Self::Undo) -> Vec<Self::Undo> {
        let RuntimeNeighborhoodMoveUndo::Indexed(trail) = undo else {
            unreachable!()
        };
        trail
    }
    fn from_sequential(composite: SequentialCompositeMove<S, Self>) -> Self {
        Self::Sequential(composite)
    }

    fn apply_owned<D: Director<S>>(self, director: &mut D) {
        match self {
            Self::Sequential(composite) => {
                let [left, right] = composite.into_moves();
                left.apply_owned(director);
                right.apply_owned(director);
            }
            leaf => {
                leaf.do_move(director);
            }
        }
    }
}
