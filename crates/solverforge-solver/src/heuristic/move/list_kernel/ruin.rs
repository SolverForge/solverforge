//! Shared ruin-and-recreate mutation mechanics.

#[cfg(test)]
mod tests;

use smallvec::{smallvec, SmallVec};
use solverforge_core::domain::PlanningSolution;
use solverforge_scoring::Director;

use crate::heuristic::r#move::metadata::{
    encode_usize, hash_str, MoveTabuScope, ScopedValueTabuToken,
};
use crate::heuristic::r#move::MoveTabuSignature;

use super::recreate_destinations::RecreateDestinations;
use super::ruin_recreate::{recreate, Remaining};
use super::{ListMoveAccess, ListRuinAccess, RuinSources};

pub(crate) type RuinUndo = SmallVec<[(usize, usize, usize); 8]>;

pub(crate) fn single_ruin_source(entity: usize, mut indices: SmallVec<[usize; 8]>) -> RuinSources {
    indices.sort_unstable();
    RuinSources::single(entity, indices)
}

/// Merges sources: one entry per entity, ascending, positions sorted and
/// distinct, empty entries dropped.
pub(crate) fn merged_ruin_sources(sources: RuinSources) -> RuinSources {
    sources.canonical()
}

#[cfg(test)]
pub(crate) fn ruin_entity_indices(sources: &RuinSources) -> SmallVec<[usize; 8]> {
    sources.iter().map(|(entity, _)| entity).collect()
}

pub(crate) fn ruin_count(sources: &RuinSources) -> usize {
    sources.position_count()
}

#[cfg(test)]
pub(crate) fn final_positions_after_insertions(
    placements: &SmallVec<[(usize, usize); 8]>,
) -> SmallVec<[usize; 8]> {
    let mut current_positions = SmallVec::with_capacity(placements.len());
    for i in 0..placements.len() {
        let (entity, insert_position) = placements[i];
        for j in 0..i {
            let (previous_entity, _) = placements[j];
            if previous_entity == entity && current_positions[j] >= insert_position {
                current_positions[j] += 1;
            }
        }
        current_positions.push(insert_position);
    }
    current_positions
}

pub(super) fn final_positions_after_ordered_insertions(
    placements: &RuinUndo,
) -> SmallVec<[usize; 8]> {
    let mut current_positions = SmallVec::with_capacity(placements.len());
    for i in 0..placements.len() {
        let (entity, insert_position, _) = placements[i];
        for j in 0..i {
            let (previous_entity, _, _) = placements[j];
            if previous_entity == entity && current_positions[j] >= insert_position {
                current_positions[j] += 1;
            }
        }
        current_positions.push(insert_position);
    }
    current_positions
}

pub(crate) fn ruin_is_doable<S, A, D>(
    access: &A,
    sources: &RuinSources,
    score_director: &D,
    control: &mut impl super::Control,
) -> bool
where
    S: PlanningSolution,
    A: ListRuinAccess<S>,
    D: Director<S>,
{
    if sources.position_count() == 0 {
        return false;
    }
    let solution = score_director.working_solution();
    let entity_count = access.entity_count(solution);
    let descriptor = access.descriptor_index();
    for (entity, _) in sources {
        if !control.poll()
            || entity >= entity_count
            || crate::pinning::entity_is_pinned(score_director, descriptor, entity)
        {
            return false;
        }
    }
    let bound = access.has_owner_binding();
    for (entity, indices) in sources {
        if !control.poll() {
            return false;
        }
        let len = access.list_len(solution, entity);
        if !bound {
            // Every source is already a legal unpinned destination.
            if indices
                .chunks(64)
                .any(|chunk| !control.poll() || chunk.iter().any(|&i| i >= len))
            {
                return false;
            }
            continue;
        }
        for &index in indices {
            if !control.poll() || index >= len {
                return false;
            }
            let Some(element) = access.list_get(solution, entity, index) else {
                return false;
            };
            let restriction = access.owner_restriction(solution, entity_count, &element);
            // The source is unpinned. Only a different fixed owner needs a pin check.
            if !control.poll()
                || (!restriction.allows(entity)
                    && !restriction.candidates(entity_count).any(|destination| {
                        !crate::pinning::entity_is_pinned(score_director, descriptor, destination)
                    }))
            {
                return false;
            }
        }
    }
    control.poll()
}

