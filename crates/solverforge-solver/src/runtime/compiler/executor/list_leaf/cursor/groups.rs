//! Per-step group snapshots for the group cursors and grouped ruin.

use std::fmt;

use solverforge_core::domain::PlanningSolution;

use crate::builder::context::{list_access::ListAccess, RuntimeListSlot};
use crate::heuristic::r#move::list_kernel::MemberCoordinates;
use crate::heuristic::selector::list_kernel::{ChainDraw, GroupSnapshot};
use crate::heuristic::selector::move_selector::{MoveStreamContext, SearchBias};
use crate::heuristic::selector::nearby_list_change::CrossEntityDistanceMeter;
use crate::list_groups::{JointBounds, ListElementGroups, ListGroupPlacement};
use crate::list_placement::OwnerRestriction;

use super::super::emission::RuntimeListEmitter;
use super::super::group_emission::GroupedRuinEmitter;
use super::probe::runtime_owner_at;

/// Every fully assigned group with its members' coordinates and the owners
/// every member allows.
pub(super) fn runtime_group_snapshots<S, V, DM, IDM>(
    slot: &RuntimeListSlot<S, V, DM, IDM>,
    solution: &S,
) -> Vec<GroupSnapshot>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    V: Clone + PartialEq + Send + Sync + fmt::Debug + 'static,
    DM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
    IDM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
{
    let Some(groups) = slot.element_groups(solution) else {
        return Vec::new();
    };
    let placement = slot.locate_group_members(&groups, solution);
    let entity_count = ListAccess::entity_count(slot, solution);
    let explicit = slot.ownership_policy().is_explicit();
    (0..groups.group_count())
        .filter(|&group| placement.group_is_assigned(&groups, group))
        .map(|group| {
            let members: MemberCoordinates = (0..groups.members(group).len())
                .map(|member| {
                    placement
                        .member_position(&groups, group, member)
                        .expect("an assigned group has every member placed")
                })
                .collect();
            let restriction = if explicit {
                members.iter().fold(
                    OwnerRestriction::Unrestricted,
                    |restriction, &(entity, position)| {
                        restriction.and(
                            runtime_owner_at(
                                slot,
                                solution,
                                entity_count,
                                entity,
                                position,
                                true,
                                None,
                            )
                            .expect("a located member is in its list"),
                        )
                    },
                )
            } else {
                OwnerRestriction::Unrestricted
            };
            GroupSnapshot {
                members,
                restriction,
            }
        })
        .collect()
}

