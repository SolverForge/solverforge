//! Critical-path analysis for the canonical precedence cursor.

#[cfg(test)]
#[path = "../../tests/list_precedence/shared_paths.rs"]
mod tests;

use std::collections::VecDeque;
#[cfg(test)]
use std::fmt::Debug;

#[cfg(test)]
use solverforge_core::domain::PlanningSolution;
#[cfg(test)]
use solverforge_scoring::Director;

#[cfg(test)]
use crate::heuristic::selector::entity::EntitySelector;
#[cfg(test)]
use crate::heuristic::selector::list_support::collect_selected_entities;
use crate::heuristic::selector::precedence_route::PrecedenceRouteGraph;
#[cfg(test)]
use crate::heuristic::selector::precedence_route::PrecedenceRouteHooks;

use super::coordinates::CriticalBlock;

#[derive(Default)]
pub(crate) struct CriticalAnalysis {
    pub(crate) blocks: Vec<CriticalBlock>,
    pub(crate) priority: Option<(usize, usize)>,
    pub(crate) route_graph: PrecedenceRouteGraph,
}

#[cfg(test)]
/// Builds immutable critical blocks once at cursor opening.
#[allow(clippy::too_many_arguments)]
pub(crate) fn critical_analysis<S, V, D, ES>(
    score_director: &D,
    entity_selector: &ES,
    element_count: fn(&S) -> usize,
    index_to_element: fn(&S, usize) -> V,
    node_duration: fn(&S, V) -> usize,
    list_len: fn(&S, usize) -> usize,
    route_hooks: PrecedenceRouteHooks<S, V>,
    guided: bool,
) -> CriticalAnalysis
where
    S: PlanningSolution,
    V: Clone + PartialEq + Send + Sync + Debug + 'static,
    D: Director<S>,
    ES: EntitySelector<S>,
{
    let solution = score_director.working_solution();
    let node_count = element_count(solution);
    if node_count == 0 {
        return CriticalAnalysis::default();
    }
    let elements = (0..node_count)
        .map(|index| index_to_element(solution, index))
        .collect::<Vec<_>>();
    let durations = elements
        .iter()
        .map(|element| usize_to_i64(node_duration(solution, element.clone())))
        .collect::<Vec<_>>();
    let route_graph = route_hooks.build_graph_with_elements(solution, &elements);
    let selected = collect_selected_entities(entity_selector, score_director, list_len);
    critical_analysis_from_graph(&durations, &selected.entities, route_graph, guided)
}

pub(crate) fn critical_analysis_from_graph(
    durations: &[i64],
    selected_entities: &[usize],
    route_graph: PrecedenceRouteGraph,
    guided: bool,
) -> CriticalAnalysis {
    let Some(summary) = graph_summary(
        durations,
        route_graph.successors(),
        route_graph.predecessors(),
        guided,
    ) else {
        return CriticalAnalysis {
            blocks: Vec::new(),
            priority: None,
            route_graph,
        };
    };

    let mut blocks = Vec::new();
    for &entity in selected_entities {
        let Some(nodes) = route_graph.route(entity) else {
            continue;
        };
        let mut position = 0;
        while position < nodes.len() {
            let starts_arc = position + 1 < nodes.len()
                && is_critical_arc(
                    nodes[position],
                    nodes[position + 1],
                    durations,
                    route_graph.successors(),
                    &summary,
                );
            if !starts_arc {
                if is_critical_node(nodes[position], &summary) {
                    blocks.push(CriticalBlock::new(entity, position, position, nodes.len()));
                }
                position += 1;
                continue;
            }

            let start = position;
            position += 1;
            while position + 1 < nodes.len()
                && is_critical_arc(
                    nodes[position],
                    nodes[position + 1],
                    durations,
                    route_graph.successors(),
                    &summary,
                )
            {
                position += 1;
            }
            blocks.push(CriticalBlock::new(entity, start, position, nodes.len()));
            position += 1;
        }
    }
    #[cfg(test)]
    let guided = guided && !FREEZE_PRIORITY.get();
    let priority = if guided {
        best_critical_change(&blocks, &route_graph, durations, &summary)
    } else {
        None
    };
    CriticalAnalysis {
        priority,
        blocks,
        route_graph,
    }
}

