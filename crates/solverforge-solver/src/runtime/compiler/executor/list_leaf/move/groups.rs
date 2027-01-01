//! Borrow opening coordinates for trials and transfer the table to the winner.

use super::*;
use crate::heuristic::r#move::list_kernel::{
    group_change_candidate_trace_identity, group_change_is_doable, group_change_tabu_signature,
    group_swap_candidate_trace_identity, group_swap_is_doable, group_swap_tabu_signature, GroupId,
    GroupTable, GroupView,
};

impl<S, V, DM, IDM> RuntimeListMove<'_, S, V, DM, IDM> {
    pub(crate) fn group_id(&self) -> Option<GroupId> {
        match &self.recipe {
            RuntimeListRecipe::GroupChange { coordinates, .. } => {
                coordinates.opening_id().map(GroupId::Change)
            }
            RuntimeListRecipe::GroupSwap { coordinates, .. } => {
                coordinates.opening_id().map(GroupId::Swap)
            }
            _ => None,
        }
    }

    pub(crate) fn own_group(self, table: GroupTable) -> Self {
        let recipe = match (self.recipe, table) {
            (
                RuntimeListRecipe::GroupChange {
                    access,
                    coordinates,
                },
                GroupTable::Change(table),
            ) => RuntimeListRecipe::GroupChange {
                access,
                coordinates: coordinates.into_owned(table),
            },
            (
                RuntimeListRecipe::GroupSwap {
                    access,
                    coordinates,
                },
                GroupTable::Swap(table),
            ) => RuntimeListRecipe::GroupSwap {
                access,
                coordinates: coordinates.into_owned(table),
            },
            _ => unreachable!("group table must match the selected recipe"),
        };
        Self { recipe, ..self }
    }

    pub(crate) fn group_view<'v>(&'v self, table: GroupRef<'v>) -> GroupView<'v> {
        match (&self.recipe, table) {
            (RuntimeListRecipe::GroupChange { coordinates, .. }, GroupRef::Change(table)) => {
                GroupView::Change(coordinates.resolve(table))
            }
            (RuntimeListRecipe::GroupSwap { coordinates, .. }, GroupRef::Swap(table)) => {
                GroupView::Swap(coordinates.resolve(table))
            }
            _ => unreachable!("group table must match the trial recipe"),
        }
    }
}

impl<S, V, DM, IDM> RuntimeListMove<'_, S, V, DM, IDM>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    V: Clone + PartialEq + Send + Sync + fmt::Debug + 'static,
{
    pub(crate) fn group_apply<D: Director<S>>(&self, view: GroupView<'_>, d: &mut D) {
        match view {
            GroupView::Change(c) => self.access().group_change(c, self.owners(), d),
            GroupView::Swap(c) => self.access().group_swap(c, self.owners(), d),
        }
    }

    pub(crate) fn group_undo<D: Director<S>>(&self, view: GroupView<'_>, d: &mut D) {
        match view {
            GroupView::Change(c) => self.access().undo_group_change(c, self.owners(), d),
            GroupView::Swap(c) => self.access().undo_group_swap(c, self.owners(), d),
        }
    }

    pub(crate) fn group_doable<D: Director<S>>(&self, view: GroupView<'_>, d: &D) -> bool {
        match view {
            GroupView::Change(c) => group_change_is_doable(self.access(), c, self.owners(), d),
            GroupView::Swap(c) => group_swap_is_doable(self.access(), c, self.owners(), d),
        }
    }

    pub(crate) fn group_signature<D: Director<S>>(
        &self,
        view: GroupView<'_>,
        d: &D,
    ) -> MoveTabuSignature {
        match view {
            GroupView::Change(c) => group_change_tabu_signature(self.access(), c, self.owners(), d),
            GroupView::Swap(c) => group_swap_tabu_signature(self.access(), c, self.owners(), d),
        }
    }

    pub(crate) fn group_identity(&self, view: GroupView<'_>) -> CandidateTraceIdentity {
        match view {
            GroupView::Change(c) => group_change_candidate_trace_identity(self.access(), c),
            GroupView::Swap(c) => group_swap_candidate_trace_identity(self.access(), c),
        }
    }
}