/// The ruin emitter of a slot with element groups, or `None` without them.
pub(super) fn runtime_grouped_ruin_emitter<'a, S, V, DM, IDM>(
    slot: &RuntimeListSlot<S, V, DM, IDM>,
    move_access: &'a super::super::move_access::RuntimeListMoveAccess<S, V>,
    solution: &S,
    skip_empty_destinations: bool,
    bounds: JointBounds,
) -> Option<GroupedRuinEmitter<'a, S, V, DM, IDM>>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    V: Clone + PartialEq + Send + Sync + fmt::Debug + 'static,
    DM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
    IDM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
{
    let groups: ListElementGroups = slot.element_groups(solution)?;
    let placement: ListGroupPlacement = slot.locate_group_members(&groups, solution);
    let list_lens: Vec<usize> = (0..ListAccess::entity_count(slot, solution))
        .map(|entity| ListAccess::list_len(slot, solution, entity))
        .collect();
    Some(GroupedRuinEmitter::new(
        RuntimeListEmitter::new(slot, move_access, skip_empty_destinations),
        groups,
        placement,
        &list_lens,
        bounds,
    ))
}
/// Rotate the first draw across occupied owners; ordinary draws still run on alternate steps.
pub(in super::super) fn elimination_source<S, V, DM, IDM>(
    slot: &RuntimeListSlot<S, V, DM, IDM>,
    solution: &S,
    pinned: impl Fn(usize) -> bool,
    step: u64,
    limit: usize,
    bias: crate::heuristic::selector::move_selector::SearchBias,
) -> Option<(usize, usize, bool)>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    V: Clone + PartialEq + Send + Sync + fmt::Debug + 'static,
    DM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
    IDM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
{
    let count = ListAccess::entity_count(slot, solution);
    if count < 2 || !step.is_multiple_of(2) || slot.precedence_policy().has_successors() {
        return None;
    }
    let start = match bias {
        SearchBias::Focus(descriptor, row)
            if descriptor == slot.descriptor_index() && row < count =>
        {
            row
        }
        _ => ((step / 2) % count as u64) as usize,
    };
    let occupied = |e| ListAccess::list_len(slot, solution, e) > 0 && !pinned(e);
    (0..count).filter(|&e| occupied(e)).nth(1)?;
    let explicit = slot.ownership_policy().is_explicit();
    (start..count).chain(0..start).find_map(|owner| {
        let len = ListAccess::list_len(slot, solution, owner);
        if len == 0 || len > limit || pinned(owner) {
            return None;
        }
        if explicit
            && !(0..len).all(|pos| {
                runtime_owner_at(slot, solution, count, owner, pos, true, None)
                    == Some(OwnerRestriction::Unrestricted)
            })
        {
            return None;
        }
        Some((
            owner,
            len,
            matches!(bias, SearchBias::Broaden | SearchBias::Escape),
        ))
    })
}
/// Sample a pending transfer and a displacement without guessing capacity
/// from the model. Only the completed chain will be scored.
pub(super) fn chain_sources<S, V, DM, IDM>(
    slot: &RuntimeListSlot<S, V, DM, IDM>,
    solution: &S,
    pinned: impl Fn(usize) -> bool,
    context: MoveStreamContext,
    grouped: Option<&GroupedRuinEmitter<'_, S, V, DM, IDM>>,
) -> Option<ChainDraw>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    V: Clone + PartialEq + Send + Sync + fmt::Debug + 'static,
    DM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
    IDM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
{
    let n = ListAccess::entity_count(slot, solution);
    let step = context.step_index();
    if n < 3 || step % 4 != 1 || slot.precedence_policy().has_successors() {
        return None;
    }
    let draw = step / 4;
    // Three or more links can also close on the original vacancy.
    let round = draw / n as u64;
    let requested = 2 + (round % 3) as usize;
    (0..n).filter(|&e| !pinned(e)).nth(2)?;
    let start = (draw % n as u64) as usize;
    let explicit = slot.ownership_policy().is_explicit();
    // One sweep visits every partner at each depth. Within a fixed pair,
    // advance the source position each sweep, then shift the displacement
    // after a full source list. Equal-length lists must not move in lockstep.
    let sweep = round / 3 / (n - 1) as u64;
    let partner = (round / 3 % (n - 1) as u64) as usize;
    let source_seed = round % 3 + partner as u64 + sweep;
    let candidate = |offset: usize, seed: u64| {
        let owner = (start + offset) % n;
        let len = ListAccess::list_len(slot, solution, owner);
        if len == 0 || pinned(owner) {
            return None;
        }
        let first = (seed % len as u64) as usize;
        if !explicit && grouped.is_none() {
            return Some(((owner, first), len));
        }
        // A fixed or oversized unit does not exclude other units on its route.
        let movable = |pos| {
            !explicit
                || runtime_owner_at(slot, solution, n, owner, pos, true, None)
                    == Some(OwnerRestriction::Unrestricted)
        };
        let pos = (first..len).chain(0..first).find(|&pos| match grouped {
            Some(emitter) => emitter.chain_unit_allowed(owner, pos, movable),
            None => movable(pos),
        })?;
        Some(((owner, pos), len))
    };
    let mut offsets = 0..n;
    let (first, source_len) = offsets.find_map(|i| candidate(i, source_seed))?;
    if offsets.is_empty() {
        return None;
    }
    // Rotate the first displacement after each depth cycle. Keep the
    // source fixed and visit each remaining owner at most once.
    let pivot = offsets.start + partner % offsets.len();
    let displaced_seed = first.1 as u64 + partner as u64 + sweep / source_len as u64;
    let rest = (pivot..n)
        .chain(offsets.start..pivot)
        .filter_map(|i| candidate(i, displaced_seed).map(|(position, _)| position));
    let nearby = matches!(context.bias, SearchBias::Broaden | SearchBias::Escape)
        && grouped.is_none()
        && super::super::recreate_scope::recreates_nearby(slot);
    ChainDraw::new(std::iter::once(first).chain(rest), requested, nearby)
}
