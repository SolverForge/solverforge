//! Critical-block coordinate arithmetic and route-cycle filtering.

use smallvec::SmallVec;

#[cfg(test)]
#[path = "../../tests/list_precedence/coordinate_index.rs"]
mod tests;

use crate::heuristic::r#move::MAX_LIST_PERMUTE_WINDOW_SIZE;
use crate::heuristic::selector::list_support::ordered_index;
use crate::heuristic::selector::move_selector::MoveStreamContext;
use crate::heuristic::selector::precedence_route::PrecedenceRouteGraph;

pub(super) const CRITICAL_PERMUTE_MAX_WINDOW_SIZE: usize = 5;
pub(super) const CRITICAL_RUIN_MAX_SIZE: usize = 5;
pub(super) const CRITICAL_SUBLIST_MAX_SIZE: usize = 3;

#[derive(Clone, Copy, Debug)]
pub(crate) struct CriticalBlock {
    pub(super) entity: usize,
    pub(super) start: usize,
    pub(super) end: usize,
    pub(super) route_len: usize,
}

impl CriticalBlock {
    pub(super) fn first_shift_index(self, destination: usize) -> usize {
        debug_assert!(
            self.len() >= 2 && destination >= self.start + 3 && destination <= self.route_len
        );
        self.adjacent_change_move_count() + (destination - 3)
    }

    pub(super) fn endpoint_shift_index(self, destination: usize) -> usize {
        debug_assert!(self.len() >= 2 && destination < self.end - 1);
        // Adjacent tier, then first boundary (three destinations excluded).
        self.adjacent_change_move_count() + (self.route_len - 2) + destination
    }

    /// Moves an interior task to the slot before or after the block.
    pub(super) fn interior_shift_index(self, source: usize, destination: usize) -> usize {
        debug_assert!(
            (destination == self.start && source >= self.start + 2 && source < self.end)
                || (destination == self.end + 1 && source > self.start && source + 2 <= self.end)
        );
        let column = if destination < source {
            destination
        } else {
            destination - 3
        };
        self.adjacent_change_move_count()
            + self.boundary_change_move_count()
            + (source - self.start - 1) * (self.route_len - 2)
            + column
    }

    pub(super) const fn new(entity: usize, start: usize, end: usize, route_len: usize) -> Self {
        Self {
            entity,
            start,
            end,
            route_len,
        }
    }

    pub(super) fn len(self) -> usize {
        self.end - self.start + 1
    }

    pub(super) fn change_move_count(self) -> usize {
        self.len() * self.route_len.saturating_sub(1)
    }

    pub(super) fn adjacent_change_move_count(self) -> usize {
        self.len().saturating_sub(1)
    }

    fn boundary_change_move_count(self) -> usize {
        if self.len() == 1 {
            self.route_len - 1
        } else {
            (self.route_len - 2) + (self.route_len - 1)
        }
    }

    pub(super) fn permute_move_count(self) -> usize {
        count_permute_moves_for_len(self.len(), CRITICAL_PERMUTE_MAX_WINDOW_SIZE)
    }

    pub(super) fn swap_move_count(self) -> usize {
        self.len().saturating_mul(self.len().saturating_sub(1)) / 2
    }

    pub(super) fn reverse_move_count(self) -> usize {
        self.len().saturating_mul(self.len().saturating_sub(1)) / 2
    }

    pub(super) fn adjacent_sublist_swap_move_count(self) -> usize {
        count_adjacent_sublist_swap_moves_for_len(self.len(), CRITICAL_SUBLIST_MAX_SIZE)
    }

    pub(super) fn ruin_move_count(self) -> usize {
        if self.len() < 2 {
            0
        } else {
            self.len() - self.len().min(CRITICAL_RUIN_MAX_SIZE) + 1
        }
    }

    pub(super) fn sublist_change_move_count(self) -> usize {
        count_sublist_change_moves_for_len(self.len(), self.route_len, CRITICAL_SUBLIST_MAX_SIZE)
    }

    pub(super) fn move_count(self) -> usize {
        self.change_move_count()
            + self.swap_move_count()
            + self.reverse_move_count()
            + self.adjacent_sublist_swap_move_count()
            + self.ruin_move_count()
            + self.sublist_change_move_count()
            + self.permute_move_count()
    }
}

pub(super) fn tiered_precedence_move_index(
    block: CriticalBlock,
    offset: usize,
    context: MoveStreamContext,
    salt: u64,
) -> usize {
    let adjacent_count = block.adjacent_change_move_count();
    if offset < adjacent_count {
        return ordered_index(
            offset,
            adjacent_count,
            context,
            salt ^ 0xAD1A_CE17_0000_0001,
        );
    }
    let boundary_count = block.boundary_change_move_count();
    if offset < adjacent_count + boundary_count {
        return adjacent_count
            + ordered_index(
                offset - adjacent_count,
                boundary_count,
                context,
                salt ^ 0xAD1A_CE17_0000_0002,
            );
    }
    let remaining_count = block.move_count() - adjacent_count - boundary_count;
    adjacent_count
        + boundary_count
        + ordered_index(
            offset - adjacent_count - boundary_count,
            remaining_count,
            context,
            salt ^ 0xAD1A_CE17_0000_0003,
        )
}