struct GraphSummary {
    makespan: i64,
    earliest: Vec<i64>,
    latest: Vec<i64>,
    shared: Vec<usize>,
}

fn graph_summary(
    durations: &[i64],
    successors: &[Vec<usize>],
    predecessors: &[Vec<usize>],
    guided: bool,
) -> Option<GraphSummary> {
    let node_count = durations.len();
    let mut indegree = predecessors.iter().map(Vec::len).collect::<Vec<_>>();
    let mut earliest = vec![0_i64; node_count];
    let mut ready = VecDeque::new();
    for (node, &degree) in indegree.iter().enumerate() {
        if degree == 0 {
            ready.push_back(node);
        }
    }

    let mut topological = Vec::with_capacity(node_count);
    while let Some(node) = ready.pop_front() {
        topological.push(node);
        let finish = earliest[node].saturating_add(durations[node]);
        for &successor in &successors[node] {
            earliest[successor] = earliest[successor].max(finish);
            indegree[successor] -= 1;
            if indegree[successor] == 0 {
                ready.push_back(successor);
            }
        }
    }
    if topological.len() != node_count {
        return None;
    }

    let makespan = topological
        .iter()
        .map(|&node| earliest[node].saturating_add(durations[node]))
        .max()
        .unwrap_or(0);
    let mut latest = vec![i64::MAX; node_count];
    for &node in topological.iter().rev() {
        latest[node] = if successors[node].is_empty() {
            makespan.saturating_sub(durations[node])
        } else {
            successors[node]
                .iter()
                .map(|&successor| latest[successor].saturating_sub(durations[node]))
                .min()
                .unwrap_or_else(|| makespan.saturating_sub(durations[node]))
        };
    }
    // Reuse the exhausted indegrees as ranks. In topological order, a
    // critical node is avoidable iff a tight edge crosses over its rank.
    // Include virtual edges from the start and to the finish, even for
    // zero-duration tasks. Once visited, no later edge needs this rank.
    let mut shared = Vec::new();
    if guided {
        shared = indegree;
        let mut reach = 0;
        for (rank, &node) in topological.iter().enumerate() {
            shared[node] = rank;
            if earliest[node] == 0 && latest[node] == 0 {
                reach = rank;
            }
        }
        for (rank, &node) in topological.iter().enumerate() {
            if earliest[node] != latest[node] {
                shared[node] = 0;
                continue;
            }
            shared[node] = usize::from(rank == reach);
            let end = earliest[node].saturating_add(durations[node]);
            if end == makespan {
                reach = node_count;
            }
            for &next in &successors[node] {
                if earliest[next] == end && latest[next] == end {
                    reach = reach.max(shared[next]);
                }
            }
        }
    }
    Some(GraphSummary {
        shared,
        earliest,
        latest,
        makespan,
    })
}

fn is_critical_arc(
    from: usize,
    to: usize,
    durations: &[i64],
    successors: &[Vec<usize>],
    summary: &GraphSummary,
) -> bool {
    successors[from].contains(&to)
        && summary.earliest[from] == summary.latest[from]
        && summary.earliest[to] == summary.latest[to]
        && summary.earliest[from].saturating_add(durations[from]) == summary.earliest[to]
}

fn is_critical_node(node: usize, summary: &GraphSummary) -> bool {
    summary.earliest[node] == summary.latest[node]
}

