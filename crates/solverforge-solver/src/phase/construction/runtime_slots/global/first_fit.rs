use super::*;
use crate::phase::hard_delta::{hard_score_delta, HardScoreDelta};

/// Per pass and list slot: the next owner first fit probes. Owners the
/// cursor leaves behind are full or not doable, and construction only ever
/// adds elements, so they stay that way for the rest of the pass.
pub(super) struct OwnerCursor {
    /// The next owner to probe.
    pub(super) next: usize,
}

pub(super) fn first_fit_iteration<S, V, DM, IDM, D, ProgressCb>(
    scalar_slots: &[RuntimeScalarSlot<S>],
    list_slots: &[FrozenRuntimeListConstructionSlot<'_, S, V, DM, IDM>],
    slot_order: &[ScalarOrMixedSlotOrder],
    owner_cursors: &mut [OwnerCursor],
    value_limit: Option<usize>,
    obligation: ConstructionObligation,
    phase_scope: &mut PhaseScope<'_, '_, S, D, ProgressCb>,
) -> Iteration<S, V, DM, IDM>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    S::Score: Score + Copy,
    V: Clone + PartialEq + Send + Sync + std::fmt::Debug + 'static,
    DM: Clone
        + Send
        + Sync
        + std::fmt::Debug
        + crate::heuristic::selector::nearby_list_change::CrossEntityDistanceMeter<S>,
    IDM: Clone
        + Send
        + Sync
        + std::fmt::Debug
        + crate::heuristic::selector::nearby_list_change::CrossEntityDistanceMeter<S>,
    D: Director<S>,
    ProgressCb: ProgressCallback<S>,
{
    let mut completed = false;
    let mut progressed = false;
    for entry in slot_order {
        match *entry {
            ScalarOrMixedSlotOrder::Scalar {
                scalar_index,
                construction_slot_index,
            } => {
                let slot = scalar_slots
                    .get(scalar_index)
                    .expect("frozen global order must reference a scalar slot");
                for entity_index in
                    0..slot.entity_count(phase_scope.score_director().working_solution())
                {
                    let slot_id = crate::phase::construction::ConstructionSlotId::new(
                        construction_slot_index,
                        entity_index,
                    );
                    if phase_scope.solver_scope().is_scalar_slot_completed(slot_id)
                        || slot
                            .current_value(
                                phase_scope.score_director().working_solution(),
                                entity_index,
                            )
                            .is_some()
                    {
                        continue;
                    }
                    let values = candidate_values(
                        slot,
                        phase_scope.score_director().working_solution(),
                        entity_index,
                        value_limit,
                    );
                    if values.is_empty() {
                        if slot.allows_unassigned() {
                            complete_scalar(slot_id, false, phase_scope);
                            return Iteration::CompletedOnly;
                        }
                        continue;
                    }
                    let baseline = keep_current_allowed(slot.allows_unassigned(), obligation)
                        .then(|| phase_scope.calculate_score());
                    for (value_index, value) in values.into_iter().enumerate() {
                        let move_ =
                            RuntimeScalarConstructionMove::new(slot.clone(), entity_index, value);
                        let Some((score, trace)) = evaluate(
                            &move_,
                            value_index,
                            CandidateTraceConstructionTarget {
                                descriptor_index: move_.descriptor_index(),
                                entity_index,
                            },
                            phase_scope,
                        ) else {
                            continue;
                        };
                        if baseline
                            .is_some_and(|baseline| !is_first_fit_improvement(baseline, score))
                        {
                            ignore(trace, phase_scope);
                            continue;
                        }
                        return Iteration::Candidate(Candidate::Scalar {
                            move_,
                            slot_index: construction_slot_index,
                            score,
                            order: [construction_slot_index, entity_index, value_index, 0],
                            trace,
                        });
                    }
                    if slot.allows_unassigned() {
                        complete_scalar(slot_id, baseline.is_some(), phase_scope);
                        return Iteration::CompletedOnly;
                    }
                }
            }
            ScalarOrMixedSlotOrder::List {
                list_index,
                construction_slot_index,
            } => {
                let list = list_slots
                    .get(list_index)
                    .expect("frozen global order must reference a prepared list slot");
                let sources =
                    current_list_sources(list, phase_scope.score_director().working_solution());
                for source in &sources {
                    let element_id = crate::phase::construction::ConstructionListElementId::new(
                        construction_slot_index,
                        source.source_index,
                    );
                    if phase_scope
                        .solver_scope()
                        .is_list_element_completed(element_id)
                    {
                        continue;
                    }
                    let restriction = match list.slot.element_owner(
                        phase_scope.score_director().working_solution(),
                        &source.element,
                    ) {
                        Ok(None) => list_placement::OwnerRestriction::Unrestricted,
                        Ok(Some(owner))
                            if owner
                                < list.slot.entity_count(
                                    phase_scope.score_director().working_solution(),
                                ) =>
                        {
                            list_placement::OwnerRestriction::Fixed(owner)
                        }
                        _ => list_placement::OwnerRestriction::Invalid,
                    };
                    let entity_count = list
                        .slot
                        .entity_count(phase_scope.score_director().working_solution());
                    let list_placement::OwnerRestriction::Unrestricted = restriction else {
                        // An invalid owner is never widened to unrestricted,
                        // and a fixed owner stays the only candidate, full or
                        // not, without touching the cursor.
                        let list_placement::OwnerRestriction::Fixed(owner) = restriction else {
                            phase_scope
                                .solver_scope_mut()
                                .mark_list_element_completed(element_id);
                            completed = true;
                            continue;
                        };
                        let move_ = RuntimeListInsertionMove::new(
                            list.slot.clone(),
                            source.element.clone(),
                            source.source_index,
                            owner,
                            0,
                        );
                        let Some((score, trace)) = evaluate(
                            &move_,
                            owner,
                            CandidateTraceConstructionTarget {
                                descriptor_index: move_.descriptor_index(),
                                entity_index: owner,
                            },
                            phase_scope,
                        ) else {
                            phase_scope
                                .solver_scope_mut()
                                .mark_list_element_completed(element_id);
                            completed = true;
                            continue;
                        };
                        return Iteration::Candidate(Candidate::List {
                            move_,
                            score,
                            order: [construction_slot_index, source.source_index, owner, 0],
                            trace,
                        });
                    };
                    // First fit probes the cursor owner, and when that
                    // insertion does not improve the hard score outright, its
                    // next owner as well, and places the element at the
                    // better of the two (earliest on a tie). The unassigned
                    // baseline is the same for every trial, so the deltas
                    // compare directly. A probed owner that loses to its
                    // neighbor is full or not doable, and because
                    // construction only ever adds elements that never
                    // changes: the cursor never moves back past a placement,
                    // an element costs at most two trials, and a placement
                    // costs one or two.
                    let baseline = phase_scope.calculate_score();
                    let cursor = owner_cursors[list_index].next;
                    if cursor >= entity_count {
                        // Every owner was given up, so no placement reaches
                        // the best hard delta any more and first fit falls
                        // back to its original first owner.
                        let move_ = RuntimeListInsertionMove::new(
                            list.slot.clone(),
                            source.element.clone(),
                            source.source_index,
                            0,
                            0,
                        );
                        let Some((score, trace)) = evaluate(
                            &move_,
                            0,
                            CandidateTraceConstructionTarget {
                                descriptor_index: move_.descriptor_index(),
                                entity_index: 0,
                            },
                            phase_scope,
                        ) else {
                            phase_scope
                                .solver_scope_mut()
                                .mark_list_element_completed(element_id);
                            completed = true;
                            continue;
                        };
                        return Iteration::Candidate(Candidate::List {
                            move_,
                            score,
                            order: [construction_slot_index, source.source_index, 0, 0],
                            trace,
                        });
                    }
                    let neighbor = if cursor + 1 < entity_count {
                        cursor + 1
                    } else {
                        0
                    };
                    let mut cursor_probe = {
                        let move_ = RuntimeListInsertionMove::new(
                            list.slot.clone(),
                            source.element.clone(),
                            source.source_index,
                            cursor,
                            0,
                        );
                        let candidate_target = CandidateTraceConstructionTarget {
                            descriptor_index: move_.descriptor_index(),
                            entity_index: cursor,
                        };
                        evaluate(&move_, cursor, candidate_target, phase_scope).map(
                            |(score, trace)| {
                                (
                                    Candidate::List {
                                        move_,
                                        score,
                                        order: [
                                            construction_slot_index,
                                            source.source_index,
                                            cursor,
                                            0,
                                        ],
                                        trace,
                                    },
                                    hard_score_delta(baseline, score),
                                )
                            },
                        )
                    };
                    if matches!(cursor_probe, Some((_, Some(HardScoreDelta::Improving)))) {
                        let (candidate, _) = cursor_probe.expect("improving probe was matched");
                        return Iteration::Candidate(candidate);
                    }
                    let neighbor_probe = {
                        let move_ = RuntimeListInsertionMove::new(
                            list.slot.clone(),
                            source.element.clone(),
                            source.source_index,
                            neighbor,
                            0,
                        );
                        let candidate_target = CandidateTraceConstructionTarget {
                            descriptor_index: move_.descriptor_index(),
                            entity_index: neighbor,
                        };
                        evaluate(&move_, neighbor, candidate_target, phase_scope).map(
                            |(score, trace)| {
                                (
                                    Candidate::List {
                                        move_,
                                        score,
                                        order: [
                                            construction_slot_index,
                                            source.source_index,
                                            neighbor,
                                            0,
                                        ],
                                        trace,
                                    },
                                    hard_score_delta(baseline, score),
                                )
                            },
                        )
                    };
                    match (cursor_probe.take(), neighbor_probe) {
                        (Some((cursor_candidate, Some(cursor_delta))), neighbor_probe) => {
                            let cursor_wins = match neighbor_probe {
                                // The neighbor is full or not doable.
                                None => true,
                                Some((_, Some(neighbor_delta))) => cursor_delta >= neighbor_delta,
                                // Without hard levels the cursor already won
                                // above.
                                Some((_, None)) => true,
                            };
                            if cursor_wins {
                                if let Some((neighbor_candidate, _)) = neighbor_probe {
                                    neighbor_candidate.ignore(phase_scope);
                                }
                                return Iteration::Candidate(cursor_candidate);
                            }
                            // The neighbor keeps the element: the cursor moves
                            // to it so the route fills before it is given up.
                            let (neighbor_candidate, _) =
                                neighbor_probe.expect("the neighbor won, so its probe must exist");
                            cursor_candidate.ignore(phase_scope);
                            owner_cursors[list_index].next = neighbor;
                            return Iteration::Candidate(neighbor_candidate);
                        }
                        (Some((cursor_candidate, None)), _) => {
                            // Without hard levels the first owner that works
                            // wins, as first fit always has; this probe was
                            // already handled above.
                            return Iteration::Candidate(cursor_candidate);
                        }
                        (None, Some((neighbor_candidate, _))) => {
                            // The cursor is full or not doable; later elements
                            // must not consider it again this pass.
                            owner_cursors[list_index].next = if neighbor > cursor {
                                neighbor
                            } else {
                                // The neighbor wrapped to owner 0; the cursor
                                // gave up every owner, including it.
                                entity_count
                            };
                            return Iteration::Candidate(neighbor_candidate);
                        }
                        (None, None) => {
                            // Neither owner can take the element. Both are
                            // given up so later elements retry later owners.
                            owner_cursors[list_index].next = if neighbor > cursor {
                                neighbor + 1
                            } else {
                                entity_count
                            };
                            progressed = true;
                            continue;
                        }
                    }
                }
            }
        }
    }
    if completed || progressed {
        Iteration::CompletedOnly
    } else {
        Iteration::None
    }
}
