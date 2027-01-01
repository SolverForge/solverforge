//! Streamed group change and group swap cursors.
//!
//! Both cursors read one frozen per-step snapshot of the assigned groups:
//! each group's member coordinates in declared order and the owners every
//! member allows. They choose coordinates only; emitters build the moves.

use std::fmt::Debug;

use smallvec::SmallVec;
use solverforge_core::domain::PlanningSolution;

use crate::heuristic::r#move::list_kernel::{
    GroupChangeCoordinates, GroupSwapCoordinates, GroupSwapView, MemberCoordinates,
};
use crate::heuristic::r#move::Move;
use crate::heuristic::selector::list_support::ordered_index;
use crate::heuristic::selector::move_selector::{
    CandidateId, CandidateStore, MoveCandidateRef, MoveCursor, MoveStreamContext,
};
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
pub(crate) trait GroupChangeEmitter<S: PlanningSolution>: Send + Sync + Debug {
    type Move: Move<S>;

    fn emit_group_change(&self, coordinates: GroupChangeCoordinates) -> Self::Move;
}

/// Emits one group swap for already-approved coordinates.
pub(crate) trait GroupSwapEmitter<S: PlanningSolution>: Send + Sync + Debug {
    type Move: Move<S>;

    fn emit_group_swap(&self, coordinates: GroupSwapCoordinates) -> Self::Move;
}

/// One fully assigned group as the group cursors see it.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct GroupSnapshot {
    /// `(entity, position)` of every member, in declared order.
    pub(crate) members: MemberCoordinates,
    /// The owners every member allows.
    pub(crate) restriction: OwnerRestriction,
}

