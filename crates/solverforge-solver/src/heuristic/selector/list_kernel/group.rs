//! Streamed group change and group swap cursors.
//!
//! Each opening captures a snapshot of the assigned groups:
//! each group's member coordinates in declared order and the owners every
//! member allows. They choose coordinates only; emitters build the moves.

use std::fmt::Debug;
use std::marker::PhantomData;

use smallvec::SmallVec;
use solverforge_core::domain::PlanningSolution;

use crate::heuristic::r#move::list_kernel::{
    GroupChangeCoordinates, GroupSwapCoordinates, MemberCoordinates,
};
use crate::heuristic::selector::list_support::ordered_index;
use crate::heuristic::selector::move_selector::MoveStreamContext;
use crate::heuristic::selector::snapshots::{SnapshotStore, SnapshotTable, SnapshotWriter};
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

    fn emit_group_change(&self, coordinates: GroupChangeCoordinates<'a>) -> Self::Move;
}

/// Emits one group swap for already-approved coordinates.
pub(crate) trait GroupSwapEmitter<'a, S: PlanningSolution>: Send + Sync + Debug {
    type Move;

    fn emit_group_swap(&self, coordinates: GroupSwapCoordinates<'a>) -> Self::Move;
}

/// Per-step storage for group openings that emitted at least one move.
#[derive(Default)]
pub(crate) struct GroupStores {
    changes: SnapshotStore<Vec<GroupSnapshot>>,
    swaps: SnapshotStore<Vec<Option<SwapSnapshot>>>,
}

impl GroupStores {
    pub(crate) fn writer(&mut self) -> GroupWriters<'_> {
        GroupWriters {
            changes: self.changes.writer(),
            swaps: self.swaps.writer(),
        }
    }
}

/// Publication tails shared by group cursors in the current step.
pub(crate) struct GroupWriters<'a> {
    changes: SnapshotWriter<'a, Vec<GroupSnapshot>>,
    swaps: SnapshotWriter<'a, Vec<Option<SwapSnapshot>>>,
}

#[cfg(test)]
impl GroupWriters<'_> {
    pub(crate) fn empty() -> Self {
        Self {
            changes: SnapshotWriter::empty(),
            swaps: SnapshotWriter::empty(),
        }
    }
}

/// One fully assigned group as the group cursors see it.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct GroupSnapshot {
    /// `(entity, position)` of every member, in declared order.
    pub(crate) members: MemberCoordinates,
    /// The owners every member allows.
    pub(crate) restriction: OwnerRestriction,
}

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

/// Joint placements of `member_count` members into a list of `list_len`
/// other elements, chosen level by level: the first member's position, then
/// each gap to the next member. Canonical order is lexicographic; random
/// orders permute every level, keyed by the choices before it.
#[derive(Debug)]
struct PlacementStream {
    member_count: usize,
    list_len: usize,
    max_gap: usize,
    salt: u64,
    // Canonical gaps are their own offsets. Only seeded orders need both.
    offsets: SmallVec<[usize; 4]>,
    values: SmallVec<[usize; 4]>,
    started: bool,
}

impl PlacementStream {
    fn new(member_count: usize, list_len: usize, max_gap: Option<usize>, salt: u64) -> Self {
        Self {
            member_count,
            list_len,
            max_gap: max_gap.unwrap_or(usize::MAX),
            salt,
            offsets: SmallVec::new(),
            values: SmallVec::from_elem(0, member_count),
            started: false,
        }
    }

    fn range(&self, level: usize) -> usize {
        if level == 0 {
            return self.list_len + 1;
        }
        let used: usize = self.values[..level].iter().sum();
        self.max_gap.min(self.list_len - used) + 1
    }

    fn value_at(&self, level: usize, offset: usize, context: MoveStreamContext) -> usize {
        let prefix = self.values[..level]
            .iter()
            .fold(self.salt ^ level as u64, |salt, &value| {
                (salt ^ value as u64).wrapping_mul(MIX)
            });
        ordered_index(offset, self.range(level), context, prefix)
    }

