//! Score-trial and selection primitives for canonical regret insertion.

use std::time::Instant;

use solverforge_core::domain::PlanningSolution;
use solverforge_scoring::Director;

use super::{candidate_entities, RegretAccess, RegretEvaluation, RegretValue};
use crate::builder::context::SourceElement;
use crate::phase::construction::record_construction_candidate;
use crate::scope::{PhaseScope, ProgressCallback, StepControlPolicy};
use crate::stats::{
    CandidateTraceConstructionTarget, CandidateTraceDisposition, CandidateTracePullToken,
    CandidateTraceSource,
};

pub(super) fn eval_insertion<S, A, D, BestCb>(
    access: &A,
    element: A::Element,
    entity_index: usize,
    position: usize,
    phase_scope: &mut PhaseScope<'_, '_, S, D, BestCb>,
) -> (S::Score, A::Element)
where
    S: PlanningSolution,
    A: RegretAccess<S>,
    D: Director<S>,
    BestCb: ProgressCallback<S>,
{
    let evaluation_started = Instant::now();
    let descriptor_index = access.descriptor_index();
    let score_state = phase_scope.score_director().snapshot_score_state();
    phase_scope
        .score_director_mut()
        .before_variable_changed(descriptor_index, entity_index);
    access.insert_element(
        phase_scope.score_director_mut().working_solution_mut(),
        entity_index,
        position,
        element,
    );
    phase_scope
        .score_director_mut()
        .after_variable_changed(descriptor_index, entity_index);
    let score = phase_scope.score_director_mut().calculate_score();
    phase_scope
        .score_director_mut()
        .before_variable_changed(descriptor_index, entity_index);
    let removed = access
        .remove_element(
            phase_scope.score_director_mut().working_solution_mut(),
            entity_index,
            position,
        )
        .expect("regret trial removal must return the inserted element");
    phase_scope
        .score_director_mut()
        .after_variable_changed(descriptor_index, entity_index);
    phase_scope
        .score_director_mut()
        .restore_score_state(score_state);
    phase_scope.record_score_calculation();
    record_construction_candidate(
        phase_scope,
        std::time::Duration::ZERO,
        evaluation_started.elapsed(),
    );
    (score, removed)
}

pub(super) fn apply_insertion<S, A, D>(
    access: &A,
    element: A::Element,
    entity_index: usize,
    position: usize,
    score_director: &mut D,
) where
    S: PlanningSolution,
    A: RegretAccess<S>,
    D: Director<S>,
{
    let descriptor_index = access.descriptor_index();
    score_director.before_variable_changed(descriptor_index, entity_index);
    access.insert_element(
        score_director.working_solution_mut(),
        entity_index,
        position,
        element,
    );
    score_director.after_variable_changed(descriptor_index, entity_index);
}

pub(super) fn record_insertion_trial<S, A, D, BestCb>(
    access: &A,
    phase_scope: &mut PhaseScope<'_, '_, S, D, BestCb>,
    source: CandidateTraceSource,
    candidate_index: usize,
    entry: &SourceElement<'_, A::Element>,
    entity_index: usize,
    insertion_index: usize,
) -> Option<CandidateTracePullToken>
where
    S: PlanningSolution,
    A: RegretAccess<S>,
    D: Director<S>,
    BestCb: ProgressCallback<S>,
{
    let descriptor_index = access.descriptor_index();
    phase_scope.record_candidate_operation(
        source,
        None,
        candidate_index,
        Some(CandidateTraceConstructionTarget {
            descriptor_index,
            entity_index,
        }),
        descriptor_index,
        "list_insertion_trial",
        [
            entry.source_index as u64,
            entity_index as u64,
            insertion_index as u64,
        ],
    )
}

