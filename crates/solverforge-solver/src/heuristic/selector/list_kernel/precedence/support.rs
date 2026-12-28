//! Cross-block support swaps and multi-ruin coordinates.

use crate::heuristic::r#move::list_kernel::RuinSources;
use smallvec::{smallvec, SmallVec};

use crate::heuristic::selector::precedence_route::PrecedenceRouteGraph;

use super::coordinates::CriticalBlock;
#[cfg(test)]
#[path = "../../tests/list_precedence/support_index.rs"]
mod tests;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct AdjacentSwap {
    entity: usize,
    position: usize,
}

impl AdjacentSwap {
    fn as_tuple(self) -> (usize, usize, usize) {
        (self.entity, self.position, self.position + 1)
    }
}

/// One row per nontrivial critical block, never one entry per candidate.
struct Row {
    block: usize,
    excluded: usize,
    end: usize,
}

pub(super) struct SupportIndex {
    rows: Vec<Row>,
    support: Vec<AdjacentSwap>,
}

impl SupportIndex {
    pub(super) fn new(blocks: &[CriticalBlock], support: Vec<AdjacentSwap>) -> Self {
        let mut rows: Vec<Row> = Vec::new();
        if !support.is_empty() {
            for (i, block) in blocks.iter().enumerate() {
                // Critical runs on an owner are disjoint. A repeated owner
                // selection can only repeat an entire run.
                if block.start == block.end
                    || rows.iter().any(|row| {
                        let seen = blocks[row.block];
                        seen.entity == block.entity && seen.start == block.start
                    })
                {
                    continue;
                }
                rows.push(Row {
                    block: i,
                    excluded: support.iter().filter(|s| s.entity == block.entity).count(),
                    end: 0,
                });
            }
        }
        let mut end = 0;
        for i in 0..rows.len() {
            let first = &rows[i];
            let per_position: usize = rows[i + 1..]
                .iter()
                .map(|second| first.width(second, blocks, support.len()))
                .sum();
            end += per_position * (blocks[first.block].len() - 1);
            rows[i].end = end;
        }
        Self { rows, support }
    }

    pub(super) fn len(&self) -> usize {
        self.rows.last().map_or(0, |row| row.end)
    }

    pub(super) fn swaps(
        &self,
        blocks: &[CriticalBlock],
        offset: usize,
    ) -> SmallVec<[(usize, usize, usize); 4]> {
        let i = self.rows.partition_point(|row| row.end <= offset);
        let first = &self.rows[i];
        let a = blocks[first.block];
        let start = if i == 0 { 0 } else { self.rows[i - 1].end };
        let stride = (first.end - start) / (a.len() - 1);
        let x = a.start + (offset - start) / stride;
        let mut rest = (offset - start) % stride;
        for second in &self.rows[i + 1..] {
            let width = first.width(second, blocks, self.support.len());
            if rest >= width {
                rest -= width;
                continue;
            }
            let b = blocks[second.block];
            let eligible = width / (b.len() - 1);
            let y = b.start + rest / eligible;
            let third = self
                .support
                .iter()
                .filter(|s| {
                    #[cfg(test)]
                    tests::VISITS.set(tests::VISITS.get() + 1);
                    s.entity != a.entity && s.entity != b.entity
                })
                .nth(rest % eligible)
                .expect("support count matches owner exclusions");
            return smallvec![(a.entity, x, x + 1), (b.entity, y, y + 1), third.as_tuple()];
        }
        unreachable!("support offset is within its indexed row")
    }
}

impl Row {
    fn width(&self, second: &Self, blocks: &[CriticalBlock], total: usize) -> usize {
        let b = blocks[second.block];
        if blocks[self.block].entity == b.entity {
            return 0;
        }
        (b.len() - 1) * (total - self.excluded - second.excluded)
    }
}

pub(super) fn support_adjacent_swaps(
    blocks: &[CriticalBlock],
    route_graph: &PrecedenceRouteGraph,
) -> Vec<AdjacentSwap> {
    let mut swaps = Vec::new();
    for block in blocks {
        let Some(route) = route_graph.route(block.entity) else {
            continue;
        };
        for &node in &route[block.start..=block.end] {
            for &successor in route_graph.fixed_successors(node) {
                push_support_adjacent_swaps(route_graph, successor, &mut swaps);
            }
            for &predecessor in route_graph.fixed_predecessors(node) {
                push_support_adjacent_swaps(route_graph, predecessor, &mut swaps);
            }
        }
    }
    swaps
}

#[cfg(test)]
pub(crate) fn filtered_multi_support_swap_count(
    blocks: &[CriticalBlock],
    route_graph: &mut PrecedenceRouteGraph,
) -> usize {
    let index = SupportIndex::new(blocks, support_adjacent_swaps(blocks, route_graph));
    (0..index.len())
        .filter(|&offset| {
            !route_graph.multi_intra_list_swaps_introduce_cycle(&index.swaps(blocks, offset))
        })
        .count()
}

pub(crate) fn multi_critical_ruin_count(blocks: &[CriticalBlock]) -> usize {
    let mut count = 0;
    for first_index in 0..blocks.len() {
        let first_count = blocks[first_index].len();
        if first_count == 0 {
            continue;
        }
        for second in &blocks[first_index + 1..] {
            count += first_count * second.len();
        }
    }
    count
}

pub(super) fn multi_critical_ruin_sources(
    blocks: &[CriticalBlock],
    mut offset: usize,
) -> RuinSources {
    for first_index in 0..blocks.len() {
        let first = blocks[first_index];
        let first_count = first.len();
        if first_count == 0 {
            continue;
        }
        for second in &blocks[first_index + 1..] {
            let second_count = second.len();
            let pair_count = first_count * second_count;
            if offset >= pair_count {
                offset -= pair_count;
                continue;
            }
            let mut sources = RuinSources::new();
            sources.push(first.entity, [first.start + offset / second_count]);
            sources.push(second.entity, [second.start + offset % second_count]);
            return sources;
        }
    }
    RuinSources::new()
}

fn push_support_adjacent_swaps(
    route_graph: &PrecedenceRouteGraph,
    node: usize,
    swaps: &mut Vec<AdjacentSwap>,
) {
    let Some((entity, position)) = route_graph.node_route_position(node) else {
        return;
    };
    let Some(route) = route_graph.route(entity) else {
        return;
    };
    if position > 0 {
        push_unique(
            &mut *swaps,
            AdjacentSwap {
                entity,
                position: position - 1,
            },
        );
    }
    if position + 1 < route.len() {
        push_unique(swaps, AdjacentSwap { entity, position });
    }
}

fn push_unique(swaps: &mut Vec<AdjacentSwap>, swap: AdjacentSwap) {
    if !swaps.contains(&swap) {
        swaps.push(swap);
    }
}
