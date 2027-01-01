use std::ops::ControlFlow;

use smallvec::SmallVec;
use solverforge_config::RecreateHeuristicType;
use solverforge_core::domain::PlanningSolution;
use solverforge_core::score::Score;
use solverforge_scoring::Director;

use crate::builder::context::scalar_access::ScalarSlotRef;

use super::super::spec::RuntimeScalarRecipe;
use super::{recipe_slot, RuntimeScalarMoveUndo};

pub(super) fn is_doable<S>(recipe: &RuntimeScalarRecipe<'_, S>, solution: &S) -> bool
where
    S: PlanningSolution,
{
    match recipe {
        RuntimeScalarRecipe::Change {
            slot,
            entity_index,
            to_value,
        } => {
            entity_exists(slot, solution, *entity_index)
                && slot.current_value(solution, *entity_index) != *to_value
                && change_is_legal(slot, solution, *entity_index, *to_value)
        }
        RuntimeScalarRecipe::Swap {
            slot,
            entity_indices: [left_entity_index, right_entity_index],
        } => {
            *left_entity_index != *right_entity_index
                && entity_exists(slot, solution, *left_entity_index)
                && entity_exists(slot, solution, *right_entity_index)
                && swap_is_legal(slot, solution, *left_entity_index, *right_entity_index)
        }
        RuntimeScalarRecipe::PillarChange {
            slot,
            entity_indices,
            to_value,
        } => {
            !entity_indices.is_empty()
                && entity_indices
                    .iter()
                    .copied()
                    .all(|entity| entity_exists(slot, solution, entity))
                && entity_indices.iter().any(|&entity| {
                    slot.current_value(solution, entity) != Some(*to_value)
                        && change_is_legal(slot, solution, entity, Some(*to_value))
                })
        }
        RuntimeScalarRecipe::PillarSwap { slot, .. } => {
            let (left_indices, right_indices) = recipe.entity_slices();
            let (Some(&left), Some(&right)) = (left_indices.first(), right_indices.first()) else {
                return false;
            };
            left_indices
                .iter()
                .chain(right_indices)
                .copied()
                .all(|entity| entity_exists(slot, solution, entity))
                && slot.current_value(solution, left) != slot.current_value(solution, right)
                && pillar_swap_is_legal(slot, solution, left_indices, right_indices)
        }
        RuntimeScalarRecipe::RuinRecreate {
            slot,
            entity_indices,
            value_candidate_limit,
            ..
        } => {
            !entity_indices.is_empty()
                && entity_indices
                    .iter()
                    .copied()
                    .all(|entity| entity_exists(slot, solution, entity))
                && entity_indices
                    .iter()
                    .any(|&entity| slot.current_value(solution, entity).is_some())
                && (slot.allows_unassigned()
                    || entity_indices.iter().all(|&entity| {
                        slot.current_value(solution, entity).is_none()
                            || has_recreate_candidate(
                                slot,
                                solution,
                                entity,
                                *value_candidate_limit,
                            )
                    }))
        }
    }
}

pub(super) fn do_move<S, D>(
    recipe: &RuntimeScalarRecipe<'_, S>,
    director: &mut D,
) -> RuntimeScalarMoveUndo
where
    S: PlanningSolution,
    S::Score: Score,
    D: Director<S>,
{
    match recipe {
        RuntimeScalarRecipe::Change {
            slot,
            entity_index,
            to_value,
        } => {
            let old = slot.current_value(director.working_solution(), *entity_index);
            apply_one(slot, director, *entity_index, *to_value);
            RuntimeScalarMoveUndo::Change(old)
        }
        RuntimeScalarRecipe::Swap {
            slot,
            entity_indices,
        } => {
            let solution = director.working_solution();
            let old = [
                slot.current_value(solution, entity_indices[0]),
                slot.current_value(solution, entity_indices[1]),
            ];
            apply_many(slot, director, (entity_indices, &[]), |i| old[1 - i]);
            RuntimeScalarMoveUndo::Swap(old)
        }
        RuntimeScalarRecipe::PillarChange {
            slot,
            entity_indices,
            to_value,
        } => {
            let old = old_values(slot, director.working_solution(), (entity_indices, &[]));
            apply_many(slot, director, (entity_indices, &[]), |_| Some(*to_value));
            RuntimeScalarMoveUndo::Many(old)
        }
        RuntimeScalarRecipe::PillarSwap { slot, .. } => {
            let indices = recipe.entity_slices();
            let old = old_values(slot, director.working_solution(), indices);
            let (left, right) = old.split_at(indices.0.len());
            apply_many(slot, director, indices, |i| {
                let other = if i < left.len() { right } else { left };
                other.first().copied().flatten()
            });
            RuntimeScalarMoveUndo::Many(old)
        }
        RuntimeScalarRecipe::RuinRecreate {
            slot,
            entity_indices,
            value_candidate_limit,
            recreate_heuristic_type,
        } => {
            if !is_doable(recipe, director.working_solution()) {
                return RuntimeScalarMoveUndo::Many(SmallVec::new());
            }
            RuntimeScalarMoveUndo::Many(run_ruin_recreate(
                slot,
                director,
                entity_indices,
                *value_candidate_limit,
                *recreate_heuristic_type,
            ))
        }
    }
}

pub(super) fn undo_move<S, D>(
    recipe: &RuntimeScalarRecipe<'_, S>,
    director: &mut D,
    undo: RuntimeScalarMoveUndo,
) where
    S: PlanningSolution,
    S::Score: Score,
    D: Director<S>,
{
    match (recipe, undo) {
        (
            RuntimeScalarRecipe::Change {
                slot, entity_index, ..
            },
            RuntimeScalarMoveUndo::Change(old),
        ) => {
            apply_one(slot, director, *entity_index, old);
        }
        (
            RuntimeScalarRecipe::Swap {
                slot,
                entity_indices,
            },
            RuntimeScalarMoveUndo::Swap(old),
        ) => {
            apply_many(slot, director, (entity_indices, &[]), |i| old[i]);
        }
        (_, RuntimeScalarMoveUndo::Many(old)) => {
            if !old.is_empty() {
                let indices = recipe.entity_slices();
                debug_assert_eq!(indices.0.len() + indices.1.len(), old.len());
                apply_many(recipe_slot(recipe), director, indices, |i| old[i]);
            }
        }
        _ => panic!("runtime scalar move undo shape must match recipe"),
    }
}

fn entity_exists<S>(slot: &ScalarSlotRef<'_, S>, solution: &S, entity_index: usize) -> bool {
    entity_index < slot.entity_count(solution)
}

pub(super) fn change_is_legal<S>(
    slot: &ScalarSlotRef<'_, S>,
    solution: &S,
    entity_index: usize,
    value: Option<usize>,
) -> bool {
    if slot.is_dynamic() {
        slot.value_is_legal(solution, entity_index, value)
    } else {
        value.is_some() || slot.allows_unassigned()
    }
}

fn swap_is_legal<S>(
    slot: &ScalarSlotRef<'_, S>,
    solution: &S,
    left_entity_index: usize,
    right_entity_index: usize,
) -> bool {
    let left = slot.current_value(solution, left_entity_index);
    let right = slot.current_value(solution, right_entity_index);
    if !slot.is_dynamic() {
        // Static public `SwapMove` rechecks only value inequality after a
        // candidate has been selected. Source legality was already applied
        // while enumerating the immutable snapshot.
        return left != right;
    }
    left != right
        && slot.swap_destination_is_legal(solution, left_entity_index, right)
        && slot.swap_destination_is_legal(solution, right_entity_index, left)
}

fn pillar_swap_is_legal<S>(
    slot: &ScalarSlotRef<'_, S>,
    solution: &S,
    left_indices: &[usize],
    right_indices: &[usize],
) -> bool {
    let (Some(&left), Some(&right)) = (left_indices.first(), right_indices.first()) else {
        return false;
    };
    if !slot.is_dynamic() {
        // As with scalar swap, the native public pillar move retains its
        // selected compatibility and only rechecks the representative values.
        return slot.current_value(solution, left) != slot.current_value(solution, right);
    }
    let left_value = slot.current_value(solution, left);
    let right_value = slot.current_value(solution, right);
    left_indices
        .iter()
        .copied()
        .all(|entity| slot.swap_destination_is_legal(solution, entity, right_value))
        && right_indices
            .iter()
            .copied()
            .all(|entity| slot.swap_destination_is_legal(solution, entity, left_value))
}

fn has_recreate_candidate<S>(
    slot: &ScalarSlotRef<'_, S>,
    solution: &S,
    entity_index: usize,
    limit: Option<usize>,
) -> bool {
    let mut found = false;
    slot.visit_candidate_values(solution, entity_index, limit, &mut |_| found = true);
    found
}

fn apply_one<S, D>(
    slot: &ScalarSlotRef<'_, S>,
    director: &mut D,
    entity_index: usize,
    value: Option<usize>,
) where
    S: PlanningSolution,
    D: Director<S>,
{
    director.before_variable_changed(slot.descriptor_index(), entity_index);
    slot.set_value(director.working_solution_mut(), entity_index, value);
    director.after_variable_changed(slot.descriptor_index(), entity_index);
}

fn old_values<S>(
    slot: &ScalarSlotRef<'_, S>,
    solution: &S,
    (left, right): (&[usize], &[usize]),
) -> SmallVec<[Option<usize>; 8]> {
    left.iter()
        .chain(right)
        .map(|&entity| slot.current_value(solution, entity))
        .collect()
}

fn apply_many<S, D>(
    slot: &ScalarSlotRef<'_, S>,
    director: &mut D,
    (left, right): (&[usize], &[usize]),
    value_at: impl Fn(usize) -> Option<usize>,
) where
    S: PlanningSolution,
    D: Director<S>,
{
    for &entity in left.iter().chain(right) {
        director.before_variable_changed(slot.descriptor_index(), entity);
    }
    for (i, &entity) in left.iter().chain(right).enumerate() {
        slot.set_value(director.working_solution_mut(), entity, value_at(i));
    }
    for &entity in left.iter().chain(right) {
        director.after_variable_changed(slot.descriptor_index(), entity);
    }
}

fn run_ruin_recreate<S, D>(
    slot: &ScalarSlotRef<'_, S>,
    director: &mut D,
    entity_indices: &[usize],
    value_candidate_limit: Option<usize>,
    recreate_heuristic_type: RecreateHeuristicType,
) -> SmallVec<[Option<usize>; 8]>
where
    S: PlanningSolution,
    S::Score: Score,
    D: Director<S>,
{
    let mut undo = SmallVec::<[Option<usize>; 8]>::with_capacity(entity_indices.len());
    for &entity in entity_indices {
        undo.push(slot.current_value(director.working_solution(), entity));
        apply_one(slot, director, entity, None);
    }
    for &entity in entity_indices {
        if slot
            .current_value(director.working_solution(), entity)
            .is_some()
        {
            continue;
        }
        let selected = match recreate_heuristic_type {
            RecreateHeuristicType::FirstFit => {
                choose_first_fit(slot, director, entity, value_candidate_limit)
            }
            RecreateHeuristicType::CheapestInsertion => {
                choose_cheapest_insertion(slot, director, entity, value_candidate_limit)
            }
        };
        if let Some(value) = selected {
            apply_one(slot, director, entity, Some(value));
        }
    }
    undo
}

fn choose_first_fit<S, D>(
    slot: &ScalarSlotRef<'_, S>,
    director: &mut D,
    entity_index: usize,
    value_candidate_limit: Option<usize>,
) -> Option<usize>
where
    S: PlanningSolution,
    S::Score: Score,
    D: Director<S>,
{
    let baseline = slot.allows_unassigned().then(|| director.calculate_score());
    let mut selected = None;
    trial_values(
        slot,
        director,
        entity_index,
        value_candidate_limit,
        |_, value, score| {
            if baseline.is_none_or(|baseline| score > baseline) {
                selected = Some(value);
                return ControlFlow::Break(());
            }
            ControlFlow::Continue(())
        },
    );
    selected
}

fn choose_cheapest_insertion<S, D>(
    slot: &ScalarSlotRef<'_, S>,
    director: &mut D,
    entity_index: usize,
    value_candidate_limit: Option<usize>,
) -> Option<usize>
where
    S: PlanningSolution,
    S::Score: Score,
    D: Director<S>,
{
    let baseline = slot.allows_unassigned().then(|| director.calculate_score());
    let mut best: Option<(usize, usize, S::Score)> = None;
    trial_values(
        slot,
        director,
        entity_index,
        value_candidate_limit,
        |order, value, score| {
            if best.as_ref().is_none_or(|(best_order, _, best_score)| {
                score > *best_score || (score == *best_score && order < *best_order)
            }) {
                best = Some((order, value, score));
            }
            ControlFlow::Continue(())
        },
    );
    best.and_then(|(_, value, score)| {
        baseline
            .is_none_or(|baseline| score >= baseline)
            .then_some(value)
    })
}

/// Scores each legal candidate value of `entity_index` in candidate order,
/// handing `(order, value, score)` to `visit` until it breaks.
///
/// The entity is retracted once before its first trial and re-inserted once,
/// with its original value, after its last: between two trials the director
/// sees only one value leaving and the next arriving, so a trial costs one
/// retraction and one insertion of the entity rather than two of each.
fn trial_values<S, D>(
    slot: &ScalarSlotRef<'_, S>,
    director: &mut D,
    entity_index: usize,
    value_candidate_limit: Option<usize>,
    mut visit: impl FnMut(usize, usize, S::Score) -> ControlFlow<()>,
) where
    S: PlanningSolution,
    S::Score: Score,
    D: Director<S>,
{
    let mut candidates = SmallVec::<[usize; 8]>::new();
    slot.visit_candidate_values(
        director.working_solution(),
        entity_index,
        value_candidate_limit,
        &mut |value| candidates.push(value),
    );
    let descriptor_index = slot.descriptor_index();
    let original = slot.current_value(director.working_solution(), entity_index);
    let mut opened = None;
    for (order, value) in candidates.into_iter().enumerate() {
        if !change_is_legal(slot, director.working_solution(), entity_index, Some(value)) {
            continue;
        }
        if opened.is_none() {
            opened = Some(director.snapshot_score_state());
            director.before_variable_changed(descriptor_index, entity_index);
        }
        slot.set_value(director.working_solution_mut(), entity_index, Some(value));
        director.after_variable_changed(descriptor_index, entity_index);
        let score = director.calculate_score();
        director.before_variable_changed(descriptor_index, entity_index);
        // Legality reads the entity's original value, as outside a trial.
        slot.set_value(director.working_solution_mut(), entity_index, original);
        if visit(order, value, score).is_break() {
            break;
        }
    }
    if let Some(score_state) = opened {
        director.after_variable_changed(descriptor_index, entity_index);
        director.restore_score_state(score_state);
    }
}