pub(super) fn evaluate_regret<S, A, D, BestCb>(
    access: &A,
    entry: &SourceElement<'_, A::Element>,
    entity_count: usize,
    control_policy: StepControlPolicy,
    phase_scope: &mut PhaseScope<'_, '_, S, D, BestCb>,
) -> RegretEvaluation<(
    RegretValue<S::Score>,
    usize,
    usize,
    S::Score,
    Option<CandidateTracePullToken>,
    A::Element,
)>
where
    S: PlanningSolution,
    A: RegretAccess<S>,
    D: Director<S>,
    BestCb: ProgressCallback<S>,
{
    let mut best: Option<(usize, usize, S::Score, Option<CandidateTracePullToken>)> = None;
    let mut second_best: Option<S::Score> = None;
    let restriction = access.owner_restriction(
        phase_scope.score_director().working_solution(),
        entity_count,
        entry.element,
    );
    // One transfer per element per evaluation pass: the trial evaluation
    // cycles this owned element instead of cloning it per trial.
    let mut element = None;
    for entity_index in candidate_entities(restriction, entity_count) {
        if S::HAS_PINNED_ENTITIES
            && control_policy.should_terminate_construction(phase_scope.solver_scope_mut())
        {
            if let Some((_, _, _, Some(token))) = best.take() {
                phase_scope.record_candidate_trace_disposition(
                    token,
                    CandidateTraceDisposition::ForagerIgnored,
                );
            }
            return RegretEvaluation::Interrupted;
        }
        if crate::pinning::entity_is_pinned(
            phase_scope.score_director(),
            access.descriptor_index(),
            entity_index,
        ) {
            continue;
        }
        let len = access.list_len(
            phase_scope.score_director().working_solution(),
            entity_index,
        );
        for position in 0..=len {
            if control_policy.should_terminate_construction(phase_scope.solver_scope_mut()) {
                if let Some((_, _, _, Some(token))) = best.take() {
                    phase_scope.record_candidate_trace_disposition(
                        token,
                        CandidateTraceDisposition::ForagerIgnored,
                    );
                }
                return RegretEvaluation::Interrupted;
            }
            let trace_token = record_insertion_trial(
                access,
                phase_scope,
                CandidateTraceSource::ListRegretInsertionTrial,
                position,
                entry,
                entity_index,
                position,
            );
            let (score, returned) = eval_insertion(
                access,
                element.take().unwrap_or_else(|| entry.element.clone()),
                entity_index,
                position,
                phase_scope,
            );
            element = Some(returned);
            if let Some(token) = trace_token {
                phase_scope.record_candidate_trace_disposition(
                    token,
                    CandidateTraceDisposition::Evaluated,
                );
            }
            match best {
                None => best = Some((entity_index, position, score, trace_token)),
                Some((_, _, best_score, _)) if score > best_score => {
                    if let Some((_, _, _, Some(token))) = best.take() {
                        phase_scope.record_candidate_trace_disposition(
                            token,
                            CandidateTraceDisposition::ForagerIgnored,
                        );
                    }
                    second_best = Some(best_score);
                    best = Some((entity_index, position, score, trace_token));
                }
                Some(_) => match second_best {
                    None => second_best = Some(score),
                    Some(existing_second) if score > existing_second => second_best = Some(score),
                    Some(_) => {}
                },
            }
            if !matches!(best, Some((best_entity, best_position, _, _)) if best_entity == entity_index && best_position == position)
            {
                if let Some(token) = trace_token {
                    phase_scope.record_candidate_trace_disposition(
                        token,
                        CandidateTraceDisposition::ForagerIgnored,
                    );
                }
            }
        }
    }

    let Some((entity_index, position, best_score, trace_token)) = best else {
        return RegretEvaluation::Complete(None);
    };
    let regret = RegretValue::new(best_score, second_best);
    RegretEvaluation::Complete(Some((
        regret,
        entity_index,
        position,
        best_score,
        trace_token,
        element.expect("a scored insertion owns its trial element"),
    )))
}

pub(super) fn evaluate_owner_regret<S, A, D, BestCb>(
    access: &A,
    entry: &SourceElement<'_, A::Element>,
    owner_index: usize,
    control_policy: StepControlPolicy,
    phase_scope: &mut PhaseScope<'_, '_, S, D, BestCb>,
) -> RegretEvaluation<(
    RegretValue<S::Score>,
    usize,
    S::Score,
    Option<CandidateTracePullToken>,
    A::Element,
)>
where
    S: PlanningSolution,
    A: RegretAccess<S>,
    D: Director<S>,
    BestCb: ProgressCallback<S>,
{
    if S::HAS_PINNED_ENTITIES
        && control_policy.should_terminate_construction(phase_scope.solver_scope_mut())
    {
        return RegretEvaluation::Interrupted;
    }
    if crate::pinning::entity_is_pinned(
        phase_scope.score_director(),
        access.descriptor_index(),
        owner_index,
    ) {
        return RegretEvaluation::Complete(None);
    }
    let len = access.list_len(phase_scope.score_director().working_solution(), owner_index);
    let mut best: Option<(usize, S::Score, Option<CandidateTracePullToken>)> = None;
    let mut second_best: Option<S::Score> = None;
    let mut element = None;
    for position in 0..=len {
        if control_policy.should_terminate_construction(phase_scope.solver_scope_mut()) {
            if let Some((_, _, Some(token))) = best.take() {
                phase_scope.record_candidate_trace_disposition(
                    token,
                    CandidateTraceDisposition::ForagerIgnored,
                );
            }
            return RegretEvaluation::Interrupted;
        }
        let trace_token = record_insertion_trial(
            access,
            phase_scope,
            CandidateTraceSource::ListRegretInsertionTrial,
            position,
            entry,
            owner_index,
            position,
        );
        let (score, returned) = eval_insertion(
            access,
            element.take().unwrap_or_else(|| entry.element.clone()),
            owner_index,
            position,
            phase_scope,
        );
        element = Some(returned);
        if let Some(token) = trace_token {
            phase_scope
                .record_candidate_trace_disposition(token, CandidateTraceDisposition::Evaluated);
        }
        match best {
            None => best = Some((position, score, trace_token)),
            Some((_, best_score, _)) if score > best_score => {
                if let Some((_, _, Some(token))) = best.take() {
                    phase_scope.record_candidate_trace_disposition(
                        token,
                        CandidateTraceDisposition::ForagerIgnored,
                    );
                }
                second_best = Some(best_score);
                best = Some((position, score, trace_token));
            }
            Some(_) => match second_best {
                None => second_best = Some(score),
                Some(existing_second) if score > existing_second => second_best = Some(score),
                Some(_) => {}
            },
        }
        if !matches!(best, Some((best_position, _, _)) if best_position == position) {
            if let Some(token) = trace_token {
                phase_scope.record_candidate_trace_disposition(
                    token,
                    CandidateTraceDisposition::ForagerIgnored,
                );
            }
        }
    }

    let Some((position, best_score, trace_token)) = best else {
        return RegretEvaluation::Complete(None);
    };
    let regret = RegretValue::new(best_score, second_best);
    RegretEvaluation::Complete(Some((
        regret,
        position,
        best_score,
        trace_token,
        element.expect("a scored insertion owns its trial element"),
    )))
}
