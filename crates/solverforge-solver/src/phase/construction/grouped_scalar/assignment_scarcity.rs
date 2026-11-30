use solverforge_core::domain::PlanningSolution;
use solverforge_core::fast_hash::FastMap;

use super::assignment_state::ScalarAssignmentState;
use crate::builder::ScalarAssignmentBinding;
use crate::phase::control::GENERATION_POLL_INTERVAL;

pub(super) fn required_entities_by_scarcity<S, ShouldStop>(
    group: &ScalarAssignmentBinding<S>,
    solution: &S,
    state: &ScalarAssignmentState,
    value_candidate_limit: Option<usize>,
    should_stop: &mut ShouldStop,
) -> Option<Vec<usize>>
where
    S: PlanningSolution,
    ShouldStop: FnMut() -> bool,
{
    let mut entities = Vec::new();
    let mut values = Vec::new();
    for entity_index in 0..group.entity_count(solution) {
        if should_stop() {
            return None;
        }
        if !state.is_required(entity_index) || state.current_value(entity_index).is_some() {
            continue;
        }
        group.candidate_values_into(solution, entity_index, value_candidate_limit, &mut values);
        let candidate_count = values.len();
        if should_stop() {
            return None;
        }
        entities.push((
            candidate_count,
            group.entity_order_key(solution, entity_index),
            entity_index,
        ));
    }
    entities.sort_unstable();
    if should_stop() {
        return None;
    }
    Some(
        entities
            .into_iter()
            .map(|(_, _, entity_index)| entity_index)
            .collect(),
    )
}

pub(super) fn required_value_degrees<S, ShouldStop>(
    group: &ScalarAssignmentBinding<S>,
    solution: &S,
    entities: &[usize],
    value_candidate_limit: Option<usize>,
    should_stop: &mut ShouldStop,
) -> Option<FastMap<usize, usize>>
where
    S: PlanningSolution,
    ShouldStop: FnMut() -> bool,
{
    let mut degrees = FastMap::default();
    let mut processed_edges = 0usize;
    let mut values = Vec::new();
    for entity_index in entities {
        if should_stop() {
            return None;
        }
        group.candidate_values_into(solution, *entity_index, value_candidate_limit, &mut values);
        for value in values.iter().copied() {
            *degrees.entry(value).or_insert(0) += 1;
            processed_edges += 1;
            if processed_edges.is_multiple_of(GENERATION_POLL_INTERVAL) && should_stop() {
                return None;
            }
        }
    }
    if should_stop() {
        return None;
    }
    Some(degrees)
}

pub(super) fn sort_values_by_required_scarcity<S>(
    group: &ScalarAssignmentBinding<S>,
    solution: &S,
    entity_index: usize,
    degrees: &FastMap<usize, usize>,
    values: &mut [usize],
) {
    values.sort_by_key(|value| {
        (
            degrees.get(value).copied().unwrap_or(usize::MAX),
            group.value_order_key(solution, entity_index, *value),
            *value,
        )
    });
}
