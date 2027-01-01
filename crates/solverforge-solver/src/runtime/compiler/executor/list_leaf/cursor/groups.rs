//! Per-step group snapshots for the group cursors and grouped ruin.

use crate::stats::choice::Observe;
use std::fmt;

use solverforge_core::domain::PlanningSolution;

use crate::builder::context::{list_access::ListAccess, RuntimeListSlot};
use crate::heuristic::r#move::list_kernel::MemberCoordinates;
use crate::heuristic::selector::list_kernel::{ChainDraw, GroupSnapshot};
use crate::heuristic::selector::move_selector::{MoveStreamContext, SearchBias};
use crate::heuristic::selector::nearby_list_change::CrossEntityDistanceMeter;
use crate::list_groups::JointBounds;
use crate::list_placement::OwnerRestriction;

use super::super::emission::RuntimeListEmitter;
use super::super::group_emission::GroupedRuinEmitter;
use super::probe::runtime_owner_at;

/// Every fully assigned group with its members' coordinates and the owners
/// every member allows.
pub(super) fn runtime_group_snapshots<S, V, DM, IDM>(
    slot: &RuntimeListSlot<'_, S, V, DM, IDM>,
    solution: &S,
    work: &mut impl Observe,
) -> Option<Vec<GroupSnapshot>>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    V: Clone + PartialEq + Send + Sync + fmt::Debug + 'static,
    DM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
    IDM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
{
    let Some(groups) = slot.scan_element_groups(solution, work).ok()? else {
        return Some(Vec::new());
    };
    let placement = slot.scan_group_members(&groups, solution, work)?;
    let entity_count = ListAccess::entity_count(slot, solution);
    let explicit = slot.ownership_policy().is_explicit();
    let mut snapshots = Vec::new();
    'groups: for group in 0..groups.group_count() {
        let mut members = MemberCoordinates::new();
        for member in 0..groups.members(group).len() {
            if work.stopped() {
                return None;
            }
            let Some(position) = placement.member_position(&groups, group, member) else {
                continue 'groups;
            };
            members.push(position);
        }
        let mut restriction = OwnerRestriction::Unrestricted;
        if explicit {
            for &(entity, position) in &members {
                if work.stopped() {
                    return None;
                }
                restriction = restriction.and(
                    runtime_owner_at(slot, solution, entity_count, entity, position, true, None)
                        .expect("a located member is in its list"),
                );
            }
        }
        snapshots.push(GroupSnapshot {
            members,
            restriction,
        });
    }
    Some(snapshots)
}

pub(super) fn list_lengths<S>(
    slot: &impl ListAccess<S>,
    solution: &S,
    work: &mut impl Observe,
) -> Option<Vec<usize>> {
    (0..slot.entity_count(solution))
        .map(|entity| (!work.stopped()).then(|| slot.list_len(solution, entity)))
        .collect()
}

/// The ruin emitter of a slot with element groups, or `None` without them.
pub(super) fn runtime_grouped_ruin_emitter<'a, S, V, DM, IDM>(
    move_access: RuntimeListSlot<'a, S, V, DM, IDM>,
    solution: &S,
    skip_empty_destinations: bool,
    bounds: JointBounds,
    work: &mut impl Observe,
) -> Result<Option<GroupedRuinEmitter<'a, S, V, DM, IDM>>, ()>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    V: Clone + PartialEq + Send + Sync + fmt::Debug + 'static,
    DM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
    IDM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
{
    let slot = &move_access;
    let Some(groups) = slot.scan_element_groups(solution, work)? else {
        return Ok(None);
    };
    let placement = slot.scan_group_members(&groups, solution, work).ok_or(())?;
    let list_lens = list_lengths(slot, solution, work).ok_or(())?;
    GroupedRuinEmitter::new(
        RuntimeListEmitter::new(move_access, skip_empty_destinations),
        groups,
        placement,
        &list_lens,
        bounds,
        work,
    )
    .map(Some)
    .ok_or(())
}

