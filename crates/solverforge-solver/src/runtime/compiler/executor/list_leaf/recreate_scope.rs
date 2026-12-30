//! The owners a runtime list ruin lets its recreate trial.

use std::fmt;

use smallvec::SmallVec;
use solverforge_core::domain::PlanningSolution;

use crate::builder::context::list_access::{ListAccess, ListAccessCapability};
use crate::builder::context::RuntimeListSlot;
use crate::heuristic::r#move::list_kernel::{
    RecreateDestinations, RuinSources, RECREATE_NEARBY_OWNERS,
};
use crate::heuristic::selector::nearby_list_change::CrossEntityDistanceMeter;

/// Whether ruins of `slot` restrict recreate to nearby owners: the list has
/// no owner restriction and no precedence, so every owner may take every
/// element and the cross-position distance alone ranks them.
pub(super) fn recreates_nearby<S, V, DM, IDM>(slot: &RuntimeListSlot<'_, S, V, DM, IDM>) -> bool
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    V: Clone + PartialEq + Send + Sync + fmt::Debug + 'static,
    DM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
    IDM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
{
    slot.supports(ListAccessCapability::CrossPositionDistance)
        && !slot.supports(ListAccessCapability::ElementOwner)
        && !slot.supports(ListAccessCapability::ElementGroups)
        && !slot.precedence_policy().has_successors()
}

/// The owners recreate trials for a ruin of `sources`: the source lists and
/// the non-empty lists holding the positions nearest the first or last
/// removed position of a source, nearest first, ties to the lower owner, up
/// to [`RECREATE_NEARBY_OWNERS`] in all. Every owner when the sources fill that budget or no other list
/// lies at a finite distance, as with a meter that ranks only positions of
/// one list.
pub(super) fn nearby_recreate_destinations<S, V, DM, IDM>(
    slot: &RuntimeListSlot<'_, S, V, DM, IDM>,
    solution: &S,
    sources: &RuinSources,
) -> RecreateDestinations
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    V: Clone + PartialEq + Send + Sync + fmt::Debug + 'static,
    DM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
    IDM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
{
    let Some(budget) = RECREATE_NEARBY_OWNERS.checked_sub(sources.len()) else {
        return RecreateDestinations::ALL;
    };
    let is_source = |owner: usize| sources.iter().any(|(entity, _)| entity == owner);
    // Ascending by distance; an equal distance keeps the owner found first.
    let mut nearest: SmallVec<[(f64, usize); RECREATE_NEARBY_OWNERS]> = SmallVec::new();
    for owner in 0..ListAccess::entity_count(slot, solution) {
        if is_source(owner) {
            continue;
        }
        let mut owner_distance = f64::INFINITY;
        for position in 0..ListAccess::list_len(slot, solution, owner) {
            for (entity, indices) in sources {
                let (Some(&first), Some(&last)) = (indices.first(), indices.last()) else {
                    continue;
                };
                for index in [first, last] {
                    let Ok(distance) = ListAccess::cross_position_distance(
                        slot, solution, entity, index, owner, position,
                    ) else {
                        return RecreateDestinations::ALL;
                    };
                    owner_distance = owner_distance.min(distance);
                }
            }
        }
        if !owner_distance.is_finite() {
            continue;
        }
        let slot_index = nearest.partition_point(|&(distance, _)| distance <= owner_distance);
        if slot_index < budget {
            if nearest.len() == budget {
                nearest.pop();
            }
            nearest.insert(slot_index, (owner_distance, owner));
        }
    }
    if nearest.is_empty() {
        return RecreateDestinations::ALL;
    }
    RecreateDestinations::nearby(
        sources
            .iter()
            .map(|(entity, _)| entity)
            .chain(nearest.iter().map(|&(_, owner)| owner)),
    )
}

/// Inspect at most `limit` consecutive positions from the rotating draw.
/// Invalid distances leave the seeded coordinate available to the cursor.
pub(super) fn neighbor<S, V, DM, IDM>(
    slot: &RuntimeListSlot<'_, S, V, DM, IDM>,
    solution: &S,
    (owner, position): (usize, usize),
    (target, start): (usize, usize),
    limit: usize,
    work: &mut impl crate::stats::choice::Observe,
) -> Option<(f64, usize)>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    V: Clone + PartialEq + Send + Sync + fmt::Debug + 'static,
    DM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
    IDM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
{
    let len = ListAccess::list_len(slot, solution, target);
    let mut best = f64::INFINITY;
    let mut nearest = None;
    for pos in (start..len).chain(0..start).take(limit) {
        if work.stopped() {
            return None;
        }
        if let Some(cost) = work.meter() {
            cost.probes += 1;
        }
        if let Ok(distance) =
            ListAccess::cross_position_distance(slot, solution, owner, position, target, pos)
        {
            if distance.is_finite() && distance < best {
                best = distance;
                nearest = Some((distance, pos));
            }
        }
    }
    nearest
}
