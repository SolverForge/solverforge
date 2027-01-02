//! Compare the two finalists without mutating the opening graph.

use super::super::coordinates::non_adjacent_change;
use super::{check, CriticalBlock, GraphSummary, Observe, PrecedenceRouteGraph};
use smallvec::SmallVec;

type Pick = (usize, usize);

pub(super) fn choose(
    blocks: &[CriticalBlock],
    graph: &PrecedenceRouteGraph,
    durations: &[i64],
    timing: GraphSummary<'_>,
    incumbent: Pick,
    challenger: Pick,
    work: &mut impl Observe,
) -> Option<Pick> {
    // The local estimates omit paths entering after a front shift or leaving
    // before a rear shift. Reuse the spent analysis buffers for exact spans.
    let mut pending = timing.shared;
    let mut earliest = timing.latest;
    let mut ready = timing.topological;
    let mut span = |(index, offset): Pick| {
        let block = blocks[index];
        let route = graph.route(block.entity)?;
        let adjacent = block.adjacent_change_move_count();
        let (source, dest) = if offset < adjacent {
            (block.start + offset, block.start + offset + 2)
        } else {
            non_adjacent_change(block, offset - adjacent)
        };
        // Exchange two contiguous pieces. Only the three joins change.
        let (lo, mid, hi) = if source < dest {
            (source, source + 1, dest)
        } else {
            (dest, source, source + 1)
        };
        let mut removed = SmallVec::<[(usize, usize); 3]>::new();
        let mut added = SmallVec::<[(usize, usize); 3]>::new();
        for (old, new) in [(lo, mid), (mid, hi), (hi, lo)] {
            let Some(prev) = old.checked_sub(1) else {
                continue;
            };
            let node = route[prev];
            if let Some(&to) = route.get(old) {
                let mut fixed = false;
                for &next in graph.fixed_successors(node) {
                    check(work)?;
                    if next == to {
                        fixed = true;
                        break;
                    }
                }
                if !fixed {
                    // An unresolved route slot breaks the graph edge even
                    // though the resolved nodes are stored consecutively.
                    for &next in &graph.successors()[node] {
                        check(work)?;
                        if next == to {
                            removed.push((node, to));
                            break;
                        }
                    }
                }
            }
            // Count an added join parallel to a fixed edge on both passes.
            if let Some(&to) = route.get(new) {
                added.push((node, to));
            }
        }
        ready.clear();
        for (node, incoming) in graph.predecessors().iter().enumerate() {
            check(work)?;
            earliest[node] = 0;
            pending[node] = incoming.len() + added.iter().filter(|e| e.1 == node).count()
                - removed.iter().filter(|e| e.1 == node).count();
            if pending[node] == 0 {
                ready.push(node);
            }
        }
        let mut result = 0;
        let mut head = 0;
        while let Some(&node) = ready.get(head) {
            check(work)?;
            head += 1;
            let finish = earliest[node].saturating_add(durations[node]);
            result = result.max(finish);
            let extra = added
                .iter()
                .filter_map(|&(from, to)| (from == node).then_some(to));
            for next in graph.successors()[node].iter().copied().chain(extra) {
                check(work)?;
                if removed.contains(&(node, next)) {
                    continue;
                }
                earliest[next] = earliest[next].max(finish);
                pending[next] -= 1;
                if pending[next] == 0 {
                    ready.push(next);
                }
            }
        }
        Some(if head == durations.len() {
            result
        } else {
            i64::MAX
        })
    };
    Some(if span(challenger)? < span(incumbent)? {
        challenger
    } else {
        incumbent
    })
}