pub(crate) fn ruin_do_move<S, A, D, const NATIVE: bool>(
    access: &A,
    sources: &RuinSources,
    skip_empty_destinations: bool,
    destinations: &RecreateDestinations,
    score_director: &mut D,
) -> RuinUndo
where
    S: PlanningSolution,
    A: super::TrialAdvance<S, NATIVE>,
    D: Director<S>,
{
    ruin_trial(
        access,
        sources,
        skip_empty_destinations,
        destinations,
        score_director,
        &mut (),
    )
}

pub(crate) fn ruin_trial<S, A, D, const NATIVE: bool>(
    access: &A,
    sources: &RuinSources,
    skip_empty_destinations: bool,
    destinations: &RecreateDestinations,
    score_director: &mut D,
    control: &mut impl super::Control,
) -> RuinUndo
where
    S: PlanningSolution,
    A: super::TrialAdvance<S, NATIVE>,
    D: Director<S>,
{
    // Each probe needs a score. A denied score can leave one last probe
    // applied, but then at least one winning insertion is still unspent.
    let structural = (sources.position_count() as u64).saturating_mul(2);
    let edits = control
        .remaining_scores()
        .unwrap_or(u64::MAX)
        .saturating_add(structural);
    control.with_edits(edits, |control| {
        let descriptor_index = access.descriptor_index();
        let mut remaining = Remaining::with_capacity(sources.position_count());
        for (source, indices) in sources {
            let first = remaining.len();
            score_director.before_variable_changed(descriptor_index, source);
            for (offset, &index) in indices.iter().enumerate().rev() {
                if !control.edit() {
                    break;
                }
                let value =
                    access.list_remove(score_director.working_solution_mut(), source, index);
                remaining.push((first + offset, source, index, Some(value)));
            }
            score_director.after_variable_changed(descriptor_index, source);
            let run = &mut remaining[first..];
            if run.len() != indices.len() || !order_removed_run(run, control) {
                restore_remaining_elements(
                    access,
                    &RuinUndo::new(),
                    &mut remaining,
                    score_director,
                );
                return RuinUndo::new();
            }
        }
        recreate(
            access,
            &mut remaining,
            skip_empty_destinations,
            destinations,
            score_director,
            control,
        )
    })
}

// Removal visits positions backwards; recreate breaks ties in source order.
// Empty runs have no edit poll, and long runs need polls during reversal.
fn order_removed_run<T>(run: &mut [T], control: &mut impl super::Control) -> bool {
    if run.is_empty() {
        return control.poll();
    }
    if run.len() <= 8 {
        run.reverse();
        return true;
    }
    for i in 0..run.len() / 2 {
        if !control.poll() {
            return false;
        }
        run.swap(i, run.len() - 1 - i);
    }
    true
}

/// Whether a ruin-and-recreate application that returned `placements` put
/// every removed element back at its source entity and original position,
/// leaving the lists exactly as it found them. An empty record means recreate
/// found no placement and restored every element itself.
pub(crate) fn ruin_left_solution_unchanged(sources: &RuinSources, placements: &RuinUndo) -> bool {
    placements_restore_sources(placements, |removed_index| {
        removed_source_entry(sources, removed_index)
    })
}

/// Whether every placement, `(entity, insert position, removed index)` in
/// insertion order, ends at the `(entity, position)` its element was removed
/// from, which `source` returns by removed index.
pub(super) fn placements_restore_sources(
    placements: &RuinUndo,
    source: impl Fn(usize) -> Option<(usize, usize)>,
) -> bool {
    let final_positions = final_positions_after_ordered_insertions(placements);
    placements
        .iter()
        .zip(final_positions)
        .all(|(&(entity, _, removed_index), position)| {
            source(removed_index) == Some((entity, position))
        })
}

/// Undo in reverse insertion order: each position is valid again as soon
/// as later insertions are gone. No intermediate list in a run is scored.
pub(super) fn retract_placements<S, A, D>(
    access: &A,
    placements: &RuinUndo,
    director: &mut D,
    mut recover: impl FnMut(usize, A::Element),
) where
    S: PlanningSolution,
    A: ListRuinAccess<S>,
    D: Director<S>,
{
    let descriptor = access.descriptor_index();
    for run in placements.chunk_by(|a, b| a.0 == b.0).rev() {
        let entity = run[0].0;
        director.before_variable_changed(descriptor, entity);
        for &(_, position, index) in run.iter().rev() {
            recover(
                index,
                access.list_remove(director.working_solution_mut(), entity, position),
            );
        }
        director.after_variable_changed(descriptor, entity);
    }
}