struct SwapSnapshot {
    owner: usize,
    positions: JointPositions,
    restriction: OwnerRestriction,
}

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
        Ok(Some(SwapSnapshot {
            owner,
            positions,
            restriction: self.restriction,
        }))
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

    fn at_end(&self) -> bool {
        let mut remaining = self.list_len;
        let offsets = if self.offsets.is_empty() {
            &self.values
        } else {
            &self.offsets
        };
        for (level, (&offset, &gap)) in offsets.iter().zip(&self.values).enumerate() {
            let last = if level == 0 {
                remaining
            } else {
                remaining.min(self.max_gap)
            };
            if offset != last {
                return false;
            }
            remaining -= gap;
        }
        true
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
pub(crate) struct GroupChangeCursor<S, E>
where
    S: PlanningSolution,
    E: GroupChangeEmitter<S>,
{
    pub(crate) store: CandidateStore<S, E::Move>,
    emitter: E,
    groups: Vec<GroupSnapshot>,
    entity_lens: Vec<usize>,
    context: MoveStreamContext,
    max_member_gap: Option<usize>,
    salt: u64,
    group_offset: usize,
    destination_offset: usize,
    current: Option<(usize, usize, PlacementStream)>,
}

impl<S, E> GroupChangeCursor<S, E>
where
    S: PlanningSolution,
    E: GroupChangeEmitter<S>,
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
            store: CandidateStore::new(),
            emitter,
            groups,
            entity_lens,
            context,
            max_member_gap,
            salt: GROUP_SALT ^ descriptor_index as u64,
            group_offset: 0,
            destination_offset: 0,
            current: None,
        }
    }

    pub(crate) fn pull(&mut self, work: &mut impl Observe) -> Option<E::Move> {
        let (group, destination_entity) = self.next_placement(work)?;
        // Random draws can revisit both a group and its fixed owner.
        let last_draw = self.context.selection_order()
            != solverforge_config::SelectionOrder::Random
            || (self.group_offset + 1 == self.groups.len()
                && self.destination_offset + 1 == self.entity_lens.len());
        let snapshot = &mut self.groups[group];
        let stream = &self.current.as_ref().expect("active placement").2;
        let destination_positions = stream.positions().collect();
        let last_owner = self.destination_offset + 1 == self.entity_lens.len()
            || matches!(snapshot.restriction, OwnerRestriction::Fixed(_));
        let sources = if last_draw && last_owner && stream.at_end() {
            std::mem::take(&mut snapshot.members)
        } else {
            snapshot.members.clone()
        };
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
        loop {
            if let Some((group, destination, stream)) = &mut self.current {
                let snapshot = &self.groups[*group];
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
            if self.group_offset >= self.groups.len() {
                return None;
            }
            if self.destination_offset >= self.entity_lens.len() {
                self.group_offset += 1;
                self.destination_offset = 0;
                continue;
            }
            probe(work)?;
            let group = ordered_index(
                self.group_offset,
                self.groups.len(),
                self.context,
                self.salt,
            );
            let destination = ordered_index(
                self.destination_offset,
                self.entity_lens.len(),
                self.context,
                (self.salt ^ DESTINATION_SALT ^ group as u64).wrapping_mul(MIX),
            );
            let snapshot = &self.groups[group];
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
pub(crate) struct GroupSwapCursor<S, E>
where
    S: PlanningSolution,
    E: GroupSwapEmitter<S>,
{
    pub(crate) store: CandidateStore<S, E::Move>,
    emitter: E,
    // Empty and mixed-owner slots still participate in seeded draws.
    groups: Vec<Option<SwapSnapshot>>,
    context: MoveStreamContext,
    salt: u64,
    first_offset: usize,
    second_offset: usize,
}

impl<S, E> GroupSwapCursor<S, E>
where
    S: PlanningSolution,
    E: GroupSwapEmitter<S>,
{
    pub(crate) fn new(
        emitter: E,
        groups: Vec<GroupSnapshot>,
        context: MoveStreamContext,
        descriptor_index: usize,
        work: &mut impl Observe,
    ) -> Option<Self> {
        let groups = groups
            .into_iter()
            .map(|group| group.into_swap(work))
            .collect::<Result<_, _>>()
            .ok()?;
        Some(Self {
            store: CandidateStore::new(),
            emitter,
            groups,
            context,
            salt: GROUP_SALT ^ PARTNER_SALT ^ descriptor_index as u64,
            first_offset: 0,
            second_offset: 0,
        })
    }

    pub(crate) fn pull(&mut self, work: &mut impl Observe) -> Option<E::Move> {
        let view = self.next_swap_view(work)?;
        // Owned moves can outlive the cursor; both snapshots remain reusable.
        let coordinates = GroupSwapCoordinates {
            first_entity: view.first_entity,
            first_positions: JointPositions::from_slice(view.first_positions),
            second_entity: view.second_entity,
            second_positions: JointPositions::from_slice(view.second_positions),
        };
        Some(self.emitter.emit_group_swap(coordinates))
    }

    pub(crate) fn remaining_count(&mut self) -> usize {
        std::iter::from_fn(|| self.next_swap_view(&mut ()).map(|_| ())).count()
    }

    fn next_swap_view(&mut self, work: &mut impl Observe) -> Option<GroupSwapView<'_>> {
        let count = self.groups.len();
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
                // Each unordered pair once, from its lower group index.
                if second <= first {
                    continue;
                }
                let (Some(a), Some(b)) = (&self.groups[first], &self.groups[second]) else {
                    continue;
                };
                if a.owner == b.owner
                    || a.positions.len() != b.positions.len()
                    || !a.restriction.allows(b.owner)
                    || !b.restriction.allows(a.owner)
                {
                    continue;
                }
                return Some(GroupSwapView {
                    first_entity: a.owner,
                    first_positions: &a.positions,
                    second_entity: b.owner,
                    second_positions: &b.positions,
                });
            }
            self.first_offset += 1;
            self.second_offset = 0;
        }
        None
    }
}

macro_rules! group_move_cursor {
    ($cursor:ident, $emitter:ident) => {
        impl<S, E> MoveCursor<S, E::Move> for $cursor<S, E>
        where
            S: PlanningSolution,
            E: $emitter<S>,
        {
            fn next_candidate(&mut self, _solution: &S) -> Option<CandidateId> {
                self.pull(&mut ()).map(|mov| self.store.push(mov))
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

            fn release_candidate(&mut self, id: CandidateId) -> bool {
                self.store.release_candidate(id)
            }
        }
    };
}

group_move_cursor!(GroupChangeCursor, GroupChangeEmitter);
group_move_cursor!(GroupSwapCursor, GroupSwapEmitter);
