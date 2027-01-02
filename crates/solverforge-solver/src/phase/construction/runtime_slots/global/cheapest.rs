use super::*;

#[cfg(test)]
mod tests;

pub(super) fn cheapest_iteration<'a, S, V, DM, IDM, D, ProgressCb>(
    providers: &'a ProviderStorage<S, V, DM, IDM>,
    list_slots: &mut [FrozenRuntimeListConstructionSlot<'_, S, V, DM, IDM>],
    slot_order: &[ScalarOrMixedSlotOrder],
    value_limit: Option<usize>,
    obligation: ConstructionObligation,
    phase_scope: &mut PhaseScope<'_, '_, S, D, ProgressCb>,
) -> Iteration<'a, S>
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
    let mut global = None;
    let mut completed = false;
    let mut values = super::super::placement::Values::default();
    'slots: for entry in slot_order {
        match *entry {
            ScalarOrMixedSlotOrder::Scalar {
                construction_slot_index,
            } => {
                let slot = providers.slot(construction_slot_index);
                for entity_index in
                    0..slot.entity_count(phase_scope.score_director().working_solution())
                {
                    if phase_scope
                        .solver_scope_mut()
                        .should_terminate_construction()
                    {
                        break 'slots;
                    }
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
                    let Some(()) = candidate_values(
                        slot,
                        entity_index,
                        value_limit,
                        None,
                        phase_scope,
                        &mut values,
                    ) else {
                        break 'slots;
                    };
                    let baseline = (!values.is_empty()
                        && keep_current_allowed(slot.allows_unassigned(), obligation))
                    .then(|| phase_scope.calculate_score());
                    let mut best = None;
                    for (value_index, value) in values.by_ref().enumerate() {
                        if phase_scope
                            .solver_scope_mut()
                            .should_terminate_construction()
                        {
                            break;
                        }
                        let move_ = RuntimeScalarConstructionMove::new(slot, entity_index, value);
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
                        let candidate = Candidate::Scalar {
                            move_,

                            score,
                            order: [construction_slot_index, entity_index, value_index, 0],
                            trace,
                        };
                        replace_best(&mut best, candidate, phase_scope);
                    }
                    match best {
                        Some(candidate)
                            if baseline.is_none_or(|baseline| candidate.score() >= baseline) =>
                        {
                            replace_best(&mut global, candidate, phase_scope);
                            continue;
                        }
                        Some(candidate) => {
                            candidate.ignore(phase_scope);
                            if phase_scope
                                .solver_scope_mut()
                                .should_terminate_construction()
                            {
                                break 'slots;
                            }
                            complete_scalar(slot_id, true, phase_scope);
                        }
                        None if slot.allows_unassigned()
                            && !phase_scope
                                .solver_scope_mut()
                                .should_terminate_construction() =>
                        {
                            complete_scalar(slot_id, false, phase_scope);
                        }
                        None => continue,
                    }
                    completed = true;
                    // Keeping a row consumes a step. An earlier trial cannot
                    // spend that same step a second time on a global winner.
                    if phase_scope
                        .solver_scope_mut()
                        .should_terminate_construction()
                    {
                        if let Some(candidate) = global {
                            candidate.ignore(phase_scope);
                        }
                        return Iteration::CompletedOnly;
                    }
                }
            }
            ScalarOrMixedSlotOrder::List {
                list_index,
                construction_slot_index,
            } => {
                let list = list_slots
                    .get_mut(list_index)
                    .expect("frozen global list slot");
                for i in 0..list.unassigned.len() {
                    if phase_scope
                        .solver_scope_mut()
                        .should_terminate_construction()
                    {
                        break 'slots;
                    }
                    let source_index = list.unassigned[i];
                    let element = list.source_index.element(source_index);
                    let element_id = crate::phase::construction::ConstructionListElementId::new(
                        construction_slot_index,
                        source_index,
                    );
                    if phase_scope
                        .solver_scope()
                        .is_list_element_completed(element_id)
                    {
                        continue;
                    }
                    let mut best = None;
                    let mut candidate_index = 0;
                    let owner_restriction = list
                        .slot
                        .element_owner(phase_scope.score_director().working_solution(), element);
                    let entity_count = list
                        .slot
                        .entity_count(phase_scope.score_director().working_solution());
                    let owner_restriction = owner_restriction
                        .map(|owner| {
                            list_placement::OwnerRestriction::from_hook_owner(owner, entity_count)
                        })
                        .unwrap_or(list_placement::OwnerRestriction::Invalid);
                    'owners: for entity_index in owner_restriction.candidates(entity_count) {
                        let len = list.slot.list_len(
                            phase_scope.score_director().working_solution(),
                            entity_index,
                        );
                        for position in 0..=len {
                            if phase_scope
                                .solver_scope_mut()
                                .should_terminate_construction()
                            {
                                break 'owners;
                            }
                            let move_ = Insertion {
                                source_index,
                                entity_index,
                                position,
                            };
                            let view = list.view(&move_);
                            let Some((trace, started)) = begin_candidate(
                                &view,
                                candidate_index,
                                CandidateTraceConstructionTarget {
                                    descriptor_index: list.slot.descriptor_index(),
                                    entity_index,
                                },
                                phase_scope,
                            ) else {
                                candidate_index += 1;
                                continue;
                            };
                            candidate_index += 1;
                            let director = phase_scope.score_director_mut();
                            let state = director.snapshot_score_state();
                            list.insert(&move_, director);
                            let score = director.calculate_score();
                            list.undo(&move_, director);
                            director.restore_score_state(state);
                            finish_trial(phase_scope, trace, started);
                            replace_best(
                                &mut best,
                                Candidate::List {
                                    list_index,
                                    move_,
                                    score,
                                    order: [
                                        construction_slot_index,
                                        source_index,
                                        entity_index,
                                        position,
                                    ],
                                    trace,
                                },
                                phase_scope,
                            );
                        }
                    }
                    if let Some(candidate) = best {
                        replace_best(&mut global, candidate, phase_scope);
                    } else if !phase_scope
                        .solver_scope_mut()
                        .should_terminate_construction()
                    {
                        phase_scope
                            .solver_scope_mut()
                            .mark_list_element_completed(element_id);
                        completed = true;
                    }
                }
            }
        }
    }
    if let Some(candidate) = global {
        Iteration::Candidate(candidate)
    } else if completed {
        Iteration::CompletedOnly
    } else {
        Iteration::None
    }
}
