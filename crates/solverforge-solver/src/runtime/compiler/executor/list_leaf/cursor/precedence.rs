//! Native element access for a compiled precedence cursor's graph and durations.

use crate::stats::choice::Observe;
use std::collections::HashMap;
use std::fmt;

use solverforge_core::domain::PlanningSolution;

use crate::builder::context::{list_access::ListAccess, RuntimeListSlot};
use crate::heuristic::selector::nearby_list_change::CrossEntityDistanceMeter;
use crate::heuristic::selector::precedence_route::{
    build_indexed_route_graph, PrecedenceRouteGraph,
};

pub(super) fn runtime_precedence_graph<S, V, DM, IDM>(
    slot: &RuntimeListSlot<'_, S, V, DM, IDM>,
    solution: &S,
    durations: Option<&mut Vec<i64>>,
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
        RuntimeListSlot::Static { slot, .. } => precedence_graph(*slot, solution, durations, work),
        RuntimeListSlot::Dynamic(slot) => precedence_graph(&**slot, solution, durations, work),
    }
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
    durations: Option<&mut Vec<i64>>,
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
    let graph = build_indexed_route_graph(
        count,
        |index, successors| {
            slot.extend_precedence_successors(solution, &elements[index], successors)
                .expect("compiled precedence leaf requires validated successor metadata");
        },
        |element, _| Ok(indices.resolve(slot.element_source_key(solution, element))),
        slot.entity_count(solution),
        |entity| slot.list_len(solution, entity),
        |entity, position| slot.list_get(solution, entity, position),
        work,
    )
    .ok_or(())?;
    if let Some(durations) = durations {
        durations.reserve(count);
        for element in &elements {
            if work.stopped() {
                return Err(());
            }
            let duration = slot
                .precedence_duration(solution, element)
                .expect("compiled precedence leaf requires validated duration metadata");
            durations.push(i64::try_from(duration).unwrap_or(i64::MAX));
        }
    }
    Ok(Some(graph))
}
