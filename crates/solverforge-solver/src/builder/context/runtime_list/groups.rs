use super::*;
use crate::list_groups::{ListElementGroups, ListGroupPlacement};

impl<S, V, DM, IDM> RuntimeListSlot<S, V, DM, IDM>
where
    S: Clone + Send + Sync + 'static,
    V: Clone + PartialEq + Send + Sync + fmt::Debug + 'static,
    DM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
    IDM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
{
    /// The slot's element groups, or `None` when it declares no group hook
    /// or the hook forms no group of two or more members.
    pub(crate) fn element_groups(&self, solution: &S) -> Option<ListElementGroups> {
        let Self::Static {
            slot,
            metadata_bindings,
            ..
        } = self
        else {
            return None;
        };
        if !metadata_bindings.element_group_policy.is_explicit() {
            return None;
        }
        let element_group = metadata_bindings.element_relation;
        let groups = ListElementGroups::from_hook(
            ListAccess::element_count(slot, solution),
            |index| ListAccess::index_to_element(slot, solution, index),
            |element| ListAccess::element_source_key(slot, solution, element),
            |element, members| element_group(solution, element.clone(), members),
        );
        (!groups.is_empty()).then_some(groups)
    }

    /// Locates every grouped element in the current lists.
    pub(crate) fn locate_group_members(
        &self,
        groups: &ListElementGroups,
        solution: &S,
    ) -> ListGroupPlacement {
        match self {
            Self::Static { slot, .. } => locate_groups(slot, solution, groups),
            Self::Dynamic(slot) => locate_groups(&**slot, solution, groups),
        }
    }
}

fn locate_groups<S>(
    slot: &impl ListAccess<S>,
    solution: &S,
    groups: &ListElementGroups,
) -> ListGroupPlacement {
    ListGroupPlacement::locate(
        groups,
        slot.entity_count(solution),
        |entity| slot.list_len(solution, entity),
        |entity, position| {
            slot.list_get(solution, entity, position)
                .map(|element| slot.element_source_key(solution, &element))
        },
    )
}
