use super::*;
use crate::builder::context::RuntimeListSourceIndex;
use crate::list_groups::{ListElementGroups, ListGroupPlacement};

impl<S, V, DM, IDM> RuntimeListSlot<'_, S, V, DM, IDM>
where
    S: Clone + Send + Sync + 'static,
    V: Clone + PartialEq + Send + Sync + fmt::Debug + 'static,
    DM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
    IDM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
{
    /// The slot's element groups, or `None` when it declares no group hook
    /// or the hook forms no group of two or more members.
    pub(crate) fn element_groups(&self, solution: &S) -> Option<ListElementGroups> {
        self.groups_from(
            solution,
            |slot| ListAccess::element_count(slot, solution),
            |slot, index| ListAccess::index_to_element(slot, solution, index),
        )
    }

    /// Construction must use the bound declaration even if an earlier phase
    /// changed the solution's source.
    pub(crate) fn bound_element_groups(
        &self,
        solution: &S,
        source: &RuntimeListSourceIndex<RuntimeListElement<V>>,
    ) -> Option<ListElementGroups> {
        self.groups_from(
            solution,
            |_| source.source_count(),
            |_, index| match source.element(index) {
                RuntimeListElement::Static(value) => Some(value),
                RuntimeListElement::Dynamic(_) => element_mismatch(),
            },
        )
    }

    fn groups_from<E: std::borrow::Borrow<V>>(
        &self,
        solution: &S,
        count: impl FnOnce(&ListVariableSlot<S, V, DM, IDM>) -> usize,
        element_at: impl Fn(&ListVariableSlot<S, V, DM, IDM>, usize) -> Option<E>,
    ) -> Option<ListElementGroups> {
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
        let groups = ListElementGroups::from_hook::<V, E>(
            count(slot),
            |index| element_at(slot, index),
            |element| ListAccess::element_source_key(*slot, solution, element),
            |element, members| element_group(solution, element, members),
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
            Self::Static { slot, .. } => locate_groups(*slot, solution, groups),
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
