//! Group swap: two equally sized groups on two owners exchange their member
//! slots.

use smallvec::{smallvec, SmallVec};
use solverforge_core::domain::PlanningSolution;
use solverforge_scoring::Director;

use crate::heuristic::r#move::metadata::{encode_usize, hash_str, MoveTabuScope};
use crate::heuristic::r#move::MoveTabuSignature;
use crate::stats::CandidateTraceIdentity;

use super::super::{ListChangeAccess, ListMoveAccess};
use super::{
    entities_are_free, entity_tokens, notify_after, notify_before, value_tokens,
    GroupSwapCoordinates, JointPositions, SwapOpening, SwapPositions,
};

#[cfg(test)]
mod tests;

/// Two groups' member slots borrowed in declared order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct GroupSwapView<'a> {
    pub(crate) first_entity: usize,
    pub(crate) first_positions: &'a [usize],
    pub(crate) second_entity: usize,
    pub(crate) second_positions: &'a [usize],
}

impl<'a> GroupSwapCoordinates<'a> {
    pub(crate) fn shared(
        first_entity: usize,
        first: &'a JointPositions,
        second_entity: usize,
        second: &'a JointPositions,
    ) -> Self {
        Self {
            first_entity,
            second_entity,
            positions: SwapPositions::Shared(first, second),
        }
    }

    pub(crate) fn exclusive(pair: SwapOpening) -> Self {
        let [Some((first, _, _)), Some((second, _, _))] = pair.as_slice() else {
            unreachable!("only a complete pair can leave the cursor")
        };
        Self {
            first_entity: *first,
            second_entity: *second,
            positions: SwapPositions::Exclusive(pair),
        }
    }

    pub(crate) fn view(&self) -> GroupSwapView<'_> {
        let (first_positions, second_positions) = match &self.positions {
            SwapPositions::Shared(first, second) => (*first, *second),
            SwapPositions::Exclusive(pair) => (
                &pair[0].as_ref().expect("first group").1,
                &pair[1].as_ref().expect("second group").1,
            ),
        };
        GroupSwapView {
            first_entity: self.first_entity,
            first_positions,
            second_entity: self.second_entity,
            second_positions,
        }
    }
}

struct Side<'a> {
    entity: usize,
    positions: &'a [usize],
    // Physical rank -> declared member. Empty for the identity permutation.
    order: SmallVec<[usize; 4]>,
}

impl<'a> Side<'a> {
    fn new(entity: usize, positions: &'a [usize]) -> Self {
        let mut order = SmallVec::new();
        if !positions.is_sorted() {
            order.extend(0..positions.len());
            order.sort_unstable_by_key(|&member| positions[member]);
        }
        Self {
            entity,
            positions,
            order,
        }
    }

    fn slots(&self) -> impl DoubleEndedIterator<Item = (usize, usize, usize)> + '_ {
        (0..self.positions.len()).map(move |rank| {
            let member = self.order.get(rank).copied().unwrap_or(rank);
            (rank, member, self.positions[member])
        })
    }

    fn valid(&self, len: usize) -> bool {
        let mut previous = None;
        !self.positions.is_empty()
            && self.slots().all(|(_, _, position)| {
                position < len && previous.replace(position) != Some(position)
            })
    }

    fn take<T>(
        &self,
        undo: bool,
        mut remove: impl FnMut(usize, usize) -> T,
    ) -> SmallVec<[Option<T>; 4]> {
        let mut values: SmallVec<[_; 4]> = (0..self.positions.len()).map(|_| None).collect();
        // On undo the incoming group is already in physical slot order.
        for (rank, member, position) in self.slots().rev() {
            values[if undo { rank } else { member }] = Some(remove(self.entity, position));
        }
        values
    }

    fn place<T>(
        &self,
        undo: bool,
        mut values: SmallVec<[Option<T>; 4]>,
        mut insert: impl FnMut(usize, usize, T),
    ) {
        for (rank, member, position) in self.slots() {
            let value = values[if undo { member } else { rank }]
                .take()
                .expect("each member is placed once");
            insert(self.entity, position, value);
        }
    }
}

