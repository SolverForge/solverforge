use crate::stats::choice::Observe;
#[cfg(test)]
use std::marker::PhantomData;

mod delta;
#[cfg(test)]
thread_local! {
    pub(crate) static CYCLE_DFS_VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}
use delta::{
    added_edges_introduce_cycle, append_edge_diff, append_route_changes, exchange_edges,
    route_delta_has_cycle_into,
};

#[cfg(test)]
pub(crate) struct PrecedenceRouteHooks<S, V> {
    fixed_successors: fn(&S, &V, &mut Vec<V>),
    entity_count: fn(&S) -> usize,
    list_len: fn(&S, usize) -> usize,
    list_get: fn(&S, usize, usize) -> Option<V>,
    _phantom: PhantomData<fn() -> (S, V)>,
}

#[cfg(test)]
impl<S, V> Clone for PrecedenceRouteHooks<S, V> {
    fn clone(&self) -> Self {
        *self
    }
}

#[cfg(test)]
impl<S, V> Copy for PrecedenceRouteHooks<S, V> {}

#[cfg(test)]
impl<S, V> PrecedenceRouteHooks<S, V> {
    pub(crate) fn new(
        fixed_successors: fn(&S, &V, &mut Vec<V>),
        entity_count: fn(&S) -> usize,
        list_len: fn(&S, usize) -> usize,
        list_get: fn(&S, usize, usize) -> Option<V>,
    ) -> Self {
        Self {
            fixed_successors,
            entity_count,
            list_len,
            list_get,
            _phantom: PhantomData,
        }
    }

    pub(crate) fn build_graph_with_elements(
        &self,
        solution: &S,
        elements: &[V],
    ) -> PrecedenceRouteGraph
    where
        V: PartialEq,
    {
        build_precedence_route_graph(
            solution,
            elements,
            |solution, element, successors| (self.fixed_successors)(solution, element, successors),
            self.entity_count,
            self.list_len,
            self.list_get,
        )
    }
}

mod build;
#[cfg(test)]
pub(crate) use build::build_precedence_route_graph;
pub(crate) use build::{build_indexed_route_graph, node_index, observed_route_graph};

/// Recreate retains element order to resolve trial neighbors against the graph.
pub(crate) type RecreateGraph<V> = Option<(Vec<V>, PrecedenceRouteGraph)>;

#[derive(Default)]
pub(crate) struct PrecedenceRouteGraph {
    fixed_successors: Vec<Vec<usize>>,
    fixed_predecessors: Vec<Vec<usize>>,
    successors: Vec<Vec<usize>>,
    predecessors: Vec<Vec<usize>>,
    route_nodes: Vec<Vec<usize>>,
    // Hypothetical route changes are staged as edge deltas.
    scratch_before_edges: Vec<(usize, usize)>,
    scratch_after_edges: Vec<(usize, usize)>,
    scratch_removed: Vec<(usize, usize)>,
    scratch_added: Vec<(usize, usize)>,
    scratch_indegree: Vec<usize>,
    scratch_ready: Vec<usize>,
    cycle_probe: delta::CycleProbe,
    scratch_active_added: Vec<(usize, usize)>,
}

impl PrecedenceRouteGraph {
    #[cfg(test)]
    pub(crate) fn probed_edges(&self) -> (usize, usize) {
        (
            self.scratch_before_edges.len(),
            self.scratch_after_edges.len(),
        )
    }

    pub(crate) fn successors(&self) -> &[Vec<usize>] {
        &self.successors
    }

    pub(crate) fn predecessors(&self) -> &[Vec<usize>] {
        &self.predecessors
    }

    pub(crate) fn route(&self, entity: usize) -> Option<&[usize]> {
        self.route_nodes.get(entity).map(Vec::as_slice)
    }