/// Rotate the first draw across occupied owners; ordinary draws still run on alternate steps.
pub(in super::super) fn elimination_source<S, V, DM, IDM>(
    slot: &RuntimeListSlot<'_, S, V, DM, IDM>,
    solution: &S,
    pinned: impl Fn(usize) -> bool,
    step: u64,
    limit: usize,
    bias: crate::heuristic::selector::move_selector::SearchBias,
    work: &mut impl Observe,
) -> Result<Option<(usize, usize, bool)>, ()>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    V: Clone + PartialEq + Send + Sync + fmt::Debug + 'static,
    DM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
    IDM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
{
    let count = ListAccess::entity_count(slot, solution);
    if count < 2 || !step.is_multiple_of(2) || slot.precedence_policy().has_successors() {
        return Ok(None);
    }
    let start = match bias {
        SearchBias::Focus(descriptor, row)
            if descriptor == slot.descriptor_index() && row < count =>
        {
            row
        }
        _ => ((step / 2) % count as u64) as usize,
    };
    let mut occupied = 0;
    for e in 0..count {
        if work.stopped() {
            return Err(());
        }
        if ListAccess::list_len(slot, solution, e) > 0 && !pinned(e) {
            occupied += 1;
            if occupied == 2 {
                break;
            }
        }
    }
    if occupied < 2 {
        return Ok(None);
    }
    let explicit = slot.ownership_policy().is_explicit();
    'owners: for owner in (start..count).chain(0..start) {
        if work.stopped() {
            return Err(());
        }
        let len = ListAccess::list_len(slot, solution, owner);
        if len == 0 || len > limit || pinned(owner) {
            continue;
        }
        if explicit {
            for pos in 0..len {
                if work.stopped() {
                    return Err(());
                }
                if runtime_owner_at(slot, solution, count, owner, pos, true, None)
                    != Some(OwnerRestriction::Unrestricted)
                {
                    continue 'owners;
                }
            }
        }
        return Ok(Some((
            owner,
            len,
            matches!(bias, SearchBias::Broaden | SearchBias::Escape),
        )));
    }
    Ok(None)
}
/// Sample a pending transfer and a displacement without guessing capacity
/// from the model. Only the completed chain will be scored.
pub(super) fn chain_sources<S, V, DM, IDM>(
    slot: &RuntimeListSlot<'_, S, V, DM, IDM>,
    solution: &S,
    pinned: impl Fn(usize) -> bool,
    context: MoveStreamContext,
    grouped: Option<&GroupedRuinEmitter<'_, S, V, DM, IDM>>,
    work: &mut impl Observe,
) -> Result<Option<ChainDraw>, ()>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    V: Clone + PartialEq + Send + Sync + fmt::Debug + 'static,
    DM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
    IDM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
{
    let n = ListAccess::entity_count(slot, solution);
    let step = context.step_index();
    if n < 3 || step % 4 != 1 || slot.precedence_policy().has_successors() {
        return Ok(None);
    }
    let draw = step / 4;
    // Three or more links can also close on the original vacancy.
    let round = draw / n as u64;
    let requested = 2 + (round % 3) as usize;
    let mut available = 0;
    for e in 0..n {
        if work.stopped() {
            return Err(());
        }
        if !pinned(e) {
            available += 1;
            if available == 3 {
                break;
            }
        }
    }
    if available < 3 {
        return Ok(None);
    }
    let start = (draw % n as u64) as usize;
    let explicit = slot.ownership_policy().is_explicit();
    // One sweep visits every partner at each depth. Within a fixed pair,
    // advance the source position each sweep, then shift the displacement
    // after a full source list. Equal-length lists must not move in lockstep.
    let sweep = round / 3 / (n - 1) as u64;
    let partner = (round / 3 % (n - 1) as u64) as usize;
    let source_seed = round % 3 + partner as u64 + sweep;
    // A stopped partner scan must discard the whole draw, even if it already
    // found two links. map_while terminates before scanning another owner.
    let mut cancelled = false;
    let mut candidate = |offset: usize, seed: u64| {
        if work.stopped() {
            cancelled = true;
            return None;
        }
        let owner = (start + offset) % n;
        let len = ListAccess::list_len(slot, solution, owner);
        if len == 0 || pinned(owner) {
            return Some(None);
        }
        let first = (seed % len as u64) as usize;
        if !explicit && grouped.is_none() {
            return Some(Some(((owner, first), len)));
        }
        // A fixed or oversized unit does not exclude other units on its route.
        let movable = |pos| {
            !explicit
                || runtime_owner_at(slot, solution, n, owner, pos, true, None)
                    == Some(OwnerRestriction::Unrestricted)
        };
        for pos in (first..len).chain(0..first) {
            if work.stopped() {
                cancelled = true;
                return None;
            }
            if match grouped {
                Some(emitter) => emitter.chain_unit_allowed(owner, pos, movable),
                None => movable(pos),
            } {
                return Some(Some(((owner, pos), len)));
            }
        }
        Some(None)
    };
    let mut offsets = 0..n;
    let Some((first, source_len)) = offsets
        .by_ref()
        .map_while(|i| candidate(i, source_seed))
        .flatten()
        .next()
    else {
        return if cancelled { Err(()) } else { Ok(None) };
    };
    if offsets.is_empty() {
        return Ok(None);
    }
    // Rotate the first displacement after each depth cycle. Keep the
    // source fixed and visit each remaining owner at most once.
    let pivot = offsets.start + partner % offsets.len();
    let displaced_seed = first.1 as u64 + partner as u64 + sweep / source_len as u64;
    let rest = (pivot..n)
        .chain(offsets.start..pivot)
        .map_while(|i| candidate(i, displaced_seed))
        .flatten()
        .map(|(position, _)| position);
    let nearby = matches!(context.bias, SearchBias::Broaden | SearchBias::Escape)
        && grouped.is_none()
        && super::super::recreate_scope::recreates_nearby(slot);
    let draw = ChainDraw::new(std::iter::once(first).chain(rest), requested, nearby);
    if cancelled {
        Err(())
    } else {
        Ok(draw)
    }
}
