use crate::heuristic::r#move::list_kernel::{GroupRef, KOptUndo, RuinUndo};

use super::move_access::RuntimeListMoveAccess;
use super::spec::RuntimeListRecipe;

#[derive(Debug)]
pub(crate) enum RuntimeListMoveUndo {
    None,
    KOpt(KOptUndo),
    Ruin(RuinUndo),
}

pub(super) fn recipe_access<'a, S, V, DM, IDM>(
    recipe: &'a RuntimeListRecipe<'a, S, V, DM, IDM>,
) -> &'a RuntimeListMoveAccess<'a, S, V, DM, IDM> {
    match recipe {
        RuntimeListRecipe::Change { access, .. }
        | RuntimeListRecipe::Swap { access, .. }
        | RuntimeListRecipe::Permute { access, .. }
        | RuntimeListRecipe::Reverse { access, .. }
        | RuntimeListRecipe::SublistChange { access, .. }
        | RuntimeListRecipe::SublistSwap { access, .. }
        | RuntimeListRecipe::KOpt { access, .. }
        | RuntimeListRecipe::Ruin { access, .. }
        | RuntimeListRecipe::MultiSwap { access, .. }
        | RuntimeListRecipe::GroupChange { access, .. }
        | RuntimeListRecipe::GroupSwap { access, .. }
        | RuntimeListRecipe::Repartition { access, .. }
        | RuntimeListRecipe::GroupRuin { access, .. } => access,
    }
}

/// Keep eight owners inline without a second word for capacity. Recipes also
/// borrow dynamic policies, so the owner count shares the enum tag's word.
pub(super) enum RecipeOwners {
    Pair { indices: [usize; 2], len: u8 },
    Inline { indices: [usize; 8], len: u8 },
    Spilled(Vec<usize>),
}
impl RecipeOwners {
    pub(super) fn as_slice(&self) -> &[usize] {
        match self {
            Self::Pair { indices, len } => &indices[..usize::from(*len)],
            Self::Inline { indices, len } => &indices[..usize::from(*len)],
            Self::Spilled(indices) => indices,
        }
    }
    // A same-owner move touches its list once. Ordinary edits need neither
    // the variable-length deduplication loop nor the eight-owner scratch.
    fn pair(a: usize, b: usize) -> Self {
        Self::Pair {
            indices: [a.min(b), a.max(b)],
            len: 1 + u8::from(a != b),
        }
    }

    fn sorted(owners: impl IntoIterator<Item = usize>) -> Self {
        let mut indices = [0; 8];
        let mut len = 0;
        let mut owners = owners.into_iter();
        while let Some(owner) = owners.next() {
            if indices[..len].contains(&owner) {
                continue;
            }
            if len == indices.len() {
                let mut all = Vec::with_capacity(len + 1 + owners.size_hint().0);
                all.extend(indices);
                all.push(owner);
                all.extend(owners);
                all.sort_unstable();
                all.dedup();
                return Self::Spilled(all);
            }
            indices[len] = owner;
            len += 1;
        }
        indices[..len].sort_unstable();
        Self::Inline {
            indices,
            len: len as u8,
        }
    }
}

impl crate::heuristic::r#move::list_kernel::GroupRuinPlan {
    pub(super) fn sorted_owners(&self) -> RecipeOwners {
        RecipeOwners::sorted(self.removed.iter().map(|&(owner, _)| owner))
    }
}
pub(super) fn recipe_entity_indices<S, V, DM, IDM>(
    recipe: &RuntimeListRecipe<'_, S, V, DM, IDM>,
    table: Option<GroupRef<'_>>,
) -> RecipeOwners {
    match recipe {
        RuntimeListRecipe::Change { coordinates, .. } => {
            RecipeOwners::pair(coordinates.source_entity, coordinates.destination_entity)
        }
        RuntimeListRecipe::Swap { coordinates, .. } => {
            RecipeOwners::pair(coordinates.first_entity, coordinates.second_entity)
        }
        RuntimeListRecipe::Permute { coordinates, .. } => {
            RecipeOwners::pair(coordinates.entity, coordinates.entity)
        }
        RuntimeListRecipe::Reverse { coordinates, .. } => {
            RecipeOwners::pair(coordinates.entity, coordinates.entity)
        }
        RuntimeListRecipe::SublistChange { coordinates, .. } => RecipeOwners::pair(
            coordinates.source_entity_index,
            coordinates.dest_entity_index,
        ),
        RuntimeListRecipe::SublistSwap { coordinates, .. } => RecipeOwners::pair(
            coordinates.first_entity_index,
            coordinates.second_entity_index,
        ),
        RuntimeListRecipe::KOpt { entity, .. } => RecipeOwners::pair(*entity, *entity),
        RuntimeListRecipe::Ruin { sources, .. } => {
            RecipeOwners::sorted(sources.iter().map(|(owner, _)| owner))
        }
        RuntimeListRecipe::MultiSwap { coordinates, .. } => {
            RecipeOwners::sorted(coordinates.iter().map(|&(owner, _, _)| owner))
        }
        RuntimeListRecipe::GroupChange { coordinates, .. } => {
            let view = match table {
                Some(GroupRef::Change(table)) => coordinates.resolve(table),
                None => coordinates.view(),
                _ => unreachable!("group change requires a change table"),
            };
            RecipeOwners::sorted(
                view.sources
                    .iter()
                    .map(|&(owner, _)| owner)
                    .chain([view.destination_entity]),
            )
        }
        RuntimeListRecipe::GroupSwap { coordinates, .. } => {
            let view = match table {
                Some(GroupRef::Swap(table)) => coordinates.resolve(table),
                None => coordinates.view(),
                _ => unreachable!("group swap requires a swap table"),
            };
            RecipeOwners::pair(view.first_entity, view.second_entity)
        }
        // The boxed repartition owns the exact slice, even for a malformed plan.
        RuntimeListRecipe::Repartition { .. } => RecipeOwners::sorted([]),
        RuntimeListRecipe::GroupRuin { plan, .. } => plan.sorted_owners(),
    }
}

pub(super) fn recipe_family<S, V, DM, IDM>(
    recipe: &RuntimeListRecipe<'_, S, V, DM, IDM>,
) -> &'static str {
    match recipe {
        RuntimeListRecipe::Change { .. } => "change",
        RuntimeListRecipe::Swap { .. } => "swap",
        RuntimeListRecipe::Permute { .. } => "permute",
        RuntimeListRecipe::Reverse { .. } => "reverse",
        RuntimeListRecipe::SublistChange { .. } => "sublist_change",
        RuntimeListRecipe::SublistSwap { .. } => "sublist_swap",
        RuntimeListRecipe::KOpt { .. } => "k_opt",
        RuntimeListRecipe::Ruin { .. } => "ruin",
        RuntimeListRecipe::MultiSwap { .. } => "multi_swap",
        RuntimeListRecipe::GroupChange { .. } => "group_change",
        RuntimeListRecipe::GroupSwap { .. } => "group_swap",
        RuntimeListRecipe::Repartition { .. } => "repartition",
        RuntimeListRecipe::GroupRuin { .. } => "group_ruin",
    }
}
