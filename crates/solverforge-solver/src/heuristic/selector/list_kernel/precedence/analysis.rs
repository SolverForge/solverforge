//! Critical-path analysis for the canonical precedence cursor.

#[cfg(test)]
#[path = "../../tests/list_precedence/shared_paths.rs"]
mod tests;

mod contest;
mod timing;
use solverforge_scoring::PrecedenceTiming;
use timing::{graph_summary, GraphSummary};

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

use super::support::{support_adjacent_swaps, RuinIndex, SupportIndex};
use crate::stats::choice::Observe;

pub(super) enum Opening {
    Pending(Vec<i64>),
    Swaps(SupportIndex),
    Ruins(RuinIndex),
    Blocks,
}

pub(crate) struct CriticalAnalysis {
    pub(crate) blocks: Vec<CriticalBlock>,
    pub(crate) priority: Option<(usize, usize)>,
    pub(crate) route_graph: PrecedenceRouteGraph,
    pub(super) opening: Opening,
}

// Freeze model inputs at slot open. Timing starts on the first observed pull.
pub(crate) fn critical_analysis_from_graph(
    durations: Vec<i64>,
    route_graph: PrecedenceRouteGraph,
) -> CriticalAnalysis {
    CriticalAnalysis {
        blocks: Vec::new(),
        priority: None,
        route_graph,
        opening: Opening::Pending(durations),
    }
}

impl CriticalAnalysis {
    #[cfg(test)]
    pub(crate) fn take_timing_counts() -> (usize, usize) {
        timing::COUNTS.replace((0, 0))
    }

    pub(super) fn prepare(
        &mut self,
        entities: impl Iterator<Item = usize>,
        guided: bool,
        timing: Option<PrecedenceTiming<'_>>,
        work: &mut impl Observe,
    ) -> Option<()> {
        let Opening::Pending(durations) = &self.opening else {
            return Some(());
        };
        check(work)?;
        let (blocks, priority) =
            critical_blocks(durations, entities, &self.route_graph, guided, timing, work)?;
        let swaps = support_adjacent_swaps(&blocks, &self.route_graph, work)?;
        let support = SupportIndex::new(&blocks, swaps, work)?;
        // Publish all traversal state together; interruption leaves the inputs intact.
        self.blocks = blocks;
        self.priority = priority;
        self.opening = Opening::Swaps(support);
        Some(())
    }
}

#[cfg(test)]
/// Builds immutable critical blocks once at cursor opening.
#[allow(clippy::too_many_arguments)]
pub(crate) fn critical_analysis<S, V, D, ES>(
    score_director: &D,
    entity_selector: &ES,
    element_count: fn(&S) -> usize,
    index_to_element: fn(&S, usize) -> V,
    node_duration: fn(&S, &V) -> usize,
    list_len: fn(&S, usize) -> usize,
    route_hooks: PrecedenceRouteHooks<S, V>,
    guided: bool,
) -> CriticalAnalysis
where
    S: PlanningSolution,
    V: PartialEq,
    D: Director<S>,
    ES: EntitySelector<S>,
{
    let solution = score_director.working_solution();
    let node_count = element_count(solution);
    if node_count == 0 {
        return critical_analysis_from_graph(Vec::new(), PrecedenceRouteGraph::default());
    }
    let elements = (0..node_count)
        .map(|index| index_to_element(solution, index))
        .collect::<Vec<_>>();
    let durations = elements
        .iter()
        .map(|element| usize_to_i64(node_duration(solution, element)))
        .collect::<Vec<_>>();
    let route_graph = route_hooks.build_graph_with_elements(solution, &elements);
    let selected = collect_selected_entities(entity_selector, score_director, list_len);
    let mut analysis = critical_analysis_from_graph(durations, route_graph);
    analysis
        .prepare(selected.entities.into_iter(), guided, None, &mut ())
        .unwrap();
    analysis
}

type BlockOrder = (Vec<CriticalBlock>, Option<(usize, usize)>);
fn critical_blocks(
    durations: &[i64],
    selected_entities: impl Iterator<Item = usize>,
    route_graph: &PrecedenceRouteGraph,
    guided: bool,
    timing: Option<PrecedenceTiming<'_>>,
    work: &mut impl Observe,
) -> Option<BlockOrder> {
    let Some(summary) = graph_summary(
        durations,
        route_graph.successors(),
        route_graph.predecessors(),
        guided,
        timing,
        work,
    )?
    else {
        return Some((Vec::new(), None));
    };

    let mut blocks = Vec::new();
    for entity in selected_entities {
        check(work)?;
        let Some(nodes) = route_graph.route(entity) else {
            continue;
        };
        let mut position = 0;
        while position < nodes.len() {
            check(work)?;
            let starts_arc = position + 1 < nodes.len()
                && is_critical_arc(
                    nodes[position],
                    nodes[position + 1],
                    durations,
                    route_graph.successors(),
                    &summary,
                    work,
                )?;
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
                    work,
                )?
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
        best_critical_change(&blocks, route_graph, durations, summary, work)?
    } else {
        None
    };
    Some((blocks, priority))
}

