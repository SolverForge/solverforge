//! Keep the director's forward labels borrowed only during analysis.

use super::{check, Observe, PrecedenceTiming};
use std::borrow::Cow;

#[cfg(test)]
thread_local! {
    pub(super) static COUNTS: std::cell::Cell<(usize, usize)> = const { std::cell::Cell::new((0,0)) };
}

// A descriptor identifies the owners, not the objective. Compare every directed
// row, including machine edges. Incremental edits can reorder a scorer row.
fn matches_graph(
    timing: &PrecedenceTiming<'_>,
    durations: &[i64],
    successors: &[Vec<usize>],
    marks: &mut Vec<usize>,
    work: &mut impl Observe,
) -> Option<bool> {
    let n = durations.len();
    if timing.durations.len() != n || timing.earliest.len() != n || timing.successors.len() != n {
        return Some(false);
    }
    for (node, row) in successors.iter().enumerate() {
        check(work)?;
        let scored = &timing.successors[node];
        if timing.durations[node] != durations[node] || scored.len() != row.len() {
            return Some(false);
        }
        for (i, &to) in row.iter().enumerate() {
            check(work)?;
            if scored[i] == to {
                continue;
            }
            // Borrow the unused topological queue for unordered suffixes.
            // Consume each mark once so duplicate targets cannot hide a gap.
            while marks.len() < n {
                check(work)?;
                marks.push(0);
            }
            for &target in &row[i..] {
                check(work)?;
                marks[target] = 1;
            }
            for &target in &scored[i..] {
                check(work)?;
                if marks.get(target) != Some(&1) {
                    return Some(false);
                }
                marks[target] = 0;
            }
            break;
        }
    }
    Some(true)
}

pub(super) struct GraphSummary<'a> {
    pub(super) makespan: i64,
    pub(super) earliest: Cow<'a, [i64]>,
    pub(super) latest: Vec<i64>,
    pub(super) shared: Vec<usize>,
    pub(super) topological: Vec<usize>,
}

pub(super) fn graph_summary<'a>(
    durations: &[i64],
    successors: &[Vec<usize>],
    predecessors: &[Vec<usize>],
    guided: bool,
    timing: Option<PrecedenceTiming<'a>>,
    work: &mut impl Observe,
) -> Option<Option<GraphSummary<'a>>> {
    let node_count = durations.len();
    let mut indegree = Vec::with_capacity(node_count);
    let mut topological = Vec::with_capacity(node_count);
    let (mut earliest, mut makespan) = match timing {
        Some(labels) if matches_graph(&labels, durations, successors, &mut topological, work)? => {
            (Cow::Borrowed(labels.earliest), labels.makespan)
        }
        _ => (Cow::Owned(vec![0_i64; node_count]), 0),
    };
    topological.clear();
    for (node, incoming) in predecessors.iter().enumerate() {
        check(work)?;
        indegree.push(incoming.len());
        if incoming.is_empty() {
            topological.push(node);
        }
    }
    let mut head = 0;
    while let Some(&node) = topological.get(head) {
        check(work)?;
        head += 1;
        #[cfg(test)]
        {
            let (borrowed, computed) = COUNTS.get();
            COUNTS.set(match earliest {
                Cow::Borrowed(_) => (borrowed + 1, computed),
                Cow::Owned(_) => (borrowed, computed + 1),
            });
        }
        let mut finish = 0;
        if let Cow::Owned(values) = &earliest {
            finish = values[node].saturating_add(durations[node]);
            makespan = makespan.max(finish);
        }
        for &successor in &successors[node] {
            check(work)?;
            if let Cow::Owned(values) = &mut earliest {
                values[successor] = values[successor].max(finish);
            }
            indegree[successor] -= 1;
            if indegree[successor] == 0 {
                topological.push(successor);
            }
        }
    }
    if topological.len() != node_count {
        return Some(None);
    }
    let mut latest = vec![i64::MAX; node_count];
    for &node in topological.iter().rev() {
        check(work)?;
        let mut end = makespan;
        for &next in &successors[node] {
            check(work)?;
            end = end.min(latest[next]);
        }
        latest[node] = end.saturating_sub(durations[node]);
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
            check(work)?;
            shared[node] = rank;
            if earliest[node] == 0 && latest[node] == 0 {
                reach = rank;
            }
        }
        for (rank, &node) in topological.iter().enumerate() {
            check(work)?;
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
                check(work)?;
                if earliest[next] == end && latest[next] == end {
                    reach = reach.max(shared[next]);
                }
            }
        }
    }
    Some(Some(GraphSummary {
        shared,
        topological,
        earliest,
        latest,
        makespan,
    }))
}
