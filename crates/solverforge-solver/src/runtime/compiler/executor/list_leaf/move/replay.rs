use super::*;
use crate::heuristic::r#move::list_kernel::{replay_placements, RuinUndo};

impl<S, V, DM, IDM> RuntimeListMove<'_, S, V, DM, IDM>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    S::Score: Score,
    V: Clone + PartialEq + Send + Sync + fmt::Debug + 'static,
    DM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
    IDM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
{
    pub(crate) fn placements<'u>(&self, undo: &'u RuntimeListMoveUndo) -> Option<&'u RuinUndo> {
        match undo {
            RuntimeListMoveUndo::Ruin(steps) => Some(steps),
            _ => None,
        }
    }
    pub(crate) fn is_repair(&self) -> bool {
        matches!(
            &self.recipe,
            RuntimeListRecipe::Ruin { .. } | RuntimeListRecipe::GroupRuin { .. }
        )
    }
    pub(crate) fn trial<D: Director<S>, F: Fn() -> bool>(
        &self,
        director: &mut D,
        budget: &mut crate::heuristic::r#move::list_kernel::RepairBudget<'_, F>,
    ) -> RuntimeListMoveUndo {
        use crate::heuristic::r#move::list_kernel::{group_ruin_trial, ruin_trial};
        let undo =
            match &self.recipe {
                RuntimeListRecipe::Ruin {
                    access,
                    sources,
                    skip_empty_destinations,
                    destinations,
                } => RuntimeListMoveUndo::Ruin(ruin_move!(
                    *access,
                    ruin_trial,
                    sources,
                    *skip_empty_destinations,
                    destinations,
                    director,
                    budget
                )),
                RuntimeListRecipe::GroupRuin { access, plan } => RuntimeListMoveUndo::Ruin(
                    ruin_move!(*access, group_ruin_trial, plan, director, budget),
                ),
                _ => self.do_move(director),
            };
        if let Some(steps) = self.placements(&undo) {
            budget.incomplete = steps.is_empty();
            if !budget.incomplete {
                budget.record.placements = Some(RuinUndo::from_slice(steps));
            }
        }
        undo
    }
    pub(crate) fn replay<D: Director<S>>(&self, placements: &RuinUndo, director: &mut D) {
        match &self.recipe {
            RuntimeListRecipe::Ruin {
                access, sources, ..
            } => {
                let removed: SmallVec<[_; 8]> = sources
                    .iter()
                    .flat_map(|(owner, indices)| indices.iter().map(move |&i| (owner, i)))
                    .collect();
                ruin_move!(
                    *access,
                    replay_placements,
                    &removed,
                    &[],
                    placements,
                    director
                );
            }
            RuntimeListRecipe::GroupRuin { access, plan } => {
                ruin_move!(
                    *access,
                    replay_placements,
                    &plan.removed,
                    &plan.unit_ends,
                    placements,
                    director
                );
            }
            _ => unreachable!("only a ruin trial retains placements"),
        }
    }
}
