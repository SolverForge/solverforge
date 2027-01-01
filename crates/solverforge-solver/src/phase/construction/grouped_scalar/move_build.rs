use super::assignment_stream::Probes;
use solverforge_core::domain::PlanningSolution;

use super::assignment_state::ScalarAssignmentState;
use crate::builder::context::{ScalarAssignmentBinding, ScalarCandidate, ScalarGroupBinding};
use crate::heuristic::r#move::{CompoundScalarEdit, CompoundScalarMove};

pub(crate) fn compound_move_for_group_candidate<'a, S>(
    group: &'a ScalarGroupBinding<S>,
    solution: &S,
    candidate: &ScalarCandidate<S>,
) -> Option<CompoundScalarMove<'a, S>> {
    let mut edits = Vec::with_capacity(candidate.edits().len());
    for edit in candidate.edits() {
        let member = group.member_for_edit(edit)?;
        if !member.value_is_legal(solution, edit.entity_index(), edit.to_value()) {
            return None;
        }
        edits.push(member.compound_edit(edit.entity_index(), edit.to_value()));
    }

    Some(CompoundScalarMove::new(candidate.reason(), edits))
}

pub(super) fn compound_move_for_prevalidated_group_candidate<'a, S>(
    group: &'a ScalarGroupBinding<S>,
    candidate: &ScalarCandidate<S>,
) -> CompoundScalarMove<'a, S> {
    let edits = candidate
        .edits()
        .iter()
        .map(|edit| {
            let member = group
                .member_for_edit(edit)
                .expect("prevalidated grouped scalar candidate member must exist");
            member.compound_edit(edit.entity_index(), edit.to_value())
        })
        .collect();
    CompoundScalarMove::new(candidate.reason(), edits)
}

// Keep validation and materialization shared across scan callbacks. The
// coordinates already identify the target rows; no ScalarEdit buffer is needed.
#[inline(never)]
pub(super) fn move_from_coordinates<'a, S: PlanningSolution>(
    group: &'a ScalarAssignmentBinding<S>,
    solution: &S,
    state: &mut ScalarAssignmentState,
    edits: &[(usize, Option<usize>)],
    reason: &'static str,
    probes: &mut Probes<'_>,
) -> Option<CompoundScalarMove<'a, S>> {
    if !state.coordinates_feasible(group, solution, edits, probes) {
        return None;
    }
    let mut bound = Vec::with_capacity(edits.len());
    for &(row, value) in edits {
        if !probes.legal(group, solution, row, value) {
            return None;
        }
        bound.push(group.target().compound_edit(row, value));
    }
    (!bound.is_empty()).then(|| CompoundScalarMove::new(reason, bound))
}

pub(super) fn move_from_window<'a, S: PlanningSolution>(
    group: &'a ScalarAssignmentBinding<S>,
    solution: &S,
    state: &mut ScalarAssignmentState,
    mut edits: Vec<CompoundScalarEdit<'a, S>>,
    reason: &'static str,
    probes: &mut Probes<'_>,
) -> Option<CompoundScalarMove<'a, S>> {
    if !state.scalar_edits_feasible(group, solution, &edits, probes) {
        return None;
    }
    move_from_edits(group, solution, &mut edits, reason, probes)
}

// The overlay already rejected repeated rows. Keep the final legality probes
// in discovery order and transfer the trail only when every edit passes.
pub(super) fn move_from_edits<'a, S>(
    group: &'a ScalarAssignmentBinding<S>,
    solution: &S,
    edits: &mut Vec<CompoundScalarEdit<'a, S>>,
    reason: &'static str,
    probes: &mut Probes<'_>,
) -> Option<CompoundScalarMove<'a, S>> {
    if edits.is_empty()
        || edits
            .iter()
            .any(|edit| !probes.legal(group, solution, edit.entity_index, edit.to_value))
    {
        return None;
    }
    Some(CompoundScalarMove::new(reason, std::mem::take(edits)))
}
