use std::fmt;

use smallvec::SmallVec;
use solverforge_core::domain::PlanningSolution;

use crate::builder::context::{list_access::ListAccess, RuntimeListSlot};
use crate::heuristic::selector::list_kernel::{
    RuinDistanceProbe, RuinSourcePool, SelectedListOwners,
};
use crate::heuristic::selector::nearby_list_change::CrossEntityDistanceMeter;
use crate::list_groups::ListElementGroups;
use crate::list_placement::OwnerRestriction;

/// Immutable nearby probe over the one compiled list carrier.
///
/// `groups` holds the slot's element groups for this step: a grouped element
/// stays on its current owner, because only group moves relocate a group.
pub(super) struct RuntimeNearbyProbe<'a, S, V, DM, IDM> {
    slot: RuntimeListSlot<'a, S, V, DM, IDM>,
    groups: Option<ListElementGroups>,
    /// Whether candidates carry an owner restriction: an owner hook or
    /// element groups. Frozen at construction, read per candidate.
    owner_binding: bool,
}

/// Cross-position metric probe for contiguous list ruin.
pub(super) struct RuntimeRuinProbe<'a, S, V, DM, IDM> {
    slot: RuntimeListSlot<'a, S, V, DM, IDM>,
}

impl<'a, S, V, DM, IDM> RuntimeRuinProbe<'a, S, V, DM, IDM> {
    pub(super) fn new(slot: RuntimeListSlot<'a, S, V, DM, IDM>) -> Self {
        Self { slot }
    }
}

impl<S, V, DM, IDM> RuinDistanceProbe<S> for RuntimeRuinProbe<'_, S, V, DM, IDM>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    V: Clone + PartialEq + Send + Sync + fmt::Debug + 'static,
    DM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
    IDM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
{
    fn distance(
        &self,
        solution: &S,
        seed_entity: usize,
        seed_position: usize,
        entity: usize,
        position: usize,
    ) -> f64 {
        ListAccess::cross_position_distance(
            &self.slot,
            solution,
            seed_entity,
            seed_position,
            entity,
            position,
        )
        .expect("compiled contiguous list ruin requires validated cross-position distance")
    }
}

/// Intra-route metric probe borrowed from the immutable selector declaration.
pub(super) struct RuntimeKOptProbe<'a, S, V, DM, IDM> {
    slot: RuntimeListSlot<'a, S, V, DM, IDM>,
}

impl<'a, S, V, DM, IDM> RuntimeKOptProbe<'a, S, V, DM, IDM> {
    pub(super) fn new(slot: RuntimeListSlot<'a, S, V, DM, IDM>) -> Self {
        Self { slot }
    }
}

impl<S, V, DM, IDM> crate::heuristic::selector::list_kernel::KOptDistanceProbe<S>
    for RuntimeKOptProbe<'_, S, V, DM, IDM>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    V: Clone + PartialEq + Send + Sync + fmt::Debug + 'static,
    DM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
    IDM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
{
    fn distance(&self, solution: &S, entity: usize, from: usize, to: usize) -> f64 {
        ListAccess::intra_position_distance(&self.slot, solution, entity, from, to)
            .expect("compiled nearby K-opt requires validated intra-position distance")
    }
}

impl<'a, S, V, DM, IDM> RuntimeNearbyProbe<'a, S, V, DM, IDM>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    V: Clone + PartialEq + Send + Sync + fmt::Debug + 'static,
    DM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
    IDM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
{
    pub(super) fn new(slot: RuntimeListSlot<'a, S, V, DM, IDM>, solution: &S) -> Self {
        let groups = slot.element_groups(solution);
        Self {
            slot,
            owner_binding: slot.ownership_policy().is_explicit() || groups.is_some(),
            groups,
        }
    }
}

impl<S, V, DM, IDM> fmt::Debug for RuntimeNearbyProbe<'_, S, V, DM, IDM>
where
    for<'slot> RuntimeListSlot<'slot, S, V, DM, IDM>: fmt::Debug,
{
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RuntimeNearbyProbe")
            .field("slot", &self.slot)
            .finish()
    }
}

