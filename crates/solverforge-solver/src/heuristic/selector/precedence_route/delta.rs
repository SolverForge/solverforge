use crate::stats::choice::Observe;

/// Only joins between nonempty pieces change when intact blocks trade places.
pub(super) fn exchange_edges(
    route: &[usize],
    [a, b, c, d]: [usize; 4],
    before: &mut Vec<(usize, usize)>,
    after: &mut Vec<(usize, usize)>,
) {
    let left = &route[a..b];
    let gap = &route[b..c];
    let right = &route[c..d];
    let joins = |pieces: [&[usize]; 3], edges: &mut Vec<(usize, usize)>| {
        edges.clear();
        let mut previous = route[..a].last().copied();
        for piece in pieces {
            if let Some(&first) = piece.first() {
                if let Some(node) = previous {
                    edges.push((node, first));
                }
                previous = piece.last().copied();
            }
        }
        if let (Some(node), Some(&next)) = (previous, route.get(d)) {
            edges.push((node, next));
        }
    };
    joins([left, gap, right], before);
    joins([right, gap, left], after);
}

/// Read the proposed edges directly from the live route without staging a second route.
#[allow(clippy::too_many_arguments)]
pub(super) fn append_route_changes(
    route: &[usize],
    span: std::ops::Range<usize>,
    source: impl Fn(usize) -> usize,
    before_edges: &mut Vec<(usize, usize)>,
    after_edges: &mut Vec<(usize, usize)>,
    removed: &mut Vec<(usize, usize)>,
    added: &mut Vec<(usize, usize)>,
    work: &mut impl Observe,
) -> Option<()> {
    before_edges.clear();
    after_edges.clear();
    let mut previous = None;
    for index in span {
        check(work)?;
        let node = route[source(index)];
        if let Some(prior) = previous {
            before_edges.push((route[index - 1], route[index]));
            after_edges.push((prior, node));
        }
        previous = Some(node);
    }
    append_edge_diff(before_edges, after_edges, removed, added, work)
}

pub(super) fn append_edge_diff(
    before_edges: &[(usize, usize)],
    after_edges: &[(usize, usize)],
    removed: &mut Vec<(usize, usize)>,
    added: &mut Vec<(usize, usize)>,
    work: &mut impl Observe,
) -> Option<()> {
    for edge in before_edges.iter().copied() {
        if !contains(after_edges, edge, work)? {
            removed.push(edge);
        }
    }
    for edge in after_edges.iter().copied() {
        if !contains(before_edges, edge, work)? {
            added.push(edge);
        }
    }
    Some(())
}

/// The opening graph is immutable. Give every node left by Kahn's pass
/// the same maximal rank, so even on cyclic input no live edge goes downhill.
#[derive(Default)]
pub(super) struct CycleProbe {
    rank: Vec<usize>,
    seen: Vec<u32>,
    epoch: u32,
}

impl CycleProbe {
    pub(super) fn prepare(
        &mut self,
        predecessors: &[Vec<usize>],
        successors: &[Vec<usize>],
        degree: &mut Vec<usize>,
        ready: &mut Vec<usize>,
        work: &mut impl Observe,
    ) -> Option<()> {
        if !self.rank.is_empty() {
            return Some(());
        }
        let result = self.rank_nodes(predecessors, successors, degree, ready, work);
        if result.is_none() {
            self.rank.clear();
        }
        result
    }

    fn rank_nodes(
        &mut self,
        predecessors: &[Vec<usize>],
        successors: &[Vec<usize>],
        degree: &mut Vec<usize>,
        ready: &mut Vec<usize>,
        work: &mut impl Observe,
    ) -> Option<()> {
        self.rank.reserve(successors.len());
        self.seen.clear();
        self.seen.reserve(successors.len());
        degree.clear();
        ready.clear();
        for (node, incoming) in predecessors.iter().enumerate() {
            check(work)?;
            self.rank.push(usize::MAX);
            self.seen.push(0);
            degree.push(incoming.len());
            if incoming.is_empty() {
                ready.push(node);
            }
        }
        let mut rank = 0;
        while let Some(node) = ready.pop() {
            check(work)?;
            self.rank[node] = rank;
            rank += 1;
            for &next in &successors[node] {
                check(work)?;
                degree[next] -= 1;
                if degree[next] == 0 {
                    ready.push(next);
                }
            }
        }
        Some(())
    }

