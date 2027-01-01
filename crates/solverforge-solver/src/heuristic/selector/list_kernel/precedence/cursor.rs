//! Streamed mixed move cursor for a precedence-critical neighborhood.

use solverforge_core::domain::PlanningSolution;

use crate::heuristic::r#move::list_kernel::RuinSources;

use crate::heuristic::selector::move_selector::{
    CandidateId, CandidateStore, MoveCandidateRef, MoveCursor, MoveStreamContext,
};

use super::analysis::Opening;
use super::coordinates::{
    critical_adjacent_sublist_swap, critical_permutation, critical_reverse, critical_ruin_indices,
    critical_sublist_change, critical_swap, move_introduces_route_cycle, non_adjacent_change,
    tiered_precedence_move_index, CriticalBlock,
};
use super::emission::PrecedenceEmitter;
use super::support::RuinIndex;

pub(crate) struct PrecedenceCursor<S, E>
where
    S: PlanningSolution,
    E: PrecedenceEmitter<S>,
{
    pub(crate) store: CandidateStore<S, E::Move>,
    analysis: super::CriticalAnalysis,
    context: MoveStreamContext,
    priority_checked: bool,
    block_index: usize,
    move_index: usize,
    multi_swap_index: usize,
    multi_ruin_index: usize,
    emitter: E,
    descriptor_index: usize,
}