impl<S, V, DM, IDM> RuntimeNearbyProbe<'_, S, V, DM, IDM>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    V: Clone + PartialEq + Send + Sync + fmt::Debug + 'static,
    DM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
    IDM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
{
    fn owner_at(
        &self,
        solution: &S,
        entity_count: usize,
        entity: usize,
        position: usize,
    ) -> Option<OwnerRestriction> {
        if !self.owner_binding {
            return None;
        }
        runtime_owner_at(
            &self.slot,
            solution,
            entity_count,
            entity,
            position,
            self.slot.ownership_policy().is_explicit(),
            self.groups.as_ref(),
        )
    }
}

pub(super) fn runtime_owner_at<S, V, DM, IDM>(
    slot: &RuntimeListSlot<'_, S, V, DM, IDM>,
    solution: &S,
    entity_count: usize,
    entity: usize,
    position: usize,
    explicit: bool,
    groups: Option<&ListElementGroups>,
) -> Option<OwnerRestriction>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    V: Clone + PartialEq + Send + Sync + fmt::Debug + 'static,
    DM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
    IDM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
{
    match slot {
        RuntimeListSlot::Static { slot, .. } => owner_at(
            *slot,
            solution,
            entity_count,
            entity,
            position,
            explicit,
            groups,
        ),
        RuntimeListSlot::Dynamic(slot) => owner_at(
            &**slot,
            solution,
            entity_count,
            entity,
            position,
            explicit,
            groups,
        ),
    }
}

fn owner_at<S>(
    slot: &impl ListAccess<S>,
    solution: &S,
    entity_count: usize,
    entity: usize,
    position: usize,
    explicit: bool,
    groups: Option<&ListElementGroups>,
) -> Option<OwnerRestriction> {
    let element = slot.list_get(solution, entity, position)?;
    let owner = if explicit {
        slot.element_owner(solution, &element)
            .expect("compiled owner-aware list leaf requires validated owner metadata")
    } else {
        None
    };
    let restriction = OwnerRestriction::from_hook_owner(owner, entity_count);
    Some(
        if groups.is_some_and(|groups| {
            groups
                .group_of_key(slot.element_source_key(solution, &element))
                .is_some()
        }) {
            restriction.and(OwnerRestriction::Fixed(entity))
        } else {
            restriction
        },
    )
}

impl<S, V, DM, IDM> crate::heuristic::selector::list_kernel::NearbyChangeProbe<S>
    for RuntimeNearbyProbe<'_, S, V, DM, IDM>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    V: Clone + PartialEq + Send + Sync + fmt::Debug + 'static,
    DM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
    IDM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
{
    fn distance(
        &self,
        solution: &S,
        source_entity: usize,
        source_position: usize,
        destination_entity: usize,
        destination_position: usize,
    ) -> f64 {
        ListAccess::cross_position_distance(
            &self.slot,
            solution,
            source_entity,
            source_position,
            destination_entity,
            destination_position,
        )
        .expect("compiled nearby list change requires validated cross-position distance")
    }

    fn has_owner_binding(&self) -> bool {
        self.owner_binding
    }

    fn owner_restriction(
        &self,
        solution: &S,
        entity_count: usize,
        entity: usize,
        position: usize,
    ) -> Option<OwnerRestriction> {
        self.owner_at(solution, entity_count, entity, position)
    }
}

impl<S, V, DM, IDM> crate::heuristic::selector::list_kernel::NearbySwapProbe<S>
    for RuntimeNearbyProbe<'_, S, V, DM, IDM>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    V: Clone + PartialEq + Send + Sync + fmt::Debug + 'static,
    DM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
    IDM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
{
    fn distance(
        &self,
        solution: &S,
        source_entity: usize,
        source_position: usize,
        destination_entity: usize,
        destination_position: usize,
    ) -> f64 {
        <Self as crate::heuristic::selector::list_kernel::NearbyChangeProbe<S>>::distance(
            self,
            solution,
            source_entity,
            source_position,
            destination_entity,
            destination_position,
        )
    }

    fn has_owner_binding(&self) -> bool {
        self.owner_binding
    }

    fn owner_restriction(
        &self,
        solution: &S,
        entity_count: usize,
        entity: usize,
        position: usize,
    ) -> Option<OwnerRestriction> {
        self.owner_at(solution, entity_count, entity, position)
    }
}