    fn advance(&mut self, work: &mut impl Observe) -> Option<()> {
        if self.epoch == u32::MAX {
            for chunk in self.seen.chunks_mut(64) {
                check(work)?;
                chunk.fill(0);
            }
            self.epoch = 0;
        }
        self.epoch += 1;
        Some(())
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn added_edges_introduce_cycle(
    fixed_successors: &[Vec<usize>],
    successors: &[Vec<usize>],
    removed: &[(usize, usize)],
    added: &[(usize, usize)],
    active_added: &mut Vec<(usize, usize)>,
    probe: &mut CycleProbe,
    stack: &mut Vec<usize>,
    work: &mut impl Observe,
) -> Option<bool> {
    let route_delta = RouteDeltaView {
        fixed_successors,
        successors,
        removed,
        added: &[],
    };
    active_added.clear();
    // A return path can descend only at a previously added edge. Beyond
    // every such source and the target it cannot come back.
    let mut ceiling = 0;
    for &(from, to) in added {
        check(work)?;
        if route_delta
            .with_added(active_added)
            .edge_active(from, to, work)?
        {
            continue;
        }
        ceiling = ceiling.max(probe.rank[from]);
        if probe.rank[to] > ceiling {
            active_added.push((from, to));
            continue;
        }
        probe.advance(work)?;
        stack.clear();
        if reaches_with_route_delta(
            to,
            from,
            route_delta.with_added(active_added),
            probe,
            ceiling,
            stack,
            work,
        )? {
            return Some(true);
        }
        active_added.push((from, to));
    }
    Some(false)
}

fn check(work: &mut impl Observe) -> Option<()> {
    (!work.stopped()).then_some(())
}

fn contains<T: PartialEq, W: Observe>(nodes: &[T], target: T, work: &mut W) -> Option<bool> {
    if !W::CAN_STOP {
        return Some(nodes.contains(&target));
    }
    for node in nodes {
        check(work)?;
        if node == &target {
            return Some(true);
        }
    }
    Some(false)
}

/// Topological cycle check over the live successor lists plus the delta:
/// indegree is recomputed into a reusable buffer; adjacency stays implicit
/// (the live lists minus removed plus added, with fixed successors pinned).
pub(super) fn route_delta_has_cycle_into(
    fixed_successors: &[Vec<usize>],
    successors: &[Vec<usize>],
    removed: &[(usize, usize)],
    added: &[(usize, usize)],
    indegree: &mut Vec<usize>,
    ready: &mut Vec<usize>,
    work: &mut impl crate::stats::choice::Observe,
) -> Option<bool> {
    let node_count = successors.len();
    indegree.clear();
    indegree.reserve(node_count);
    for _ in 0..node_count {
        if work.stopped() {
            return None;
        }
        indegree.push(0);
    }

    for (from, nodes) in successors.iter().enumerate() {
        if work.stopped() {
            return None;
        }
        for &to in nodes {
            if work.stopped() {
                return None;
            }
            if to >= node_count {
                continue;
            }
            if removed.contains(&(from, to)) && !contains(&fixed_successors[from], to, work)? {
                continue;
            }
            indegree[to] += 1;
        }
    }
    for &(from, to) in added {
        if from >= node_count || to >= node_count {
            continue;
        }
        if !contains(&successors[from], to, work)? || removed.contains(&(from, to)) {
            indegree[to] += 1;
        }
    }

    ready.clear();
    for (node, &degree) in indegree.iter().enumerate() {
        if work.stopped() {
            return None;
        }
        if degree == 0 {
            ready.push(node);
        }
    }

    let mut visited_count = 0usize;
    while let Some(node) = ready.pop() {
        if work.stopped() {
            return None;
        }
        visited_count += 1;
        for &successor in &successors[node] {
            if work.stopped() {
                return None;
            }
            if successor >= node_count {
                continue;
            }
            if removed.contains(&(node, successor))
                && !contains(&fixed_successors[node], successor, work)?
            {
                continue;
            }
            indegree[successor] -= 1;
            if indegree[successor] == 0 {
                ready.push(successor);
            }
        }
        for &(from, to) in added {
            if from == node && to < node_count {
                let live = contains(&successors[from], to, work)?
                    && (!removed.contains(&(from, to))
                        || contains(&fixed_successors[from], to, work)?);
                if !live {
                    indegree[to] -= 1;
                    if indegree[to] == 0 {
                        ready.push(to);
                    }
                }
            }
        }
    }

    Some(visited_count != node_count)
}

#[derive(Clone, Copy)]
struct RouteDeltaView<'a> {
    pub(super) fixed_successors: &'a [Vec<usize>],
    pub(super) successors: &'a [Vec<usize>],
    removed: &'a [(usize, usize)],
    added: &'a [(usize, usize)],
}

impl<'a> RouteDeltaView<'a> {
    fn with_added(self, added: &'a [(usize, usize)]) -> Self {
        Self { added, ..self }
    }

    fn edge_active(self, from: usize, to: usize, work: &mut impl Observe) -> Option<bool> {
        Some(
            contains(self.added, (from, to), work)?
                || (contains(&self.successors[from], to, work)?
                    && (!contains(self.removed, (from, to), work)?
                        || contains(&self.fixed_successors[from], to, work)?)),
        )
    }
}

fn reaches_with_route_delta(
    source: usize,
    target: usize,
    route_delta: RouteDeltaView<'_>,
    probe: &mut CycleProbe,
    ceiling: usize,
    stack: &mut Vec<usize>,
    work: &mut impl Observe,
) -> Option<bool> {
    let epoch = probe.epoch;
    let visited = &mut probe.seen;
    stack.push(source);
    while let Some(node) = stack.pop() {
        check(work)?;
        #[cfg(test)]
        if visited[node] != epoch {
            super::CYCLE_DFS_VISITS.with(|visits| visits.set(visits.get() + 1));
        }
        if node == target {
            return Some(true);
        }
        if visited[node] == epoch {
            continue;
        }
        visited[node] = epoch;
        for &successor in &route_delta.successors[node] {
            check(work)?;
            if contains(route_delta.removed, (node, successor), work)?
                && !contains(&route_delta.fixed_successors[node], successor, work)?
            {
                continue;
            }
            if probe.rank[successor] <= ceiling && visited[successor] != epoch {
                stack.push(successor);
            }
        }
        for &(from, to) in route_delta.added {
            check(work)?;
            if from == node && probe.rank[to] <= ceiling && visited[to] != epoch {
                stack.push(to);
            }
        }
    }
    Some(false)
}
