//! Native element access for a compiled precedence cursor's graph and durations.

use crate::stats::choice::Observe;
use std::collections::HashMap;
use std::fmt;

use solverforge_core::domain::PlanningSolution;

use crate::builder::context::{list_access::ListAccess, RuntimeListSlot};
use crate::heuristic::selector::list_kernel::{critical_analysis_from_graph, CriticalAnalysis};
use crate::heuristic::selector::nearby_list_change::CrossEntityDistanceMeter;
use crate::heuristic::selector::precedence_route::{
    build_indexed_route_graph, PrecedenceRouteGraph,
};

pub(super) fn runtime_precedence_analysis<S, V, DM, IDM>(
    slot: &RuntimeListSlot<S, V, DM, IDM>,
    solution: &S,
    route_graph: Option<PrecedenceRouteGraph>,
    work: &mut impl Observe,
) -> Result<Option<CriticalAnalysis>, ()>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    V: Clone + PartialEq + Send + Sync + fmt::Debug + 'static,
    DM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
    IDM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
{
    if !slot.precedence_policy().is_explicit() {
        return Ok(None);
    }
    let Some(route_graph) = route_graph else {
        return Ok(None);
    };
    let durations = match slot {
        RuntimeListSlot::Static { slot, .. } => precedence_durations(slot, solution, work)?,
        RuntimeListSlot::Dynamic(slot) => precedence_durations(&**slot, solution, work)?,
    };
    Ok(durations.map(|values| critical_analysis_from_graph(values, route_graph)))
}

pub(super) fn runtime_precedence_graph<S, V, DM, IDM>(
    slot: &RuntimeListSlot<S, V, DM, IDM>,
    solution: &S,
    work: &mut impl Observe,
) -> Result<Option<PrecedenceRouteGraph>, ()>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    V: Clone + PartialEq + Send + Sync + fmt::Debug + 'static,
    DM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
    IDM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
{
    if !slot.precedence_policy().has_successors() {
        return Ok(None);
    }
    match slot {
        RuntimeListSlot::Static { slot, .. } => precedence_graph(slot, solution, work),
        RuntimeListSlot::Dynamic(slot) => precedence_graph(&**slot, solution, work),
    }
}

fn precedence_durations<S>(
    slot: &impl ListAccess<S>,
    solution: &S,
    work: &mut impl Observe,
) -> Result<Option<Vec<i64>>, ()> {
    if work.stopped() {
        return Err(());
    }
    let count = slot.element_count(solution);
    let mut durations = Vec::with_capacity(count);
    for index in 0..count {
        if work.stopped() {
            return Err(());
        }
        let Some(element) = slot.index_to_element(solution, index) else {
            return Ok(None);
        };
        let duration = slot
            .precedence_duration(solution, element)
            .expect("compiled precedence leaf requires validated duration metadata");
        durations.push(i64::try_from(duration).unwrap_or(i64::MAX));
    }
    Ok(Some(durations))
}

#[cfg(test)]
#[path = "../tests/precedence_keys.rs"]
mod tests;

// Generated list elements commonly use their source index as their key.
// Only the suffix after the first mismatch needs a lookup table.
#[derive(Default)]
struct SourceIndices {
    identity_len: usize,
    suffix: HashMap<usize, usize>,
}

impl SourceIndices {
    fn insert(&mut self, index: usize, key: usize, count: usize) {
        if index == self.identity_len && key == index {
            self.identity_len += 1;
        } else if key >= self.identity_len {
            if self.suffix.is_empty() {
                self.suffix.reserve(count - index);
            }
            self.suffix.entry(key).or_insert(index);
        }
    }

    fn resolve(&self, key: usize) -> Option<usize> {
        if key < self.identity_len {
            Some(key)
        } else {
            self.suffix.get(&key).copied()
        }
    }
}

fn precedence_graph<S>(
    slot: &impl ListAccess<S>,
    solution: &S,
    work: &mut impl Observe,
) -> Result<Option<PrecedenceRouteGraph>, ()> {
    if work.stopped() {
        return Err(());
    }
    let count = slot.element_count(solution);
    let mut indices = SourceIndices::default();
    let mut elements = Vec::with_capacity(count);
    for index in 0..count {
        if work.stopped() {
            return Err(());
        }
        let Some(element) = slot.index_to_element(solution, index) else {
            return Ok(None);
        };
        indices.insert(index, slot.element_source_key(solution, &element), count);
        elements.push(element);
    }
    // Successor hooks consume each declared element in order. Only stable keys
    // are needed to resolve their outputs and the subsequent route reads.
    let mut elements = elements.into_iter();
    build_indexed_route_graph(
        count,
        |_, successors| {
            slot.extend_precedence_successors(solution, elements.next().unwrap(), successors)
                .expect("compiled precedence leaf requires validated successor metadata");
        },
        |element, _| Ok(indices.resolve(slot.element_source_key(solution, element))),
        slot.entity_count(solution),
        |entity| slot.list_len(solution, entity),
        |entity, position| slot.list_get(solution, entity, position),
        work,
    )
    .map(Some)
    .ok_or(())
}
