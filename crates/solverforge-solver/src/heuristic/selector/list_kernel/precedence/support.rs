//! Cross-block support swaps and multi-ruin coordinates.

use crate::heuristic::r#move::list_kernel::RuinSources;
use smallvec::{smallvec, SmallVec};

use crate::heuristic::selector::precedence_route::PrecedenceRouteGraph;

use super::analysis::check;
use super::coordinates::CriticalBlock;
use crate::stats::choice::Observe;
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
    pub(super) fn new(
        blocks: &[CriticalBlock],
        support: Vec<AdjacentSwap>,
        work: &mut impl Observe,
    ) -> Option<Self> {
        let mut rows: Vec<Row> = Vec::new();
        if !support.is_empty() {
            'block: for (i, block) in blocks.iter().enumerate() {
                check(work)?;
                if block.start == block.end {
                    continue;
                }
                for row in &rows {
                    check(work)?;
                    let seen = blocks[row.block];
                    if seen.entity == block.entity && seen.start == block.start {
                        continue 'block;
                    }
                }
                let mut excluded = 0;
                for swap in &support {
                    check(work)?;
                    excluded += usize::from(swap.entity == block.entity);
                }
                rows.push(Row {
                    block: i,
                    excluded,
                    end: 0,
                });
            }
        }
        let mut end = 0;
        for i in 0..rows.len() {
            let first = &rows[i];
            check(work)?;
            let mut per_position = 0;
            for second in &rows[i + 1..] {
                check(work)?;
                per_position += first.width(second, blocks, support.len());
            }
            end += per_position * (blocks[first.block].len() - 1);
            rows[i].end = end;
        }
        Some(Self { rows, support })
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
    work: &mut impl Observe,
) -> Option<Vec<AdjacentSwap>> {
    let mut swaps = Vec::new();
    let mut has_neighbors = false;
    'scan: for block in blocks {
        check(work)?;
        if let Some(route) = route_graph.route(block.entity) {
            for &node in &route[block.start..=block.end] {
                check(work)?;
                if !route_graph.fixed_successors(node).is_empty()
                    || !route_graph.fixed_predecessors(node).is_empty()
                {
                    has_neighbors = true;
                    break 'scan;
                }
            }
        }
    }
    if !has_neighbors {
        return Some(swaps);
    }
    // Index only for this scan. Mark the left slot of each emitted swap so
    // two neighboring nodes can discover the same edge in either order.
    let mut positions = vec![None; route_graph.successors().len()];
    let mut slots = 0;
    for (entity, route) in route_graph.routes().iter().enumerate() {
        check(work)?;
        for (position, &node) in route.iter().enumerate() {
            check(work)?;
            positions[node].get_or_insert((entity, position, slots + position));
        }
        slots += route.len();
    }
    let mut seen = vec![false; slots];
    for block in blocks {
        check(work)?;
        let Some(route) = route_graph.route(block.entity) else {
            continue;
        };
        for &source in &route[block.start..=block.end] {
            check(work)?;
            for &node in route_graph
                .fixed_successors(source)
                .iter()
                .chain(route_graph.fixed_predecessors(source))
            {
                check(work)?;
                let Some((entity, position, slot)) = positions[node] else {
                    continue;
                };
                if position > 0 && !std::mem::replace(&mut seen[slot - 1], true) {
                    swaps.push(AdjacentSwap {
                        entity,
                        position: position - 1,
                    });
                }
                if position + 1 < route_graph.routes()[entity].len()
                    && !std::mem::replace(&mut seen[slot], true)
                {
                    swaps.push(AdjacentSwap { entity, position });
                }
            }
        }
    }
    Some(swaps)
}

#[cfg(test)]
pub(crate) fn filtered_multi_support_swap_count(
    blocks: &[CriticalBlock],
    route_graph: &mut PrecedenceRouteGraph,
) -> usize {
    let index = SupportIndex::new(
        blocks,
        support_adjacent_swaps(blocks, route_graph, &mut ()).unwrap(),
        &mut (),
    )
    .unwrap();
    (0..index.len())
        .filter(|&offset| {
            !route_graph.multi_intra_list_swaps_introduce_cycle(&index.swaps(blocks, offset))
        })
        .count()
}

#[cfg(test)]
pub(crate) fn multi_critical_ruin_count(blocks: &[CriticalBlock]) -> usize {
    RuinIndex::new(blocks).len()
}

struct RuinRow {
    positions_end: usize,
    pairs_end: usize,
}

/// Prefixes over blocks, built only when the cursor reaches two-block ruins.
pub(super) struct RuinIndex(Box<[RuinRow]>);

impl RuinIndex {
    pub(super) fn new(blocks: &[CriticalBlock]) -> Self {
        if blocks.len() < 2 {
            return Self(Box::default());
        }
        let total: usize = blocks.iter().map(|b| b.len()).sum();
        let (mut positions_end, mut pairs_end) = (0, 0);
        Self(
            blocks
                .iter()
                .map(|block| {
                    positions_end += block.len();
                    pairs_end += block.len() * (total - positions_end);
                    RuinRow {
                        positions_end,
                        pairs_end,
                    }
                })
                .collect(),
        )
    }

    pub(super) fn len(&self) -> usize {
        self.0.last().map_or(0, |row| row.pairs_end)
    }

    pub(super) fn sources(&self, blocks: &[CriticalBlock], offset: usize) -> RuinSources {
        let rows = &self.0;
        let i = rows.partition_point(|row| row.pairs_end <= offset);
        let first = blocks[i];
        let relative = offset - if i == 0 { 0 } else { rows[i - 1].pairs_end };
        // Each later block contributes its length times the first block's length.
        // Divide only to find that block; inside the pair the second index runs fastest.
        let base = rows[i].positions_end;
        let target = base + relative / first.len();
        let j = rows.partition_point(|row| row.positions_end <= target);
        let second = blocks[j];
        let local = relative - (rows[j - 1].positions_end - base) * first.len();
        let mut sources = RuinSources::new();
        sources.push(first.entity, [first.start + local / second.len()]);
        sources.push(second.entity, [second.start + local % second.len()]);
        sources
    }
}