pub(super) fn non_adjacent_change(block: CriticalBlock, offset: usize) -> (usize, usize) {
    // First and last rows precede the interior. Only the last row still
    // contains the rightward adjacent move (there is no next block element).
    let width = block.route_len.saturating_sub(2);
    let (source, column) = if block.len() == 1 || offset < width {
        (block.start, offset)
    } else if offset < block.boundary_change_move_count() {
        (block.end, offset - width)
    } else {
        let interior = offset - block.boundary_change_move_count();
        (block.start + 1 + interior / width, interior % width)
    };
    let skip = 2 + usize::from(source != block.end);
    (
        source,
        if column < source {
            column
        } else {
            column + skip
        },
    )
}

pub(super) fn critical_swap(block: CriticalBlock, offset: usize) -> (usize, usize) {
    // Search from the end: the last k positions contain k*(k-1)/2 pairs.
    let remaining = block.swap_move_count() - offset;
    let mut low = 2;
    let mut high = block.len();
    while low < high {
        let mid = low + (high - low) / 2;
        if mid * (mid - 1) / 2 < remaining {
            low = mid + 1;
        } else {
            high = mid;
        }
    }
    let first = block.end + 1 - low;
    (first, first + 1 + (low * (low - 1) / 2 - remaining))
}

pub(super) fn critical_reverse(block: CriticalBlock, offset: usize) -> (usize, usize) {
    let (first, last) = critical_swap(block, offset);
    (first, last + 1)
}

pub(super) fn critical_adjacent_sublist_swap(
    block: CriticalBlock,
    mut offset: usize,
) -> (usize, usize, usize, usize) {
    let max_size = CRITICAL_SUBLIST_MAX_SIZE.min(block.len());
    // Every start with space for two maximum-size blocks has the same width.
    let full = block.len().saturating_sub(2 * max_size - 1);
    let width = max_size * max_size - 1;
    let skip = (offset / width).min(full);
    offset -= skip * width;
    for start_offset in skip..block.len() {
        for first_size in 1..=max_size {
            let second_start_offset = start_offset + first_size;
            if second_start_offset >= block.len() {
                break;
            }
            for second_size in 1..=max_size {
                if first_size == 1 && second_size == 1 {
                    continue;
                }
                let second_end_offset = second_start_offset + second_size;
                if second_end_offset > block.len() {
                    continue;
                }
                if offset == 0 {
                    return (
                        block.start + start_offset,
                        block.start + second_start_offset,
                        block.start + second_start_offset,
                        block.start + second_end_offset,
                    );
                }
                offset -= 1;
            }
        }
    }
    panic!("critical block adjacent sublist-swap offset should map to a valid move")
}

pub(super) fn critical_ruin_indices(block: CriticalBlock, offset: usize) -> SmallVec<[usize; 8]> {
    let window_len = block.len().min(CRITICAL_RUIN_MAX_SIZE);
    let max_start = block.len() - window_len;
    assert!(
        offset <= max_start,
        "critical block ruin offset should map to a valid move"
    );
    (0..window_len)
        .map(|index| block.start + offset + index)
        .collect()
}

pub(super) fn critical_sublist_change(
    block_start: usize,
    block_len: usize,
    route_len: usize,
    mut offset: usize,
) -> (usize, usize, usize) {
    let max_size = CRITICAL_SUBLIST_MAX_SIZE.min(block_len).min(route_len);
    for size in 2..=max_size {
        let width = route_len - size;
        let count = (block_len - size + 1) * width;
        if offset < count {
            let start = offset / width;
            let column = offset % width;
            return (
                start,
                size,
                column + usize::from(column >= block_start + start),
            );
        }
        offset -= count;
    }
    panic!("critical sublist-change offset should map to a valid move")
}

pub(super) fn critical_permutation(
    block_len: usize,
    mut offset: usize,
) -> (
    usize,
    usize,
    SmallVec<[usize; MAX_LIST_PERMUTE_WINDOW_SIZE]>,
) {
    let max_window = CRITICAL_PERMUTE_MAX_WINDOW_SIZE
        .min(MAX_LIST_PERMUTE_WINDOW_SIZE)
        .min(block_len);
    let width: usize = (2..=max_window).map(|size| factorial(size) - 1).sum();
    let skip = (offset / width).min(block_len - max_window + 1);
    offset -= skip * width;
    for start in skip..block_len {
        let max_valid = max_window.min(block_len - start);
        for size in 2..=max_valid {
            let count = factorial(size).saturating_sub(1);
            if offset < count {
                return (start, size, nth_permutation(size, offset + 1));
            }
            offset -= count;
        }
    }
    panic!("critical permutation offset should map to a valid window")
}

#[cfg(test)]
pub(crate) fn filtered_move_count(
    block: CriticalBlock,
    route_graph: &mut PrecedenceRouteGraph,
) -> usize {
    (0..block.move_count())
        .filter(|&move_index| {
            !move_introduces_route_cycle(block, move_index, route_graph, &mut ()).unwrap()
        })
        .count()
}

