//! Shared K-opt mutation and exact tabu mechanics.

use smallvec::{smallvec, SmallVec};
use solverforge_core::domain::PlanningSolution;
use solverforge_scoring::Director;

use crate::heuristic::r#move::k_opt_reconnection::KOptReconnection;
use crate::heuristic::r#move::metadata::{encode_usize, MoveTabuScope, ScopedValueTabuToken};
use crate::heuristic::r#move::{CutPoint, MoveTabuSignature};

use super::{ListRangeAccess, ListReverseAccess};

pub(crate) fn k_opt_is_doable<S, A, D>(
    access: &A,
    cuts: &[CutPoint],
    reconnection: &KOptReconnection,
    entity: usize,
    score_director: &D,
) -> bool
where
    S: PlanningSolution,
    A: ListRangeAccess<S>,
    D: Director<S>,
{
    let k = cuts.len();
    if k < 2 || reconnection.k() != k {
        return false;
    }

    let len = access.list_len(score_director.working_solution(), entity);
    if cuts.iter().any(|cut| cut.position() > len) {
        return false;
    }

    !cuts.iter().all(|cut| cut.entity_index() == entity)
        || cuts
            .windows(2)
            .all(|pair| pair[1].position() > pair[0].position())
}

/// The in-place reversals a K-opt move applied to its route, in order: each
/// `(start, end)` reversed the elements in `start..end`. A reversal is its own
/// inverse, so the undo replays them backwards. At most two per segment.
pub(crate) type KOptUndo = SmallVec<[(usize, usize); 12]>;

/// Reconnects the route in place: segments are moved into the target order
/// and orientation with reversals of the live list, so no element is copied
/// out of the route and nothing is allocated.
///
/// Position by position, the segment the reconnection puts there is brought
/// to the front of the unplaced tail by reversing the span from the front to
/// it, which flips every segment in that span; then the segment itself is
/// reversed when its orientation still differs from the target.
pub(crate) fn k_opt_do_move<S, A, D>(
    access: &A,
    cuts: &[CutPoint],
    reconnection: &KOptReconnection,
    entity: usize,
    score_director: &mut D,
) -> KOptUndo
where
    S: PlanningSolution,
    A: ListReverseAccess<S>,
    D: Director<S>,
{
    let descriptor_index = access.descriptor_index();
    score_director.before_variable_changed(descriptor_index, entity);

    let len = access.list_len(score_director.working_solution(), entity);
    let segment_count = reconnection.segment_count();
    let mut lengths: SmallVec<[usize; 6]> = SmallVec::with_capacity(segment_count);
    let mut previous = 0;
    for boundary in cuts
        .iter()
        .map(CutPoint::position)
        .chain(std::iter::once(len))
    {
        lengths.push(boundary - previous);
        previous = boundary;
    }
    // The route's current segment order, each with whether it is reversed.
    let mut arrangement: SmallVec<[(usize, bool); 6]> =
        (0..segment_count).map(|segment| (segment, false)).collect();
    let mut reversals = KOptUndo::new();
    let mut reverse = |start: usize, end: usize, score_director: &mut D| {
        if end - start > 1 {
            access
                .list_reverse(score_director.working_solution_mut(), entity, start, end)
                .expect("validated list access should reverse a K-opt span");
            reversals.push((start, end));
        }
    };

    let mut start = 0;
    for position in 0..segment_count {
        let target = reconnection.segment_at(position);
        let found = position
            + arrangement[position..]
                .iter()
                .position(|&(segment, _)| segment == target)
                .expect("a reconnection places every segment once");
        if found != position {
            let span: usize = arrangement[position..=found]
                .iter()
                .map(|&(segment, _)| lengths[segment])
                .sum();
            reverse(start, start + span, score_director);
            arrangement[position..=found].reverse();
            for entry in &mut arrangement[position..=found] {
                entry.1 = !entry.1;
            }
        }
        let segment_len = lengths[target];
        if arrangement[position].1 != reconnection.should_reverse(target) {
            reverse(start, start + segment_len, score_director);
            arrangement[position].1 = !arrangement[position].1;
        }
        start += segment_len;
    }

    score_director.after_variable_changed(descriptor_index, entity);
    reversals
}

pub(crate) fn k_opt_undo_move<S, A, D>(
    access: &A,
    entity: usize,
    undo: KOptUndo,
    score_director: &mut D,
) where
    S: PlanningSolution,
    A: ListReverseAccess<S>,
    D: Director<S>,
{
    let descriptor_index = access.descriptor_index();
    score_director.before_variable_changed(descriptor_index, entity);
    for &(start, end) in undo.iter().rev() {
        access
            .list_reverse(score_director.working_solution_mut(), entity, start, end)
            .expect("validated list access should restore the original K-opt route");
    }
    score_director.after_variable_changed(descriptor_index, entity);
}

pub(crate) fn k_opt_tabu_signature<S, A, D>(
    access: &A,
    cuts: &[CutPoint],
    reconnection: &KOptReconnection,
    variable_id: u64,
    entity: usize,
    score_director: &D,
) -> MoveTabuSignature
where
    S: PlanningSolution,
    A: ListRangeAccess<S>,
    D: Director<S>,
{
    let mut touched_value_ids: SmallVec<[u64; 2]> = SmallVec::new();
    let len = access.list_len(score_director.working_solution(), entity);
    let first_position = cuts[0].position();
    let last_position = cuts[cuts.len() - 1].position();
    for position in first_position..len.min(last_position.max(first_position)) {
        let value = access.list_get(score_director.working_solution(), entity, position);
        touched_value_ids
            .push(access.tabu_value_id(score_director.working_solution(), value.as_ref()));
    }

    let entity_id = encode_usize(entity);
    let scope = MoveTabuScope::new(access.descriptor_index(), access.variable_name());
    let destination_value_tokens: SmallVec<[ScopedValueTabuToken; 2]> = touched_value_ids
        .iter()
        .copied()
        .map(|value_id| scope.value_token(value_id))
        .collect();
    let mut move_id = smallvec![
        encode_usize(access.descriptor_index()),
        variable_id,
        entity_id,
        encode_usize(cuts.len())
    ];
    move_id.extend(cuts.iter().map(|cut| encode_usize(cut.position())));
    move_id.extend(reconnection.segment_order().iter().copied().map(u64::from));
    move_id.extend((0..reconnection.segment_count()).map(|index| {
        if reconnection.should_reverse(index) {
            1
        } else {
            0
        }
    }));
    move_id.extend(touched_value_ids.iter().copied());

    let inverse_order = reconnection.inverse_segment_order();
    let mut undo_move_id = smallvec![
        encode_usize(access.descriptor_index()),
        variable_id,
        entity_id,
        encode_usize(cuts.len())
    ];
    undo_move_id.extend(cuts.iter().map(|cut| encode_usize(cut.position())));
    undo_move_id.extend(
        inverse_order[..reconnection.segment_count()]
            .iter()
            .copied()
            .map(u64::from),
    );
    undo_move_id.extend((0..reconnection.segment_count()).map(|index| {
        if reconnection.should_reverse(index) {
            1
        } else {
            0
        }
    }));
    undo_move_id.extend(touched_value_ids.iter().copied());

    MoveTabuSignature::from_identity(scope, move_id, undo_move_id)
        .with_entity_tokens([scope.entity_token(entity_id)])
        .with_destination_value_tokens(destination_value_tokens)
}
