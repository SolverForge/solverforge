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