pub(crate) fn group_swap_is_doable<S, A, D>(
    access: &A,
    coordinates: GroupSwapView<'_>,
    entities: &[usize],
    score_director: &D,
) -> bool
where
    S: PlanningSolution,
    A: ListMoveAccess<S>,
    D: Director<S>,
{
    let solution = score_director.working_solution();
    !coordinates.first_positions.is_empty()
        && coordinates.first_positions.len() == coordinates.second_positions.len()
        && coordinates.first_entity != coordinates.second_entity
        && Side::new(coordinates.first_entity, coordinates.first_positions)
            .valid(access.list_len(solution, coordinates.first_entity))
        && Side::new(coordinates.second_entity, coordinates.second_positions)
            .valid(access.list_len(solution, coordinates.second_entity))
        && entities_are_free(score_director, access.descriptor_index(), entities)
}

pub(crate) fn group_swap_do_move<S, A, D>(
    access: &A,
    coordinates: GroupSwapView<'_>,
    entities: &[usize],
    score_director: &mut D,
) where
    S: PlanningSolution,
    A: ListChangeAccess<S>,
    D: Director<S>,
{
    exchange(access, coordinates, entities, score_director, false);
}

pub(crate) fn group_swap_undo_move<S, A, D>(
    access: &A,
    coordinates: GroupSwapView<'_>,
    entities: &[usize],
    score_director: &mut D,
) where
    S: PlanningSolution,
    A: ListChangeAccess<S>,
    D: Director<S>,
{
    exchange(access, coordinates, entities, score_director, true);
}

fn exchange<S, A, D>(
    access: &A,
    coordinates: GroupSwapView<'_>,
    entities: &[usize],
    score_director: &mut D,
    undo: bool,
) where
    S: PlanningSolution,
    A: ListChangeAccess<S>,
    D: Director<S>,
{
    let descriptor_index = access.descriptor_index();
    let first = Side::new(coordinates.first_entity, coordinates.first_positions);
    let second = Side::new(coordinates.second_entity, coordinates.second_positions);
    notify_before(score_director, descriptor_index, entities);
    let mut remove = |entity, position| {
        access
            .list_remove(score_director.working_solution_mut(), entity, position)
            .expect("group member position must hold the member")
    };
    let first_values = first.take(undo, &mut remove);
    let second_values = second.take(undo, remove);
    let mut insert = |entity, position, value| {
        access.list_insert(
            score_director.working_solution_mut(),
            entity,
            position,
            value,
        );
    };
    first.place(undo, second_values, &mut insert);
    second.place(undo, first_values, insert);
    notify_after(score_director, descriptor_index, entities);
}

pub(crate) fn group_swap_tabu_signature<S, A, D>(
    access: &A,
    coordinates: GroupSwapView<'_>,
    entities: &[usize],
    score_director: &D,
) -> MoveTabuSignature
where
    S: PlanningSolution,
    A: ListMoveAccess<S>,
    D: Director<S>,
{
    let sides = [
        (coordinates.first_entity, coordinates.first_positions),
        (coordinates.second_entity, coordinates.second_positions),
    ];
    let scope = MoveTabuScope::new(access.descriptor_index(), access.variable_name());
    let header = || -> SmallVec<[u64; 8]> {
        let mut header: SmallVec<[u64; 8]> = smallvec![
            encode_usize(access.descriptor_index()),
            hash_str(access.variable_name()),
            encode_usize(coordinates.first_positions.len())
        ];
        for (entity, positions) in sides {
            for &position in positions {
                header.push(encode_usize(entity));
                header.push(encode_usize(position));
            }
        }
        header
    };
    let solution = score_director.working_solution();
    let mut forward = header();
    let start = forward.len();
    for (entity, positions) in sides {
        forward.extend(positions.iter().map(|&position| {
            access.tabu_value_id(
                solution,
                access.list_get(solution, entity, position).as_ref(),
            )
        }));
    }
    let ids = &forward[start..];
    let (first_ids, second_ids) = ids.split_at(coordinates.first_positions.len());
    let mut backward = header();
    backward.extend(second_ids.iter().chain(first_ids).copied());
    let tokens = value_tokens(scope, ids);
    MoveTabuSignature::from_identity(scope, forward, backward)
        .with_entity_tokens(entity_tokens(scope, entities))
        .with_destination_value_tokens(tokens)
}

pub(crate) fn group_swap_candidate_trace_identity<S, A>(
    access: &A,
    coordinates: GroupSwapView<'_>,
) -> CandidateTraceIdentity
where
    A: ListMoveAccess<S>,
{
    CandidateTraceIdentity::logical_move(
        access.descriptor_index(),
        access.variable_name(),
        "list_group_swap",
        std::iter::once(coordinates.first_entity)
            .chain(coordinates.first_positions.iter().copied())
            .chain(std::iter::once(coordinates.second_entity))
            .chain(coordinates.second_positions.iter().copied()),
    )
}
