//! Streamed group change and group swap cursors.
//!
//! Each opening captures a snapshot of the assigned groups:
//! each group's member coordinates in declared order and the owners every
//! member allows. They choose coordinates only; emitters build the moves.

use std::fmt::Debug;
use std::marker::PhantomData;

use solverforge_core::domain::PlanningSolution;

use crate::heuristic::r#move::list_kernel::{
    GroupChangeCoordinates, GroupSwapCoordinates, SwapTable,
};
use crate::heuristic::selector::list_support::ordered_index;
use crate::heuristic::selector::move_selector::MoveStreamContext;
use crate::heuristic::selector::snapshots::{SnapshotTable, SnapshotWriter};
use crate::list_groups::JointPositions;
use crate::list_placement::OwnerRestriction;
use crate::stats::choice::Observe;

fn probe(work: &mut impl Observe) -> Option<()> {
    if work.stopped() {
        return None;
    }
    if let Some(cost) = work.meter() {
        cost.probes += 1;
    }
    Some(())
}

#[cfg(test)]
#[path = "group/tests.rs"]
mod tests;

const GROUP_SALT: u64 = 0x6A0F_C4A4_6E00_0001;
const DESTINATION_SALT: u64 = 0x6A0F_C4A4_6E00_0002;
const PLACEMENT_SALT: u64 = 0x6A0F_C4A4_6E00_0003;
const PARTNER_SALT: u64 = 0x6A0F_C4A4_6E00_0004;
const MIX: u64 = 0x9E37_79B9_7F4A_7C15;

/// Emits one group change for already-approved coordinates.
pub(crate) trait GroupChangeEmitter<'a, S: PlanningSolution>: Send + Sync + Debug {
    type Move;

    fn emit_group_change(
        &self,
        coordinates: GroupChangeCoordinates<'a>,
        table: Option<&Vec<GroupSnapshot>>,
    ) -> Self::Move;
}

/// Emits one group swap for already-approved coordinates.
pub(crate) trait GroupSwapEmitter<'a, S: PlanningSolution>: Send + Sync + Debug {
    type Move;

    fn emit_group_swap(
        &self,
        coordinates: GroupSwapCoordinates<'a>,
        table: Option<&SwapTable>,
    ) -> Self::Move;
}

mod placement;
mod storage;

use placement::PlacementStream;

pub(crate) use crate::heuristic::r#move::list_kernel::GroupSnapshot;
pub(crate) use storage::{GroupPools, GroupStores, GroupWriters};

/// Owner, declared member positions and permitted destinations.
type SwapSnapshot = (usize, JointPositions, OwnerRestriction);

impl GroupSnapshot {
    fn into_swap(self, work: &mut impl Observe) -> Result<Option<SwapSnapshot>, ()> {
        let Some(&(owner, _)) = self.members.first() else {
            return Ok(None);
        };
        let mut positions = JointPositions::with_capacity(self.members.len());
        for chunk in self.members.chunks(64) {
            if work.stopped() {
                return Err(());
            }
            for &(entity, position) in chunk {
                if entity != owner {
                    return Ok(None);
                }
                positions.push(position);
            }
        }
        Ok(Some((owner, positions, self.restriction)))
    }
}

/// Streams every bounded joint relocation of every assigned group.
pub(crate) struct GroupChangeCursor<'a, S, E>
where
    S: PlanningSolution,
    E: GroupChangeEmitter<'a, S>,
{
    solution: PhantomData<fn() -> S>,
    emitter: E,
    groups: SnapshotTable<'a, Vec<GroupSnapshot>>,
    entity_lens: Vec<usize>,
    context: MoveStreamContext,
    max_member_gap: Option<usize>,
    salt: u64,
    group_offset: usize,
    destination_offset: usize,
    current: Option<(usize, usize, PlacementStream)>,
}

impl<'a, S, E> GroupChangeCursor<'a, S, E>
where
    S: PlanningSolution,
    E: GroupChangeEmitter<'a, S>,
{
    pub(crate) fn new(
        emitter: E,
        groups: Vec<GroupSnapshot>,
        entity_lens: Vec<usize>,
        context: MoveStreamContext,
        max_member_gap: Option<usize>,
        descriptor_index: usize,
    ) -> Self {
        Self {
            solution: PhantomData,
            emitter,
            groups: SnapshotTable::Local(groups),
            entity_lens,
            context,
            max_member_gap,
            salt: GROUP_SALT ^ descriptor_index as u64,
            group_offset: 0,
            destination_offset: 0,
            current: None,
        }
    }

    pub(crate) fn pull(
        &mut self,
        work: &mut impl Observe,
        writers: &mut GroupWriters<'a>,
    ) -> Option<E::Move> {
        let (group, destination_entity, positions) =
            self.next_placement(work, Some(&writers.changes))?;
        let (coordinates, table) = match self.groups.publish(&mut writers.changes) {
            Ok(opening) => (
                GroupChangeCoordinates::new(opening, group, destination_entity, positions),
                None,
            ),
            Err(id) => (
                GroupChangeCoordinates::indexed(id, group, destination_entity, positions),
                Some(writers.changes.get(id)),
            ),
        };
        Some(self.emitter.emit_group_change(coordinates, table))
    }

    pub(crate) fn remaining_count(&mut self) -> usize {
        std::iter::from_fn(|| self.next_placement(&mut (), None)).count()
    }

    fn next_placement(
        &mut self,
        work: &mut impl Observe,
        writer: Option<&SnapshotWriter<'a, Vec<GroupSnapshot>>>,
    ) -> Option<(usize, usize, JointPositions)> {
        if self.entity_lens.is_empty() {
            return None;
        }
        let groups = match writer {
            Some(writer) => self.groups.table_with(writer),
            None => self.groups.table(),
        };
        loop {
            if let Some((group, destination, stream)) = &mut self.current {
                if let Some(positions) = stream.next(
                    &groups[*group],
                    *destination,
                    self.context,
                    writer.is_some(),
                    work,
                )? {
                    return Some((*group, *destination, positions));
                }
                self.current = None;
                self.destination_offset += 1;
            }
            if self.group_offset >= groups.len() {
                return None;
            }
            if self.destination_offset >= self.entity_lens.len() {
                self.group_offset += 1;
                self.destination_offset = 0;
                continue;
            }
            probe(work)?;
            let group = ordered_index(self.group_offset, groups.len(), self.context, self.salt);
            let destination = ordered_index(
                self.destination_offset,
                self.entity_lens.len(),
                self.context,
                (self.salt ^ DESTINATION_SALT ^ group as u64).wrapping_mul(MIX),
            );
            let snapshot = &groups[group];
            if !snapshot.restriction.allows(destination) {
                self.destination_offset += 1;
                continue;
            }
            let stream = PlacementStream::new(
                snapshot.members.len(),
                self.entity_lens[destination],
                self.max_member_gap,
                (self.salt ^ PLACEMENT_SALT ^ group as u64)
                    .wrapping_mul(MIX)
                    .wrapping_add(destination as u64),
            );
            self.current = Some((group, destination, stream));
        }
    }
}