    fn fill_from(&mut self, level: usize, context: MoveStreamContext) {
        for deeper in level..self.member_count {
            self.offsets[deeper] = 0;
            self.values[deeper] = self.value_at(deeper, 0, context);
        }
    }

    fn positions(&self) -> impl Iterator<Item = usize> + '_ {
        self.values.iter().scan(0usize, |base, gap| {
            let position = *base + gap;
            *base = position + 1;
            Some(position)
        })
    }

    fn advance(&mut self, context: MoveStreamContext) -> bool {
        if self.member_count == 0 {
            return false;
        }
        if !self.started {
            self.started = true;
            if !context.is_canonical() {
                self.offsets.resize(self.member_count, 0);
                self.fill_from(0, context);
            }
            return true;
        }
        if self.offsets.is_empty() {
            for level in (0..self.member_count).rev() {
                if self.values[level] + 1 < self.range(level) {
                    self.values[level] += 1;
                    self.values[level + 1..].fill(0);
                    return true;
                }
            }
            return false;
        }
        let mut level = self.member_count;
        while level > 0 {
            level -= 1;
            if self.offsets[level] + 1 < self.range(level) {
                self.offsets[level] += 1;
                self.values[level] = self.value_at(level, self.offsets[level], context);
                self.fill_from(level + 1, context);
                return true;
            }
        }
        false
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
        let (group, destination_entity) = self.next_placement(work)?;
        let sources = &self.groups.freeze(&mut writers.changes)[group].members;
        let stream = &self.current.as_ref().expect("active placement").2;
        let destination_positions = stream.positions().collect();
        Some(self.emitter.emit_group_change(GroupChangeCoordinates {
            sources,
            destination_entity,
            destination_positions,
        }))
    }

    pub(crate) fn remaining_count(&mut self) -> usize {
        std::iter::from_fn(|| self.next_placement(&mut ())).count()
    }

    fn next_placement(&mut self, work: &mut impl Observe) -> Option<(usize, usize)> {
        let groups = self.groups.table();
        loop {
            if let Some((group, destination, stream)) = &mut self.current {
                let snapshot = &groups[*group];
                loop {
                    if work.stopped() {
                        return None;
                    }
                    if !stream.advance(self.context) {
                        break;
                    }
                    if let Some(cost) = work.meter() {
                        cost.probes += 1;
                    }
                    let identity = snapshot.members.iter().zip(stream.positions()).all(
                        |(&(entity, position), target)| {
                            entity == *destination && position == target
                        },
                    );
                    if identity {
                        continue;
                    }
                    return Some((*group, *destination));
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
            let staying = snapshot
                .members
                .iter()
                .filter(|&&(entity, _)| entity == destination)
                .count();
            let stream = PlacementStream::new(
                snapshot.members.len(),
                self.entity_lens[destination] - staying,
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
    groups: SnapshotTable<'a, Vec<Option<SwapSnapshot>>>,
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
        let (first, second) = self.next_pair(work)?;
        if self.slot_count == 2 && self.only_draw() {
            if let SnapshotTable::Local(groups) = &mut self.groups {
                let pair = GroupSwapCoordinates::exclusive(std::mem::take(groups));
                return Some(self.emitter.emit_group_swap(pair));
            }
        }
        let groups = self.groups.freeze(&mut writers.swaps);
        let (a, left, _) = groups[first].as_ref().expect("eligible first group");
        let (b, right, _) = groups[second].as_ref().expect("eligible second group");
        let pair = GroupSwapCoordinates::shared(*a, left, *b, right);
        Some(self.emitter.emit_group_swap(pair))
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
        std::iter::from_fn(|| self.next_pair(&mut ())).count()
    }

    fn next_pair(&mut self, work: &mut impl Observe) -> Option<(usize, usize)> {
        let groups = self.groups.table();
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
