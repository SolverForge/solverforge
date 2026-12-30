use super::PrecedenceRouteGraph;
use crate::stats::choice::Observe;

#[cfg(test)]
/// Builds the immutable route/fixed-successor graph from one physical list
/// access protocol. Static function-pointer hooks and the compiled runtime
/// carrier both use this one graph construction path.
#[allow(clippy::too_many_arguments)]
pub(crate) fn build_precedence_route_graph<S, V>(
    solution: &S,
    elements: &[V],
    fixed_successors: impl FnMut(&S, V, &mut Vec<V>),
    entity_count: impl Fn(&S) -> usize,
    list_len: impl Fn(&S, usize) -> usize,
    list_get: impl Fn(&S, usize, usize) -> Option<V>,
) -> PrecedenceRouteGraph
where
    V: Clone + PartialEq,
{
    observed_route_graph(
        solution,
        elements,
        fixed_successors,
        entity_count(solution),
        |owner| list_len(solution, owner),
        |owner, pos| list_get(solution, owner, pos),
        &mut (),
    )
    .expect("unobserved graph construction cannot stop")
}

pub(crate) fn observed_route_graph<S, V: Clone + PartialEq>(
    solution: &S,
    elements: &[V],
    mut fixed_successors: impl FnMut(&S, V, &mut Vec<V>),
    owner_count: usize,
    list_len: impl Fn(usize) -> usize,
    list_get: impl Fn(usize, usize) -> Option<V>,
    work: &mut impl Observe,
) -> Option<PrecedenceRouteGraph> {
    build_indexed_route_graph(
        elements.len(),
        |index, out| fixed_successors(solution, elements[index].clone(), out),
        |element, work| node_index(elements, element, work),
        owner_count,
        list_len,
        list_get,
        work,
    )
}

pub(crate) fn build_indexed_route_graph<V, W: Observe>(
    node_count: usize,
    mut fixed_successors: impl FnMut(usize, &mut Vec<V>),
    resolve: impl Fn(&V, &mut W) -> Result<Option<usize>, ()>,
    owner_count: usize,
    list_len: impl Fn(usize) -> usize,
    list_get: impl Fn(usize, usize) -> Option<V>,
    work: &mut W,
) -> Option<PrecedenceRouteGraph> {
    let mut graph = PrecedenceRouteGraph {
        fixed_successors: Vec::with_capacity(node_count),
        fixed_predecessors: Vec::with_capacity(node_count),
        successors: Vec::with_capacity(node_count),
        predecessors: Vec::with_capacity(node_count),
        route_nodes: Vec::with_capacity(owner_count),
        ..PrecedenceRouteGraph::default()
    };
    for _ in 0..node_count {
        if work.stopped() {
            return None;
        }
        graph.fixed_successors.push(Vec::new());
        graph.fixed_predecessors.push(Vec::new());
        graph.successors.push(Vec::new());
        graph.predecessors.push(Vec::new());
    }
    let mut raw_successors = Vec::new();
    for from in 0..node_count {
        if work.stopped() {
            return None;
        }
        raw_successors.clear();
        fixed_successors(from, &mut raw_successors);
        for successor in &raw_successors {
            if work.stopped() {
                return None;
            }
            if let Some(to) = resolve(successor, work).ok()? {
                // Sources are processed in order, so a repeated edge from
                // this source must be the last predecessor inserted here.
                if graph.fixed_predecessors[to].last() == Some(&from) {
                    continue;
                }
                graph.push_edge(from, to);
                graph.fixed_successors[from].push(to);
                graph.fixed_predecessors[to].push(from);
            }
        }
    }
    for owner in 0..owner_count {
        if work.stopped() {
            return None;
        }
        let len = list_len(owner);
        let mut nodes = Vec::with_capacity(len);
        let mut previous: Option<usize> = None;
        for position in 0..len {
            if work.stopped() {
                return None;
            }
            let node = match list_get(owner, position) {
                Some(value) => resolve(&value, work).ok()?,
                None => None,
            };
            let Some(node) = node else {
                previous = None;
                continue;
            };
            if let Some(from) = previous {
                let mut duplicate = false;
                for &to in &graph.successors[from] {
                    if work.stopped() {
                        return None;
                    }
                    if to == node {
                        duplicate = true;
                        break;
                    }
                }
                if !duplicate {
                    graph.push_edge(from, node);
                }
            }
            nodes.push(node);
            previous = Some(node);
        }
        graph.route_nodes.push(nodes);
    }
    Some(graph)
}

pub(crate) fn node_index<V: PartialEq>(
    elements: &[V],
    needle: &V,
    work: &mut impl Observe,
) -> Result<Option<usize>, ()> {
    for (index, element) in elements.iter().enumerate() {
        if work.stopped() {
            return Err(());
        }
        if element == needle {
            return Ok(Some(index));
        }
    }
    Ok(None)
}
