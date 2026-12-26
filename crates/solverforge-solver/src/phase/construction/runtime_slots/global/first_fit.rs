use super::*;
use crate::phase::hard_delta::{hard_score_delta, HardScoreDelta};

pub(super) struct ListPass<V> {
    owners: owners::Owners,
    remaining: std::vec::IntoIter<SourceElement<RuntimeListElement<V>>>,
}

pub(super) fn first_fit_iteration<S, V, DM, IDM, D, ProgressCb>(
    pass: &mut Option<ListPass<V>>,
    scalar_slots: &[RuntimeScalarSlot<S>],
    list_slots: &[FrozenRuntimeListConstructionSlot<'_, S, V, DM, IDM>],
    slot_order: &[ScalarOrMixedSlotOrder],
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
    for (order_index, entry) in slot_order.iter().enumerate() {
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
                let solution = phase_scope.score_director().working_solution();
                let descriptor = list.slot.descriptor_index();
                let count = list.slot.entity_count(solution);
                let mut ordinary;
                let (mut owners, sources) = if matches!(&list.slot, crate::builder::context::RuntimeListSlot::Static {slot,..} if slot.generated.is_some())
                    && count > 1
                {
                    if pass.as_ref().is_some_and(|p| p.owners.slot > order_index) {
                        continue;
                    }
                    if pass.as_ref().is_none_or(|p| p.owners.slot != order_index) {
                        let keys = (0..count).flat_map(|owner| {
                            solution
                                .generated_list(descriptor, owner)
                                .expect("generated list")
                                .iter()
                                .copied()
                        });
                        let (sources, scratch) = list
                            .source_index
                            .unassigned_from_keys(keys)
                            .expect("validated generated lists");
                        if sources.is_empty() {
                            continue;
                        }
                        *pass = Some(ListPass {
                            owners: owners::Owners::bind(
                                solution,
                                order_index,
                                descriptor,
                                count,
                                scratch,
                            ),
                            remaining: sources.into_iter(),
                        });
                    }
                    let p = pass.as_mut().expect("bound list pass");
                    (Some(&mut p.owners), &mut p.remaining)
                } else {
                    ordinary = current_list_sources(list, solution).into_iter();
                    (None, &mut ordinary)
                };
                for source in sources {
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
                    let restriction = list
                        .slot
                        .element_owner(
                            phase_scope.score_director().working_solution(),
                            &source.element,
                        )
                        .map(|owner| {
                            list_placement::OwnerRestriction::from_hook_owner(owner, count)
                        })
                        .unwrap_or(list_placement::OwnerRestriction::Invalid);
                    let owner = match restriction {
                        list_placement::OwnerRestriction::Fixed(owner) => Some(owner),
                        list_placement::OwnerRestriction::Unrestricted => owners
                            .as_ref()
                            .map_or_else(|| (count != 0).then_some(0), |o| o.preferred()),
                        list_placement::OwnerRestriction::Invalid => None,
                    };
                    let Some(entity_index) = owner else {
                        phase_scope
                            .solver_scope_mut()
                            .mark_list_element_completed(element_id);
                        completed = true;
                        continue;
                    };
                    let alternate = owners
                        .as_ref()
                        .and_then(|o| o.alternate(entity_index))
                        .filter(|&o| restriction.allows(o));
                    let free = restriction == list_placement::OwnerRestriction::Unrestricted;
                    let baseline = phase_scope.solver_scope().current_score().copied();
                    let mut rejected = None;
                    let mut applied = None;
                    for (index, owner) in std::iter::once(entity_index).chain(alternate).enumerate()
                    {
                        let move_ = RuntimeListInsertionMove::new(
                            list.slot.clone(),
                            source.element.clone(),
                            source.source_index,
                            owner,
                            0,
                        );
                        let target = CandidateTraceConstructionTarget {
                            descriptor_index: descriptor,
                            entity_index: owner,
                        };
                        let Some((trace, started)) =
                            begin_candidate(&move_, index, target, phase_scope)
                        else {
                            // A pinned or otherwise rejected move spent an evaluation.
                            // A rejected alternate still owes the first insertion its commit.
                            if rejected.is_none()
                                && phase_scope
                                    .solver_scope_mut()
                                    .should_terminate_construction()
                            {
                                return Iteration::None;
                            }
                            continue;
                        };
                        let state = phase_scope.score_director().snapshot_score_state();
                        let undo = move_.do_move(phase_scope.score_director_mut());
                        let score = phase_scope.score_director_mut().calculate_score();
                        phase_scope.record_score_calculation();
                        record_construction_candidate(
                            phase_scope,
                            std::time::Duration::ZERO,
                            started.elapsed(),
                        );
                        if let Some(token) = trace {
                            phase_scope.record_candidate_trace_disposition(
                                token,
                                CandidateTraceDisposition::Evaluated,
                            );
                        }
                        if let Some((original, original_score, original_trace)) = rejected.take() {
                            if hard_score_delta(original_score, score)
                                != Some(HardScoreDelta::Improving)
                            {
                                move_.undo_move(phase_scope.score_director_mut(), undo);
                                phase_scope.score_director_mut().restore_score_state(state);
                                ignore(trace, phase_scope);
                                rejected = Some((original, original_score, original_trace));
                                break;
                            }
                            ignore(original_trace, phase_scope);
                            let length = phase_scope
                                .score_director()
                                .working_solution()
                                .generated_list(descriptor, entity_index)
                                .expect("generated owner")
                                .len();
                            if length > 0 {
                                owners.as_mut().expect("alternate owner").limit = Some(length);
                            }
                        } else if index == 0
                            && alternate.is_some()
                            && baseline.is_some_and(|before| {
                                match hard_score_delta(before, score) {
                                    Some(HardScoreDelta::Worse) => true,
                                    // Removing an unrouted penalty can cancel a new overload.
                                    Some(HardScoreDelta::Neutral) => !score.is_feasible(),
                                    _ => false,
                                }
                            })
                            && !phase_scope.solver_scope().work_should_stop()
                        {
                            move_.undo_move(phase_scope.score_director_mut(), undo);
                            phase_scope.score_director_mut().restore_score_state(state);
                            rejected = Some((move_, score, trace));
                            if phase_scope
                                .solver_scope_mut()
                                .should_terminate_construction()
                            {
                                break;
                            }
                            continue;
                        }
                        applied = Some((owner, score, trace));
                        break;
                    }
                    // A losing alternate leaves the director at the original baseline.
                    // Replay the first insertion, not its score calculation: the last
                    // allowed calculation may have been spent on the alternate.
                    if let Some((original, score, trace)) = rejected {
                        original.do_move(phase_scope.score_director_mut());
                        applied = Some((entity_index, score, trace));
                    }
                    if let Some((owner, score, trace)) = applied {
                        if let Some(o) = owners.as_mut() {
                            o.placed(
                                phase_scope.score_director().working_solution(),
                                descriptor,
                                owner,
                                free,
                            );
                        }
                        phase_scope.solver_scope_mut().finish_committed_mutation();
                        phase_scope
                            .solver_scope()
                            .assert_score_consistent("first fit", score);
                        if let Some(token) = trace {
                            phase_scope.record_candidate_trace_disposition(
                                token,
                                CandidateTraceDisposition::Selected,
                            );
                            phase_scope.record_candidate_trace_disposition(
                                token,
                                CandidateTraceDisposition::Applied,
                            );
                        }
                        phase_scope.record_move_accepted();
                        phase_scope.record_move_applied();
                        let mut step = StepScope::new(phase_scope);
                        step.set_step_score(score);
                        step.complete();
                        return Iteration::CompletedOnly;
                    }
                    phase_scope
                        .solver_scope_mut()
                        .mark_list_element_completed(element_id);
                    completed = true;
                }
            }
        }
    }
    if completed {
        Iteration::CompletedOnly
    } else {
        Iteration::None
    }
}