    pub(crate) fn fixed_successors(&self, node: usize) -> &[usize] {
        self.fixed_successors
            .get(node)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    pub(crate) fn fixed_predecessors(&self, node: usize) -> &[usize] {
        self.fixed_predecessors
            .get(node)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    pub(crate) fn routes(&self) -> &[Vec<usize>] {
        &self.route_nodes
    }

    #[cfg(test)]
    pub(crate) fn intra_list_change_introduces_cycle(
        &mut self,
        entity: usize,
        source: usize,
        dest: usize,
    ) -> bool {
        self.observed_change(entity, source, dest, &mut ())
            .expect("unobserved cycle check cannot stop")
    }

    pub(crate) fn observed_change(
        &mut self,
        entity: usize,
        source: usize,
        dest: usize,
        work: &mut impl Observe,
    ) -> Option<bool> {
        let insert = if dest > source { dest - 1 } else { dest };
        self.observed_sublist_change(entity, source, source + 1, insert, work)
    }

    #[cfg(test)]
    pub(crate) fn intra_list_swap_introduces_cycle(
        &mut self,
        entity: usize,
        first: usize,
        second: usize,
    ) -> bool {
        self.observed_swap(entity, first, second, &mut ())
            .expect("unobserved cycle check cannot stop")
    }

    pub(crate) fn observed_swap(
        &mut self,
        entity: usize,
        first: usize,
        second: usize,
        work: &mut impl Observe,
    ) -> Option<bool> {
        self.observed_sublist_swap(entity, first, first + 1, second, second + 1, work)
    }

    #[cfg(test)]
    pub(crate) fn intra_list_reverse_introduces_cycle(
        &mut self,
        entity: usize,
        start: usize,
        end: usize,
    ) -> bool {
        self.observed_reverse(entity, start, end, &mut ())
            .expect("unobserved cycle check cannot stop")
    }

    pub(crate) fn observed_reverse(
        &mut self,
        entity: usize,
        start: usize,
        end: usize,
        work: &mut impl Observe,
    ) -> Option<bool> {
        let Some(route) = self.route_nodes.get(entity) else {
            return Some(false);
        };
        let lo = start.saturating_sub(1);
        let hi = (end + 1).min(route.len());
        self.route_move_introduces_cycle(
            entity,
            lo..hi,
            |position| {
                if (start..end).contains(&position) {
                    end - 1 - (position - start)
                } else {
                    position
                }
            },
            work,
        )
    }

    #[cfg(test)]
    pub(crate) fn intra_sublist_change_introduces_cycle(
        &mut self,
        entity: usize,
        source_start: usize,
        source_end: usize,
        dest: usize,
    ) -> bool {
        self.observed_sublist_change(entity, source_start, source_end, dest, &mut ())
            .expect("unobserved cycle check cannot stop")
    }

    pub(crate) fn observed_sublist_change(
        &mut self,
        entity: usize,
        source_start: usize,
        source_end: usize,
        dest: usize,
        work: &mut impl Observe,
    ) -> Option<bool> {
        // Destination is measured after removal. Exchange the moved block
        // with the intervening gap, leaving the interior of both intact.
        if dest == source_start {
            return Some(false);
        }
        let (a, b, d) = if dest < source_start {
            (dest, source_start, source_end)
        } else {
            (source_start, source_end, dest + (source_end - source_start))
        };
        self.observed_sublist_swap(entity, a, b, b, d, work)
    }

    #[cfg(test)]
    pub(crate) fn intra_sublist_swap_introduces_cycle(
        &mut self,
        entity: usize,
        first_start: usize,
        first_end: usize,
        second_start: usize,
        second_end: usize,
    ) -> bool {
        self.observed_sublist_swap(
            entity,
            first_start,
            first_end,
            second_start,
            second_end,
            &mut (),
        )
        .expect("unobserved cycle check cannot stop")
    }

    pub(crate) fn observed_sublist_swap(
        &mut self,
        entity: usize,
        first_start: usize,
        first_end: usize,
        second_start: usize,
        second_end: usize,
        work: &mut impl Observe,
    ) -> Option<bool> {
        let Some(route) = self.route_nodes.get(entity) else {
            return Some(false);
        };
        let cuts = if first_start <= second_start {
            [first_start, first_end, second_start, second_end]
        } else {
            [second_start, second_end, first_start, first_end]
        };
        if cuts[1] > cuts[2] || cuts[3] > route.len() {
            return Some(false);
        }
        exchange_edges(
            route,
            cuts,
            &mut self.scratch_before_edges,
            &mut self.scratch_after_edges,
        );
        self.scratch_removed.clear();
        self.scratch_added.clear();
        append_edge_diff(
            &self.scratch_before_edges,
            &self.scratch_after_edges,
            &mut self.scratch_removed,
            &mut self.scratch_added,
            work,
        )?;
        self.delta_introduces_cycle(work)
    }

    #[cfg(test)]
    pub(crate) fn intra_list_permutation_introduces_cycle(
        &mut self,
        entity: usize,
        start: usize,
        end: usize,
        permutation: &[usize],
    ) -> bool {
        self.observed_permutation(entity, start, end, permutation, &mut ())
            .expect("unobserved cycle check cannot stop")
    }

    pub(crate) fn observed_permutation(
        &mut self,
        entity: usize,
        start: usize,
        end: usize,
        permutation: &[usize],
        work: &mut impl Observe,
    ) -> Option<bool> {
        let Some(route) = self.route_nodes.get(entity) else {
            return Some(false);
        };
        let lo = start.saturating_sub(1);
        let hi = (end + 1).min(route.len());
        debug_assert_eq!(start + permutation.len(), end);
        self.route_move_introduces_cycle(
            entity,
            lo..hi,
            |position| {
                if (start..end).contains(&position) {
                    start + permutation[position - start]
                } else {
                    position
                }
            },
            work,
        )
    }

    #[cfg(test)]
    pub(crate) fn multi_intra_list_swaps_introduce_cycle(
        &mut self,
        swaps: &[(usize, usize, usize)],
    ) -> bool {
        self.observed_multi_swap(swaps, &mut ())
            .expect("unobserved cycle check cannot stop")
    }

    pub(crate) fn observed_multi_swap(
        &mut self,
        swaps: &[(usize, usize, usize)],
        work: &mut impl Observe,
    ) -> Option<bool> {
        self.scratch_removed.clear();
        self.scratch_added.clear();
        for &(entity, first, second) in swaps {
            if work.stopped() {
                return None;
            }
            let Some(route) = self.route_nodes.get(entity) else {
                continue;
            };
            if first >= route.len() || second >= route.len() {
                continue;
            }
            if first == second {
                continue;
            }
            let a = first.min(second);
            let b = first.max(second);
            exchange_edges(
                route,
                [a, a + 1, b, b + 1],
                &mut self.scratch_before_edges,
                &mut self.scratch_after_edges,
            );
            append_edge_diff(
                &self.scratch_before_edges,
                &self.scratch_after_edges,
                &mut self.scratch_removed,
                &mut self.scratch_added,
                work,
            )?;
        }
        route_delta_has_cycle_into(
            &self.fixed_successors,
            &self.successors,
            &self.scratch_removed,
            &self.scratch_added,
            &mut self.scratch_indegree,
            &mut self.scratch_ready,
            work,
        )
    }

    pub(crate) fn insertion_introduces_cycle(
        &mut self,
        previous: Option<usize>,
        element: usize,
        next: Option<usize>,
        work: &mut impl crate::stats::choice::Observe,
    ) -> Option<bool> {
        self.scratch_removed.clear();
        self.scratch_added.clear();
        if let Some(previous) = previous {
            self.scratch_added.push((previous, element));
            if let Some(next) = next {
                self.scratch_removed.push((previous, next));
            }
        }
        if let Some(next) = next {
            self.scratch_added.push((element, next));
        }
        route_delta_has_cycle_into(
            &self.fixed_successors,
            &self.successors,
            &self.scratch_removed,
            &self.scratch_added,
            &mut self.scratch_indegree,
            &mut self.scratch_ready,
            work,
        )
    }

    fn push_edge(&mut self, from: usize, to: usize) {
        self.successors[from].push(to);
        self.predecessors[to].push(from);
    }

    fn route_move_introduces_cycle(
        &mut self,
        entity: usize,
        span: std::ops::Range<usize>,
        source: impl Fn(usize) -> usize,
        work: &mut impl Observe,
    ) -> Option<bool> {
        self.scratch_removed.clear();
        self.scratch_added.clear();
        append_route_changes(
            &self.route_nodes[entity],
            span,
            source,
            &mut self.scratch_before_edges,
            &mut self.scratch_after_edges,
            &mut self.scratch_removed,
            &mut self.scratch_added,
            work,
        )?;
        self.delta_introduces_cycle(work)
    }

    fn delta_introduces_cycle(&mut self, work: &mut impl Observe) -> Option<bool> {
        self.cycle_probe.prepare(
            &self.predecessors,
            &self.successors,
            &mut self.scratch_indegree,
            &mut self.scratch_ready,
            work,
        )?;
        added_edges_introduce_cycle(
            &self.fixed_successors,
            &self.successors,
            &self.scratch_removed,
            &self.scratch_added,
            &mut self.scratch_active_added,
            &mut self.cycle_probe,
            &mut self.scratch_ready,
            work,
        )
    }
}
