//! Shared ruin-and-recreate mutation mechanics.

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

pub(crate) fn ruin_is_doable<S, A, D>(access: &A, sources: &RuinSources, score_director: &D) -> bool
where
    S: PlanningSolution,
    A: ListRuinAccess<S>,
    D: Director<S>,
{
    if sources.is_empty() || sources.iter().all(|(_, indices)| indices.is_empty()) {
        return false;
    }
    let solution = score_director.working_solution();
    if sources.iter().any(|(entity, _)| {
        crate::pinning::entity_is_pinned(score_director, access.descriptor_index(), entity)
    }) {
        return false;
    }
    let entity_count = access.entity_count(solution);
    if !access.has_owner_binding() {
        return (0..entity_count).any(|destination| {
            !crate::pinning::entity_is_pinned(
                score_director,
                access.descriptor_index(),
                destination,
            )
        }) && sources.iter().all(|(entity, indices)| {
            let len = access.list_len(solution, entity);
            indices.iter().all(|&index| index < len)
        });
    }

    sources.iter().all(|(entity, indices)| {
        let len = access.list_len(solution, entity);
        indices.iter().all(|&index| {
            if index >= len {
                return false;
            }
            let Some(element) = access.list_get(solution, entity, index) else {
                return false;
            };
            let restriction = access.owner_restriction(solution, entity_count, &element);
            (0..entity_count).any(|destination| {
                restriction.allows(destination)
                    && !crate::pinning::entity_is_pinned(
                        score_director,
                        access.descriptor_index(),
                        destination,
                    )
            })
        })
    })
}

pub(crate) fn ruin_do_move<S, A, D>(
    access: &A,
    sources: &RuinSources,
    skip_empty_destinations: bool,
    destinations: &RecreateDestinations,
    score_director: &mut D,
) -> RuinUndo
where
    S: PlanningSolution,
    A: ListRuinAccess<S>,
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

pub(crate) fn ruin_trial<S, A, D>(
    access: &A,
    sources: &RuinSources,
    skip_empty_destinations: bool,
    destinations: &RecreateDestinations,
    score_director: &mut D,
    control: &mut impl super::Control,
) -> RuinUndo
where
    S: PlanningSolution,
    A: ListRuinAccess<S>,
    D: Director<S>,
{
    let descriptor_index = access.descriptor_index();
    let mut removed = SmallVec::<[(usize, usize, A::Element); 8]>::new();
    for (source, indices) in sources {
        score_director.before_variable_changed(descriptor_index, source);
        let mut source_removed = SmallVec::<[(usize, A::Element); 8]>::new();
        for &index in indices.iter().rev() {
            if !control.edit() {
                score_director.after_variable_changed(descriptor_index, source);
                removed.extend(source_removed.into_iter().map(|(i, v)| (source, i, v)));
                restore_values(access, removed, score_director);
                return RuinUndo::new();
            }
            source_removed.push((
                index,
                access.list_remove(score_director.working_solution_mut(), source, index),
            ));
        }
        source_removed.reverse();
        removed.extend(
            source_removed
                .into_iter()
                .map(|(index, value)| (source, index, value)),
        );
        score_director.after_variable_changed(descriptor_index, source);
    }

    // `removed` owns every displaced element. Recreate takes one element out
    // into an Option slot at a time, circulates that owned value through
    // every trial insert/remove, and transfers the winning insert by
    // ownership. No element is ever cloned; the original-order entry keeps
    // its identity for the undo bookkeeping.
    let mut remaining: Remaining<A::Element> = removed
        .into_iter()
        .enumerate()
        .map(|(index, (source, original_position, value))| {
            (index, source, original_position, Some(value))
        })
        .collect();
    recreate(
        access,
        &mut remaining,
        skip_empty_destinations,
        destinations,
        score_director,
        control,
    )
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
    let mut current_positions = final_positions_after_ordered_insertions(placements);
    let mut values = SmallVec::<[(usize, usize, A::Element); 8]>::with_capacity(placements.len());
    let descriptor_index = access.descriptor_index();
    for i in (0..placements.len()).rev() {
        let (entity, _, removed_index) = placements[i];
        let actual_position = current_positions[i];
        score_director.before_variable_changed(descriptor_index, entity);
        let value = access.list_remove(
            score_director.working_solution_mut(),
            entity,
            actual_position,
        );
        let (source, original_position) = removed_source_entry(sources, removed_index)
            .expect("list ruin undo placement index must map to an original source entry");
        values.push((source, original_position, value));
        score_director.after_variable_changed(descriptor_index, entity);

        for j in 0..i {
            let (other_entity, _, _) = placements[j];
            if other_entity == entity && current_positions[j] > actual_position {
                current_positions[j] -= 1;
            }
        }
    }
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
    let mut current_positions = final_positions_after_ordered_insertions(placements);
    let descriptor_index = access.descriptor_index();
    for i in (0..placements.len()).rev() {
        let (entity, _, removed_index) = placements[i];
        let actual_position = current_positions[i];
        score_director.before_variable_changed(descriptor_index, entity);
        remaining[removed_index].3 = Some(access.list_remove(
            score_director.working_solution_mut(),
            entity,
            actual_position,
        ));
        score_director.after_variable_changed(descriptor_index, entity);
        for j in 0..i {
            let (other_entity, _, _) = placements[j];
            if other_entity == entity && current_positions[j] > actual_position {
                current_positions[j] -= 1;
            }
        }
    }
    let values = remaining
        .iter_mut()
        .filter_map(|(_, source, original_position, element)| {
            element
                .take()
                .map(|value| (*source, *original_position, value))
        })
        .collect::<SmallVec<[(usize, usize, A::Element); 8]>>();
    restore_values(access, values, score_director);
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
    values.sort_by_key(|(entity, original_position, _)| (*entity, *original_position));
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