pub(crate) fn ruin_undo_move<S, A, D>(
    access: &A,
    sources: &RuinSources,
    placements: &RuinUndo,
    score_director: &mut D,
) where
    S: PlanningSolution,
    A: ListRuinAccess<S>,
    D: Director<S>,
{
    let mut values = SmallVec::<[(usize, usize, A::Element); 8]>::with_capacity(placements.len());
    retract_placements(
        access,
        placements,
        score_director,
        |removed_index, value| {
            let (source, original_position) = removed_source_entry(sources, removed_index)
                .expect("list ruin undo placement index must map to an original source entry");
            values.push((source, original_position, value));
        },
    );
    restore_values(access, values, score_director);
}

pub(crate) fn ruin_tabu_signature<S, A, D>(
    access: &A,
    sources: &RuinSources,
    entity_indices: &[usize],
    score_director: &D,
) -> MoveTabuSignature
where
    S: PlanningSolution,
    A: ListMoveAccess<S>,
    D: Director<S>,
{
    let mut value_ids = SmallVec::<[u64; 2]>::new();
    for (entity, indices) in sources {
        for &index in indices {
            let value = access.list_get(score_director.working_solution(), entity, index);
            value_ids.push(access.tabu_value_id(score_director.working_solution(), value.as_ref()));
        }
    }
    let scope = MoveTabuScope::new(access.descriptor_index(), access.variable_name());
    let destination_value_tokens: SmallVec<[ScopedValueTabuToken; 2]> = value_ids
        .iter()
        .copied()
        .map(|value| scope.value_token(value))
        .collect();
    let mut move_id = smallvec![
        encode_usize(access.descriptor_index()),
        hash_str(access.variable_name()),
        encode_usize(sources.len()),
        encode_usize(ruin_count(sources))
    ];
    for (entity, indices) in sources {
        move_id.push(encode_usize(entity));
        move_id.push(encode_usize(indices.len()));
        move_id.extend(indices.iter().map(|&index| encode_usize(index)));
    }
    move_id.extend(value_ids.iter().copied());
    MoveTabuSignature::from_self_undoing_identity(scope, move_id)
        .with_entity_tokens(
            entity_indices
                .iter()
                .copied()
                .map(encode_usize)
                .map(|entity| scope.entity_token(entity)),
        )
        .with_destination_value_tokens(destination_value_tokens)
}

pub(super) fn restore_remaining_elements<S, A, D>(
    access: &A,
    placements: &RuinUndo,
    remaining: &mut Remaining<A::Element>,
    score_director: &mut D,
) where
    S: PlanningSolution,
    A: ListRuinAccess<S>,
    D: Director<S>,
{
    retract_placements(
        access,
        placements,
        score_director,
        |removed_index, value| {
            remaining[removed_index].3 = Some(value);
        },
    );
    // A stop can leave the last source only partially removed, in reverse
    // position order. Restore from the existing slots, including spilled runs.
    remaining.sort_unstable_by_key(|&(_, source, position, _)| (source, position));
    let values = remaining
        .drain(..)
        .filter_map(|(_, source, position, element)| {
            element.map(|value| (source, position, value))
        });
    insert_originals(access, values, score_director);
}

pub(super) fn restore_values<S, A, D>(
    access: &A,
    mut values: SmallVec<[(usize, usize, A::Element); 8]>,
    score_director: &mut D,
) where
    S: PlanningSolution,
    A: ListRuinAccess<S>,
    D: Director<S>,
{
    values.sort_unstable_by_key(|(entity, original_position, _)| (*entity, *original_position));
    insert_originals(access, values, score_director);
}

pub(super) fn insert_originals<S, A, D>(
    access: &A,
    values: impl IntoIterator<Item = (usize, usize, A::Element)>,
    score_director: &mut D,
) where
    S: PlanningSolution,
    A: ListRuinAccess<S>,
    D: Director<S>,
{
    let descriptor_index = access.descriptor_index();
    let mut current_entity = None;
    for (entity, original_position, value) in values {
        if current_entity != Some(entity) {
            if let Some(previous_entity) = current_entity {
                score_director.after_variable_changed(descriptor_index, previous_entity);
            }
            score_director.before_variable_changed(descriptor_index, entity);
            current_entity = Some(entity);
        }
        access.list_insert(
            score_director.working_solution_mut(),
            entity,
            original_position,
            value,
        );
    }
    if let Some(entity) = current_entity {
        score_director.after_variable_changed(descriptor_index, entity);
    }
}

pub(super) fn removed_source_entry(
    sources: &RuinSources,
    target_index: usize,
) -> Option<(usize, usize)> {
    let mut offset = 0usize;
    for (entity, indices) in sources {
        if target_index < offset + indices.len() {
            return Some((entity, indices[target_index - offset]));
        }
        offset += indices.len();
    }
    None
}