// A probe starts and ends at cursor safe points. Amortize the control
// read across short edge scans without letting a long return path run free.
struct ProbeWork<'a, W> {
    work: &'a mut W,
    ticks: usize,
}

impl<W: crate::stats::choice::Observe> crate::stats::choice::Observe for ProbeWork<'_, W> {
    const CAN_STOP: bool = W::CAN_STOP;

    fn stopped(&mut self) -> bool {
        self.ticks = self.ticks.wrapping_add(1);
        self.ticks.is_multiple_of(32) && self.work.stopped()
    }
}

pub(super) fn move_introduces_route_cycle(
    block: CriticalBlock,
    move_index: usize,
    route_graph: &mut PrecedenceRouteGraph,
    work: &mut impl crate::stats::choice::Observe,
) -> Option<bool> {
    let work = &mut ProbeWork { work, ticks: 0 };
    let Some(route) = route_graph.route(block.entity) else {
        return Some(false);
    };
    if route.len() != block.route_len {
        return Some(false);
    }
    let change_count = block.change_move_count();
    if move_index < change_count {
        let (source, destination) = if move_index < block.adjacent_change_move_count() {
            (block.start + move_index, block.start + move_index + 2)
        } else {
            non_adjacent_change(block, move_index - block.adjacent_change_move_count())
        };
        return route_graph.observed_change(block.entity, source, destination, work);
    }
    let swap_count = block.swap_move_count();
    if move_index < change_count + swap_count {
        let (first, second) = critical_swap(block, move_index - change_count);
        return route_graph.observed_swap(block.entity, first, second, work);
    }
    let reverse_count = block.reverse_move_count();
    if move_index < change_count + swap_count + reverse_count {
        let (start, end) = critical_reverse(block, move_index - change_count - swap_count);
        return route_graph.observed_reverse(block.entity, start, end, work);
    }
    let sublist_swap_count = block.adjacent_sublist_swap_move_count();
    if move_index < change_count + swap_count + reverse_count + sublist_swap_count {
        let (first_start, first_end, second_start, second_end) = critical_adjacent_sublist_swap(
            block,
            move_index - change_count - swap_count - reverse_count,
        );
        return route_graph.observed_sublist_swap(
            block.entity,
            first_start,
            first_end,
            second_start,
            second_end,
            work,
        );
    }
    let ruin_count = block.ruin_move_count();
    if move_index < change_count + swap_count + reverse_count + sublist_swap_count + ruin_count {
        return Some(false);
    }
    let sublist_change_count = block.sublist_change_move_count();
    if move_index
        < change_count
            + swap_count
            + reverse_count
            + sublist_swap_count
            + ruin_count
            + sublist_change_count
    {
        let (source_start, size, destination) = critical_sublist_change(
            block.start,
            block.len(),
            block.route_len,
            move_index
                - change_count
                - swap_count
                - reverse_count
                - sublist_swap_count
                - ruin_count,
        );
        return route_graph.observed_sublist_change(
            block.entity,
            block.start + source_start,
            block.start + source_start + size,
            destination,
            work,
        );
    }
    let (start_offset, size, permutation) = critical_permutation(
        block.len(),
        move_index
            - change_count
            - swap_count
            - reverse_count
            - sublist_swap_count
            - ruin_count
            - sublist_change_count,
    );
    let start = block.start + start_offset;
    route_graph.observed_permutation(block.entity, start, start + size, &permutation, work)
}

fn count_adjacent_sublist_swap_moves_for_len(block_len: usize, max_size: usize) -> usize {
    let mut count = 0;
    for first in 1..=max_size {
        for second in 1..=max_size {
            if first + second > 2 {
                count += block_len.saturating_sub(first + second - 1);
            }
        }
    }
    count
}

fn count_permute_moves_for_len(block_len: usize, max_window: usize) -> usize {
    let max_window = max_window.min(MAX_LIST_PERMUTE_WINDOW_SIZE).min(block_len);
    (2..=max_window)
        .map(|size| (block_len - size + 1) * (factorial(size) - 1))
        .sum()
}

fn count_sublist_change_moves_for_len(
    block_len: usize,
    route_len: usize,
    max_size: usize,
) -> usize {
    if block_len < 2 || route_len < 2 {
        return 0;
    }
    let max_size = max_size.min(block_len).min(route_len);
    (2..=max_size)
        .map(|size| (block_len - size + 1) * route_len.saturating_sub(size))
        .sum()
}

fn factorial(value: usize) -> usize {
    (2..=value).product()
}

fn nth_permutation(len: usize, mut rank: usize) -> SmallVec<[usize; MAX_LIST_PERMUTE_WINDOW_SIZE]> {
    let mut remaining: SmallVec<[usize; MAX_LIST_PERMUTE_WINDOW_SIZE]> = (0..len).collect();
    let mut permutation = SmallVec::new();
    for position in 0..len {
        let suffix = len - position - 1;
        let step = factorial(suffix);
        let index = rank / step;
        rank %= step;
        permutation.push(remaining.remove(index));
    }
    permutation
}