pub(super) fn runtime_selected_owners<S, V, DM, IDM>(
    slot: &RuntimeListSlot<'_, S, V, DM, IDM>,
    solution: &S,
    entities: &[usize],
    route_lens: &[usize],
) -> SelectedListOwners
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    V: Clone + PartialEq + Send + Sync + fmt::Debug + 'static,
    DM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
    IDM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
{
    let explicit = slot.ownership_policy().is_explicit();
    let groups = slot.element_groups(solution);
    if !explicit && groups.is_none() {
        return SelectedListOwners::Absent;
    }
    match slot {
        RuntimeListSlot::Static { slot, .. } => selected_owners(
            *slot,
            solution,
            entities,
            route_lens,
            explicit,
            groups.as_ref(),
        ),
        RuntimeListSlot::Dynamic(slot) => selected_owners(
            &**slot,
            solution,
            entities,
            route_lens,
            explicit,
            groups.as_ref(),
        ),
    }
}

fn selected_owners<S>(
    slot: &impl ListAccess<S>,
    solution: &S,
    entities: &[usize],
    route_lens: &[usize],
    explicit: bool,
    groups: Option<&ListElementGroups>,
) -> SelectedListOwners {
    let entity_count = slot.entity_count(solution);
    let mut fixed_to_current = true;
    let owners =
        entities
            .iter()
            .zip(route_lens)
            .map(|(&entity, &route_len)| {
                (0..route_len)
                .map(|position| {
                    let restriction = owner_at(
                        slot, solution, entity_count, entity, position, explicit, groups,
                    ).unwrap_or(OwnerRestriction::Invalid);
                    fixed_to_current &=
                        matches!(restriction, OwnerRestriction::Fixed(owner) if owner == entity);
                    restriction
                })
                .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>();
    if fixed_to_current {
        SelectedListOwners::FixedToCurrent
    } else {
        SelectedListOwners::Mixed(owners)
    }
}

pub(super) fn runtime_ruin_source_pool<S, V, DM, IDM>(
    slot: &RuntimeListSlot<'_, S, V, DM, IDM>,
    solution: &S,
    max_source_list_len: Option<usize>,
    is_pinned: Option<&impl Fn(usize) -> bool>,
    work: &mut impl crate::stats::choice::Observe,
) -> Option<RuinSourcePool>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    V: Clone + PartialEq + Send + Sync + fmt::Debug + 'static,
    DM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
    IDM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
{
    let explicit = slot.ownership_policy().is_explicit();
    match slot {
        RuntimeListSlot::Static { slot, .. } => ruin_source_pool(
            *slot,
            solution,
            max_source_list_len,
            is_pinned,
            explicit,
            work,
        ),
        RuntimeListSlot::Dynamic(slot) => ruin_source_pool(
            &**slot,
            solution,
            max_source_list_len,
            is_pinned,
            explicit,
            work,
        ),
    }
}

fn ruin_source_pool<S>(
    slot: &impl ListAccess<S>,
    solution: &S,
    max_source_list_len: Option<usize>,
    is_pinned: Option<&impl Fn(usize) -> bool>,
    explicit: bool,
    work: &mut impl crate::stats::choice::Observe,
) -> Option<RuinSourcePool> {
    let entity_count = slot.entity_count(solution);
    let mut non_empty = Vec::new();
    for entity in 0..entity_count {
        if work.stopped() {
            return None;
        }
        let length = slot.list_len(solution, entity);
        if length > 0
            && max_source_list_len.is_none_or(|maximum| length <= maximum)
            && !is_pinned.is_some_and(|check| check(entity))
        {
            non_empty.push((entity, length));
        }
    }
    if !explicit {
        return Some(RuinSourcePool::Unrestricted(non_empty));
    }
    let mut restricted = Vec::new();
    for (entity, length) in non_empty {
        let mut positions = SmallVec::<[usize; 8]>::new();
        for position in 0..length {
            if work.stopped() {
                return None;
            }
            if let Some(restriction) =
                owner_at(slot, solution, entity_count, entity, position, true, None)
            {
                for owner in restriction.candidates(entity_count) {
                    if work.stopped() {
                        return None;
                    }
                    if !is_pinned.is_some_and(|check| check(owner)) {
                        positions.push(position);
                        break;
                    }
                }
            }
        }
        if !positions.is_empty() {
            restricted.push((entity, positions));
        }
    }
    Some(RuinSourcePool::OwnerRestricted(restricted))
}