impl<S, E> PrecedenceCursor<S, E>
where
    S: PlanningSolution,
    E: PrecedenceEmitter<S>,
{
    pub(crate) fn new(
        analysis: super::CriticalAnalysis,
        context: MoveStreamContext,
        emitter: E,
        descriptor_index: usize,
    ) -> Self {
        Self {
            store: CandidateStore::new(),
            analysis,
            context,
            priority_checked: false,
            block_index: 0,
            move_index: 0,
            multi_swap_index: 0,
            multi_ruin_index: 0,
            emitter,
            descriptor_index,
        }
    }

    fn emit_move(&self, block: CriticalBlock, move_index: usize) -> E::Move {
        let adjacent_count = block.len().saturating_sub(1);
        if move_index < adjacent_count {
            let source = block.start + move_index;
            return self.emitter.emit_change(block.entity, source, source + 2);
        }
        let change_count = block.change_move_count();
        if move_index < change_count {
            let (source, destination) = non_adjacent_change(block, move_index - adjacent_count);
            return self.emitter.emit_change(block.entity, source, destination);
        }
        let swap_count = block.swap_move_count();
        if move_index < change_count + swap_count {
            let (first, second) = critical_swap(block, move_index - change_count);
            return self.emitter.emit_swap(block.entity, first, second);
        }
        let reverse_count = block.reverse_move_count();
        if move_index < change_count + swap_count + reverse_count {
            let (start, end) = critical_reverse(block, move_index - change_count - swap_count);
            return self.emitter.emit_reverse(block.entity, start, end);
        }
        let sublist_swap_count = block.adjacent_sublist_swap_move_count();
        if move_index < change_count + swap_count + reverse_count + sublist_swap_count {
            let (first_start, first_end, second_start, second_end) = critical_adjacent_sublist_swap(
                block,
                move_index - change_count - swap_count - reverse_count,
            );
            return self.emitter.emit_sublist_swap(
                block.entity,
                first_start,
                first_end,
                second_start,
                second_end,
            );
        }
        let ruin_count = block.ruin_move_count();
        if move_index < change_count + swap_count + reverse_count + sublist_swap_count + ruin_count
        {
            let indices = critical_ruin_indices(
                block,
                move_index - change_count - swap_count - reverse_count - sublist_swap_count,
            );
            return self
                .emitter
                .emit_ruin(RuinSources::single(block.entity, indices));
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
            let source_start = block.start + source_start;
            return self.emitter.emit_sublist_change(
                block.entity,
                source_start,
                source_start + size,
                destination,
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
        self.emitter
            .emit_permute(block.entity, start, start + size, permutation)
    }

    pub(crate) fn pull(
        &mut self,
        work: &mut impl crate::stats::choice::Observe,
    ) -> Option<E::Move> {
        self.pull_with_timing(work, |_| None)
    }

    pub(crate) fn pull_with_timing<'d, W: crate::stats::choice::Observe>(
        &mut self,
        work: &mut W,
        timing: impl FnOnce(usize) -> Option<solverforge_scoring::PrecedenceTiming<'d>>,
    ) -> Option<E::Move> {
        if matches!(self.analysis.opening, Opening::Pending(_)) {
            let guided =
                self.context.adaptive_defaults && self.context.step_index().is_multiple_of(2);
            self.analysis.prepare(
                0..self.analysis.route_graph.routes().len(),
                guided,
                timing(self.descriptor_index),
                work,
            )?;
        }
        // Timing is only needed to open the analysis. Reuse the same walk
        // for cursor sizing and for a non-stopping observer.
        if W::CAN_STOP {
            self.walk(work)
        } else {
            self.walk(&mut ())
        }
    }

    fn walk(&mut self, work: &mut impl crate::stats::choice::Observe) -> Option<E::Move> {
        loop {
            if work.stopped() {
                return None;
            }
            if !self.priority_checked {
                if let Some((index, offset)) = self.analysis.priority {
                    let block = self.analysis.blocks[index];
                    let cyclic = move_introduces_route_cycle(
                        block,
                        offset,
                        &mut self.analysis.route_graph,
                        work,
                    )?;
                    if work.stopped() {
                        return None;
                    }
                    self.priority_checked = true;
                    if !cyclic {
                        return Some(self.emit_move(block, offset));
                    }
                    continue;
                }
                self.priority_checked = true;
            }
            if let Opening::Swaps(support) = &self.analysis.opening {
                if self.multi_swap_index < support.len() {
                    let move_index = crate::heuristic::selector::list_support::ordered_index(
                        self.multi_swap_index,
                        support.len(),
                        self.context,
                        0xC917_1EAF_5EED_0004 ^ self.descriptor_index as u64,
                    );
                    let swaps = support.swaps(&self.analysis.blocks, move_index);
                    let cyclic = self
                        .analysis
                        .route_graph
                        .observed_multi_swap(&swaps, work)?;
                    if work.stopped() {
                        return None;
                    }
                    self.multi_swap_index += 1;
                    if cyclic {
                        continue;
                    }
                    return Some(self.emitter.emit_multi_swap(swaps));
                }
                // Recreate builds its own trial graph. Release the exhausted
                // support rows before the first ruin can be evaluated.
                self.analysis.opening = Opening::Ruins(RuinIndex::new(&self.analysis.blocks));
            }
            if let Opening::Ruins(ruins) = &self.analysis.opening {
                if self.multi_ruin_index < ruins.len() {
                    let move_index = crate::heuristic::selector::list_support::ordered_index(
                        self.multi_ruin_index,
                        ruins.len(),
                        self.context,
                        0xC917_1EAF_5EED_0003 ^ self.descriptor_index as u64,
                    );
                    self.multi_ruin_index += 1;
                    let sources = ruins.sources(&self.analysis.blocks, move_index);
                    return Some(self.emitter.emit_ruin(sources));
                }
                self.analysis.opening = Opening::Blocks;
            }
            if self.block_index >= self.analysis.blocks.len() {
                return None;
            }
            let index = crate::heuristic::selector::list_support::ordered_index(
                self.block_index,
                self.analysis.blocks.len(),
                self.context,
                0xC917_1EAF_5EED_0001 ^ self.descriptor_index as u64,
            );
            let block = self.analysis.blocks[index];
            let move_count = block.move_count();
            if self.move_index < move_count {
                let move_index = tiered_precedence_move_index(
                    block,
                    self.move_index,
                    self.context,
                    0xC917_1EAF_5EED_0002
                        ^ self.descriptor_index as u64
                        ^ block.entity as u64
                        ^ ((block.start as u64) << 16)
                        ^ ((block.end as u64) << 32),
                );
                let skip = self.analysis.priority == Some((index, move_index))
                    || move_introduces_route_cycle(
                        block,
                        move_index,
                        &mut self.analysis.route_graph,
                        work,
                    )?;
                if work.stopped() {
                    return None;
                }
                self.move_index += 1;
                if skip {
                    continue;
                }
                return Some(self.emit_move(block, move_index));
            }
            self.block_index += 1;
            self.move_index = 0;
        }
    }
}

impl<S, E> MoveCursor<S, E::Move> for PrecedenceCursor<S, E>
where
    S: PlanningSolution,
    E: PrecedenceEmitter<S>,
{
    fn next_candidate(&mut self, solution: &S) -> Option<CandidateId> {
        let mov = self.next_owned_candidate(solution)?;
        Some(self.store.push(mov))
    }

    fn candidate(&self, id: CandidateId) -> Option<MoveCandidateRef<'_, S, E::Move>> {
        self.store.candidate(id)
    }

    fn take_candidate(&mut self, id: CandidateId) -> E::Move {
        self.store.take_candidate(id)
    }

    fn next_owned_candidate(&mut self, _solution: &S) -> Option<E::Move> {
        self.pull(&mut ())
    }

    fn next_owned_candidate_matching(
        &mut self,
        solution: &S,
        predicate: for<'a> fn(MoveCandidateRef<'a, S, E::Move>) -> bool,
    ) -> Option<E::Move> {
        loop {
            let mov = self.next_owned_candidate(solution)?;
            if predicate(MoveCandidateRef::Borrowed(&mov)) {
                return Some(mov);
            }
        }
    }

    fn release_candidate(&mut self, id: CandidateId) -> bool {
        self.store.release_candidate(id)
    }
}