#[cfg(test)]
fn usize_to_i64(value: usize) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}
/// Estimate changed paths using existing heads and tails. Unrelated tied paths can keep the
/// global maximum unchanged. This orders trials, never certifies a score.
fn best_critical_change(
    blocks: &[CriticalBlock],
    graph: &PrecedenceRouteGraph,
    durations: &[i64],
    timing: &GraphSummary,
) -> Option<(usize, usize)> {
    let finish = |n: usize| timing.earliest[n].saturating_add(durations[n]);
    let tail = |n: usize| timing.makespan.saturating_sub(timing.latest[n]);
    // A gain confined to one branch cannot shorten a tied sibling.
    // Keep that trial first only if there is no promising shared change.
    let mut best = (true, timing.makespan);
    let mut choice = None;
    for (index, block) in blocks.iter().enumerate() {
        let Some(route) = graph.route(block.entity) else {
            continue;
        };
        for pos in block.start..block.end {
            let (a, b) = (route[pos], route[pos + 1]);
            // b inherits the machine predecessor, a inherits the successor.
            let ready = graph
                .fixed_predecessors(b)
                .iter()
                .copied()
                .chain(pos.checked_sub(1).map(|p| route[p]))
                .map(finish)
                .max()
                .unwrap_or(0);
            let end_b = ready.saturating_add(durations[b]);
            let end_a = end_b.max(timing.earliest[a]).saturating_add(durations[a]);
            let after_a = graph
                .fixed_successors(a)
                .iter()
                .chain(route.get(pos + 2))
                .copied()
                .map(tail)
                .max()
                .unwrap_or(0);
            let after_b = graph
                .fixed_successors(b)
                .iter()
                .copied()
                .map(tail)
                .max()
                .unwrap_or(0);
            let estimate = end_b
                .saturating_add(after_b)
                .max(end_a.saturating_add(after_a));
            let rank = (timing.shared[b] == 0, estimate);
            if estimate < timing.makespan && rank < best {
                best = rank;
                choice = Some((index, pos - block.start));
            }
        }
        if block.end < 2 || block.len() < 2 {
            continue;
        }
        // Scan the block and its preceding slack only. A previous critical
        // node starts a different run, so no prefix is scanned twice.
        let last = route[block.end];
        let fixed_ready = graph
            .fixed_predecessors(last)
            .iter()
            .copied()
            .map(finish)
            .max()
            .unwrap_or(0);
        let branch = |n: usize| {
            graph
                .fixed_successors(n)
                .iter()
                .copied()
                .map(tail)
                .max()
                .unwrap_or(0)
        };
        let last_tail = branch(last);
        let penultimate = route[block.end - 1];
        let successor = route.get(block.end + 1).copied().map(tail).unwrap_or(0);
        let exit = successor.max(branch(penultimate));
        let mut suffix = finish(penultimate).saturating_add(exit);
        let mut span = durations[penultimate].saturating_add(exit);
        for pos in (0..block.end - 1).rev() {
            let n = route[pos];
            if pos < block.start && is_critical_node(n, timing) {
                break;
            }
            // Fixed releases impose a floor on the suffix finish. The
            // incoming machine edge only matters if it exceeds that floor.
            let exit = span.max(branch(n));
            suffix = suffix.max(finish(n).saturating_add(exit));
            span = durations[n].saturating_add(exit);
            let machine_ready = pos.checked_sub(1).map(|p| finish(route[p])).unwrap_or(0);
            let end = fixed_ready
                .max(machine_ready)
                .saturating_add(durations[last]);
            let estimate = suffix.max(end.saturating_add(last_tail.max(span)));
            let rank = (timing.shared[last] == 0, estimate);
            if estimate < timing.makespan && rank < best {
                best = rank;
                choice = Some((index, block.endpoint_shift_index(pos)));
            }
            // Earlier insertions cannot advance the endpoint further.
            if machine_ready <= fixed_ready {
                break;
            }
        }
    }
    choice
}
#[cfg(test)]
thread_local! {
    pub(crate) static FREEZE_PRIORITY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}