/// Streams every exchange of two equally sized groups on different owners.
pub(crate) struct GroupSwapCursor<'a, S, E>
where
    S: PlanningSolution,
    E: GroupSwapEmitter<'a, S>,
{
    solution: PhantomData<fn() -> S>,
    emitter: E,
    // Empty and mixed-owner slots still participate in seeded draws.
    groups: SnapshotTable<'a, SwapTable>,
    context: MoveStreamContext,
    salt: u64,
    slot_count: usize,
    first_offset: usize,
    second_offset: usize,
}

impl<'a, S, E> GroupSwapCursor<'a, S, E>
where
    S: PlanningSolution,
    E: GroupSwapEmitter<'a, S>,
{
    pub(crate) fn new(
        emitter: E,
        groups: Vec<GroupSnapshot>,
        context: MoveStreamContext,
        descriptor_index: usize,
        work: &mut impl Observe,
    ) -> Option<Self> {
        let slot_count = groups.len();
        let groups = groups
            .into_iter()
            .map(|group| group.into_swap(work))
            .collect::<Result<_, _>>()
            .ok()?;
        Some(Self {
            solution: PhantomData,
            emitter,
            groups: SnapshotTable::Local(groups),
            context,
            salt: GROUP_SALT ^ PARTNER_SALT ^ descriptor_index as u64,
            slot_count,
            first_offset: 0,
            second_offset: 0,
        })
    }

    pub(crate) fn pull(
        &mut self,
        work: &mut impl Observe,
        writers: &mut GroupWriters<'a>,
    ) -> Option<E::Move> {
        let (first, second) = self.next_pair(work, Some(&writers.swaps))?;
        if self.slot_count == 2 && self.only_draw() {
            if let SnapshotTable::Local(groups) = &mut self.groups {
                let pair = GroupSwapCoordinates::exclusive(std::mem::take(groups));
                return Some(self.emitter.emit_group_swap(pair, None));
            }
        }
        let (pair, table) = match self.groups.publish(&mut writers.swaps) {
            Ok(groups) => (GroupSwapCoordinates::shared(groups, first, second), None),
            Err(id) => (
                GroupSwapCoordinates::indexed(id, first, second),
                Some(writers.swaps.get(id)),
            ),
        };
        Some(self.emitter.emit_group_swap(pair, table))
    }

    // With two slots only (0, 1) can pass. Random draws can repeat on
    // either axis; the partner salt for group 0 is independent of its rank.
    fn only_draw(&self) -> bool {
        self.context.selection_order() != solverforge_config::SelectionOrder::Random
            || (ordered_index(1 - self.first_offset, 2, self.context, self.salt) != 0
                && ordered_index(
                    2 - self.second_offset,
                    2,
                    self.context,
                    self.salt.wrapping_mul(MIX),
                ) != 1)
    }

    pub(crate) fn remaining_count(&mut self) -> usize {
        std::iter::from_fn(|| self.next_pair(&mut (), None)).count()
    }

    fn next_pair(
        &mut self,
        work: &mut impl Observe,
        writer: Option<&SnapshotWriter<'a, SwapTable>>,
    ) -> Option<(usize, usize)> {
        let groups = match writer {
            Some(writer) => self.groups.table_with(writer),
            None => self.groups.table(),
        };
        // Even after transfer, poll and charge the unvisited ranks as usual.
        let count = self.slot_count;
        while self.first_offset < count {
            let first = ordered_index(self.first_offset, count, self.context, self.salt);
            while self.second_offset < count {
                probe(work)?;
                let second = ordered_index(
                    self.second_offset,
                    count,
                    self.context,
                    (self.salt ^ first as u64).wrapping_mul(MIX),
                );
                self.second_offset += 1;
                // Only the lower group index can initiate the swap.
                if second <= first {
                    continue;
                }
                let (Some((a, left, allow_a)), Some((b, right, allow_b))) =
                    (&groups[first], &groups[second])
                else {
                    continue;
                };
                if a == b || left.len() != right.len() || !allow_a.allows(*b) || !allow_b.allows(*a)
                {
                    continue;
                }
                return Some((first, second));
            }
            self.first_offset += 1;
            self.second_offset = 0;
        }
        None
    }
}