pub(super) fn check(work: &mut impl Observe) -> Option<()> {
    (!work.stopped()).then_some(())
}

fn is_critical_arc(
    from: usize,
    to: usize,
    durations: &[i64],
    successors: &[Vec<usize>],
    summary: &GraphSummary<'_>,
    work: &mut impl Observe,
) -> Option<bool> {
    check(work)?;
    if !is_critical_node(from, summary)
        || !is_critical_node(to, summary)
        || summary.earliest[from].saturating_add(durations[from]) != summary.earliest[to]
    {
        return Some(false);
    }
    for &next in &successors[from] {
        check(work)?;
        if next == to {
            return Some(true);
        }
    }
    Some(false)
}

fn is_critical_node(node: usize, summary: &GraphSummary<'_>) -> bool {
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
    timing: GraphSummary<'_>,
    work: &mut impl Observe,
) -> Option<Option<(usize, usize)>> {
    fn maximum(
        neighbors: &[usize],
        value: impl Fn(usize) -> i64,
        work: &mut impl Observe,
    ) -> Option<i64> {
        neighbors.iter().try_fold(0, |best, &node| {
            check(work)?;
            Some(best.max(value(node)))
        })
    }
    let finish = |n: usize| timing.earliest[n].saturating_add(durations[n]);
    let tail = |n: usize| timing.makespan.saturating_sub(timing.latest[n]);
    // A gain confined to one branch cannot shorten a tied sibling.
    // Keep that trial first only if there is no promising shared change.
    let mut best = (true, timing.makespan);
    let mut choice = None;
    let mut interior_rank = best;
    let mut interior = None;
    for (index, block) in blocks.iter().enumerate() {
        check(work)?;
        let Some(route) = graph.route(block.entity) else {
            continue;
        };
        let first = route[block.start];
        let mut first_tail = 0;
        let mut prefix_end = 0;
        let mut prefix_bound = 0;
        let before = block
            .start
            .checked_sub(1)
            .map(|p| finish(route[p]))
            .unwrap_or(0);
        // Longest path leaving the block early through a task before b.
        let mut branches = 0;
        for pos in block.start..block.end {
            check(work)?;
            let (a, b) = (route[pos], route[pos + 1]);
            // b inherits the machine predecessor, a inherits the successor.
            let release = maximum(graph.fixed_predecessors(b), finish, work)?;
            let ready = release.max(pos.checked_sub(1).map(|p| finish(route[p])).unwrap_or(0));
            let end_b = ready.saturating_add(durations[b]);
            let end_a = end_b.max(timing.earliest[a]).saturating_add(durations[a]);
            let successor = route.get(pos + 2).copied().map(tail).unwrap_or(0);
            let fixed_tail = maximum(graph.fixed_successors(a), tail, work)?;
            let after_a = fixed_tail.max(successor);
            let after_b = maximum(graph.fixed_successors(b), tail, work)?;
            let estimate = end_b
                .saturating_add(after_b)
                .max(end_a.saturating_add(after_a));
            let rank = (timing.shared[b] == 0, estimate);
            if estimate < timing.makespan && rank < best {
                best = rank;
                choice = Some((index, pos - block.start));
            }

            // Shift the first task past the growing prefix. Each crossed
            // task can feed a separate tied tail, even before the block ends.
            if pos == block.start {
                first_tail = fixed_tail;
                prefix_end = end_b;
                prefix_bound = end_b.saturating_add(after_b);
                branches = finish(a)
                    .saturating_add(fixed_tail)
                    .max(finish(b).saturating_add(after_b));
                continue;
            }
            // Move interior task b to the front. The crossed tasks have no
            // gaps, so all of them slip by the same delay. Idle time before
            // the block can absorb some or all of it.
            if pos + 1 < block.end {
                let end = release.max(before).saturating_add(durations[b]);
                let delay = end.saturating_sub(timing.earliest[first]).max(0);
                let through = branches.max(finish(a).saturating_add(successor));
                let estimate = end
                    .saturating_add(after_b)
                    .max(through.saturating_add(delay));
                let rank = (timing.shared[b] == 0, estimate);
                if estimate < timing.makespan && rank < interior_rank {
                    interior_rank = rank;
                    interior = Some((index, block.interior_shift_index(pos + 1, block.start)));
                }
            }
            branches = branches.max(finish(b).saturating_add(after_b));
            prefix_end = prefix_end.max(release).saturating_add(durations[b]);
            prefix_bound = prefix_bound.max(prefix_end.saturating_add(after_b));
            let end_first = prefix_end
                .max(timing.earliest[first])
                .saturating_add(durations[first]);
            let estimate = prefix_bound.max(end_first.saturating_add(first_tail.max(successor)));
            let rank = (timing.shared[route[block.start + 1]] == 0, estimate);
            if estimate < timing.makespan && rank < best {
                best = rank;
                choice = Some((index, block.first_shift_index(pos + 2)));
            }
        }
        // A late first task can delay the next task even after leaving the
        // block. Crossing it helps only while its tail exceeds the first
        // task's fixed tail; a fixed path between them always ends the scan.
        // Stop at critical nodes so each slack run is visited once.
        if block.len() >= 2 {
            let branch_only = timing.shared[route[block.start + 1]] == 0;
            for pos in block.end + 1..route.len() {
                check(work)?;
                let n = route[pos];
                if is_critical_node(n, &timing) || tail(n) <= first_tail {
                    break;
                }
                let release = maximum(graph.fixed_predecessors(n), finish, work)?;
                let after = maximum(graph.fixed_successors(n), tail, work)?;
                prefix_end = prefix_end.max(release).saturating_add(durations[n]);
                prefix_bound = prefix_bound.max(prefix_end.saturating_add(after));
                let end_first = prefix_end
                    .max(timing.earliest[first])
                    .saturating_add(durations[first]);
                let successor = route.get(pos + 1).copied().map(tail).unwrap_or(0);
                let estimate =
                    prefix_bound.max(end_first.saturating_add(first_tail.max(successor)));
                let rank = (branch_only, estimate);
                if estimate < timing.makespan && rank < best {
                    best = rank;
                    choice = Some((index, block.first_shift_index(pos + 1)));
                }
            }
        }
        if block.end < 2 || block.len() < 2 {
            continue;
        }
        // Scan the block and its preceding slack only. A previous critical
        // node starts a different run, so no prefix is scanned twice.
        let last = route[block.end];
        let fixed_ready = maximum(graph.fixed_predecessors(last), finish, work)?;
        let mut branch = |n| {
            check(work)?;
            maximum(graph.fixed_successors(n), tail, work)
        };
        let last_tail = branch(last)?;
        let penultimate = route[block.end - 1];
        let successor = route.get(block.end + 1).copied().map(tail).unwrap_or(0);
        let exit = successor.max(branch(penultimate)?);
        let mut suffix = finish(penultimate).saturating_add(exit);
        let mut span = durations[penultimate].saturating_add(exit);
        for pos in (0..block.end - 1).rev() {
            let n = route[pos];
            if pos < block.start && is_critical_node(n, &timing) {
                break;
            }
            // Fixed releases impose a floor on the suffix finish. The
            // incoming machine edge only matters if it exceeds that floor.
            let exit = span.max(branch(n)?);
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
        // Move an interior task to the end, the mirror of moving one to the
        // front. It helps only if the machine is less urgent after the block
        // than the fixed tail which keeps the last task critical.
        let after = timing.makespan.saturating_sub(finish(last));
        if block.len() < 4 || successor >= after {
            continue;
        }
        let mut entries = fixed_ready.saturating_add(tail(last));
        let mut release = maximum(graph.fixed_predecessors(penultimate), finish, work)?;
        for pos in (block.start + 1..block.end - 1).rev() {
            check(work)?;
            let (n, next) = (route[pos], route[pos + 1]);
            entries = entries.max(release.saturating_add(tail(next)));
            // A tied path enters after every remaining source.
            if entries >= timing.makespan {
                break;
            }
            release = maximum(graph.fixed_predecessors(n), finish, work)?;
            let moved = maximum(graph.fixed_successors(n), tail, work)?
                .max(successor)
                .saturating_add(durations[n]);
            let delay = moved.saturating_sub(after).max(0);
            let through = entries.max(finish(route[pos - 1]).saturating_add(tail(next)));
            let estimate = release
                .saturating_add(moved)
                .max(through.saturating_add(delay));
            let rank = (timing.shared[n] == 0, estimate);
            if estimate < timing.makespan && rank < interior_rank {
                interior_rank = rank;
                interior = Some((index, block.interior_shift_index(pos, block.end + 1)));
            }
        }
    }
    // Only a proposed displacement needs a comparison. Never reschedule
    // per source: at most two linear passes for the entire opening.
    if let Some(challenger) = interior.filter(|_| interior_rank < best) {
        let Some(incumbent) = choice else {
            return Some(interior);
        };
        return contest::choose(
            blocks, graph, durations, timing, incumbent, challenger, work,
        )
        .map(Some);
    }
    Some(choice)
}
#[cfg(test)]
thread_local! {
    pub(crate) static FREEZE_PRIORITY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}
