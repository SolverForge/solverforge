//! Native element access for a compiled precedence cursor's graph and durations.

use std::fmt;

use solverforge_core::domain::PlanningSolution;

use crate::builder::context::{list_access::ListAccess, RuntimeListSlot};
use crate::heuristic::selector::list_kernel::{critical_analysis_from_graph, CriticalAnalysis};
use crate::heuristic::selector::nearby_list_change::CrossEntityDistanceMeter;
use crate::heuristic::selector::precedence_route::{
    build_precedence_route_graph, PrecedenceRouteGraph,
};

pub(super) fn runtime_precedence_analysis<S, V, DM, IDM>(
    slot: &RuntimeListSlot<S, V, DM, IDM>,
    solution: &S,
    route_graph: Option<PrecedenceRouteGraph>,
    guided: bool,
) -> Option<CriticalAnalysis>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    V: Clone + PartialEq + Send + Sync + fmt::Debug + 'static,
    DM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
    IDM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
{
    if !slot.precedence_policy().is_explicit() {
        return None;
    }
    let route_graph = route_graph?;
    let durations = match slot {
        RuntimeListSlot::Static { slot, .. } => precedence_durations(slot, solution)?,
        RuntimeListSlot::Dynamic(slot) => precedence_durations(&**slot, solution)?,
    };
    let entities = (0..ListAccess::entity_count(slot, solution)).collect::<Vec<_>>();
    Some(critical_analysis_from_graph(
        &durations,
        &entities,
        route_graph,
        guided,
    ))
}

pub(super) fn runtime_precedence_graph<S, V, DM, IDM>(
    slot: &RuntimeListSlot<S, V, DM, IDM>,
    solution: &S,
) -> Option<PrecedenceRouteGraph>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    V: Clone + PartialEq + Send + Sync + fmt::Debug + 'static,
    DM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
    IDM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
{
    if !slot.precedence_policy().has_successors() {
        return None;
    }
    match slot {
        RuntimeListSlot::Static { slot, .. } => precedence_graph(slot, solution),
        RuntimeListSlot::Dynamic(slot) => precedence_graph(&**slot, solution),
    }
}

fn precedence_durations<S>(slot: &impl ListAccess<S>, solution: &S) -> Option<Vec<i64>> {
    (0..slot.element_count(solution))
        .map(|index| {
            let element = slot.index_to_element(solution, index)?;
            let duration = slot
                .precedence_duration(solution, element)
                .expect("compiled precedence leaf requires validated duration metadata");
            Some(i64::try_from(duration).unwrap_or(i64::MAX))
        })
        .collect()
}

fn precedence_graph<S>(slot: &impl ListAccess<S>, solution: &S) -> Option<PrecedenceRouteGraph> {
    let elements = (0..slot.element_count(solution))
        .map(|index| slot.index_to_element(solution, index))
        .collect::<Option<Vec<_>>>()?;
    Some(build_precedence_route_graph(
        solution,
        &elements,
        |solution, element, successors| {
            slot.extend_precedence_successors(solution, element, successors)
                .expect("compiled precedence leaf requires validated successor metadata");
        },
        |solution| slot.entity_count(solution),
        |solution, entity| slot.list_len(solution, entity),
        |solution, entity, position| slot.list_get(solution, entity, position),
    ))
}
