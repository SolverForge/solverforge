use std::time::Instant;

use crate::list_placement;

use solverforge_config::{
    ConstructionHeuristicConfig, ConstructionHeuristicType, ConstructionObligation,
};
use solverforge_core::domain::PlanningSolution;
use solverforge_core::score::Score;
use solverforge_scoring::Director;

use crate::builder::context::list_access::ListAccess;

use crate::builder::context::{scalar_access::ScalarSlotRef, ProviderStorage};
use crate::heuristic::r#move::Move;
use crate::phase::construction::decision::{is_first_fit_improvement, keep_current_allowed};
use crate::phase::construction::evaluation::evaluate_trial_move;
use crate::phase::construction::{record_construction_candidate, run_construction_phase};
use crate::scope::{PhaseScope, ProgressCallback, SolverScope, StepScope};
use crate::stats::{
    CandidateTraceConstructionTarget, CandidateTraceDisposition, CandidateTracePullToken,
    CandidateTraceSource,
};

use super::moves::{Insertion, RuntimeScalarConstructionMove};
use super::{FrozenRuntimeListConstructionSlot, ScalarOrMixedSlotOrder};

mod cheapest;
use cheapest::cheapest_iteration;

mod first_fit;
mod owners;
use first_fit::first_fit_iteration;

pub(super) fn solve_global_runtime_slot_scan<S, V, DM, IDM, D, ProgressCb>(
    config: &ConstructionHeuristicConfig,
    providers: &ProviderStorage<S, V, DM, IDM>,
    mut list_slots: Vec<FrozenRuntimeListConstructionSlot<'_, S, V, DM, IDM>>,
    slot_order: Vec<ScalarOrMixedSlotOrder>,
    solver_scope: &mut SolverScope<'_, S, D, ProgressCb>,
) -> bool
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
    assert!(
        matches!(
            config.construction_heuristic_type,
            ConstructionHeuristicType::FirstFit | ConstructionHeuristicType::CheapestInsertion
        ),
        "global runtime-slot construction supports only its declared first-fit or cheapest-insertion schedules"
    );
    run_construction_phase(solver_scope, 0, "Construction Heuristic", |phase_scope| {
        let previous_best_score = phase_scope.solver_scope().best_score().copied();
        let mut ran_step = false;
        let mut list_pass = None;
        if matches!(
            config.construction_heuristic_type,
            ConstructionHeuristicType::FirstFit
        ) {
            // First fit consumes declaration order from the back in constant time.
            // Blocked sources stay pending for the next committed revision.
            for list in &mut list_slots {
                list.unassigned.reverse();
            }
        }
        loop {
            if phase_scope
                .solver_scope_mut()
                .should_terminate_construction()
            {
                break;
            }
            let progress = match config.construction_heuristic_type {
                ConstructionHeuristicType::FirstFit => first_fit_iteration(
                    &mut list_pass,
                    providers,
                    &mut list_slots,
                    &slot_order,
                    config.value_candidate_limit,
                    config.construction_obligation,
                    phase_scope,
                ),
                ConstructionHeuristicType::CheapestInsertion => cheapest_iteration(
                    providers,
                    &mut list_slots,
                    &slot_order,
                    config.value_candidate_limit,
                    config.construction_obligation,
                    phase_scope,
                ),
                _ => unreachable!("global construction heuristic was validated above"),
            };
            match progress {
                Iteration::None => break,
                Iteration::CompletedOnly => ran_step = true,
                Iteration::Candidate(candidate) => {
                    if discard_trial(phase_scope.solver_scope_mut()) {
                        candidate.ignore(phase_scope);
                        break;
                    }
                    ran_step = true;
                    commit(candidate, &mut list_slots, phase_scope);
                }
            }
        }
        if ran_step {
            phase_scope.update_best_solution();
            if phase_scope.solver_scope().current_score() == previous_best_score.as_ref() {
                phase_scope.promote_current_solution_on_score_tie();
            }
        }
        ran_step
    })
}

// An exact evaluation allowance still permits committing the scored winner.
fn discard_trial<S: PlanningSolution, D: Director<S>, C: ProgressCallback<S>>(
    scope: &mut SolverScope<'_, S, D, C>,
) -> bool {
    if scope.is_terminate_early() {
        scope.mark_cancelled();
        return true;
    }
    scope.yielded_to_parent()
}

enum Iteration<'a, S>
where
    S: PlanningSolution,
{
    None,
    CompletedOnly,
    Candidate(Candidate<'a, S>),
}

enum Candidate<'a, S>
where
    S: PlanningSolution,
{
    Scalar {
        move_: RuntimeScalarConstructionMove<'a, S>,
        score: S::Score,
        order: [usize; 4],
        trace: Option<CandidateTracePullToken>,
    },
    List {
        list_index: usize,
        move_: Insertion,
        score: S::Score,
        order: [usize; 4],
        trace: Option<CandidateTracePullToken>,
    },
}

impl<S> Candidate<'_, S>
where
    S: PlanningSolution,
{
    fn score(&self) -> S::Score {
        match self {
            Self::Scalar { score, .. } | Self::List { score, .. } => *score,
        }
    }

    fn order(&self) -> [usize; 4] {
        match self {
            Self::Scalar { order, .. } | Self::List { order, .. } => *order,
        }
    }

    fn ignore<D, ProgressCb>(self, phase_scope: &mut PhaseScope<'_, '_, S, D, ProgressCb>)
    where
        D: Director<S>,
        ProgressCb: ProgressCallback<S>,
    {
        if let Some(token) = self.trace() {
            phase_scope.record_candidate_trace_disposition(
                token,
                CandidateTraceDisposition::ForagerIgnored,
            );
        }
    }

    fn trace(&self) -> Option<CandidateTracePullToken> {
        match self {
            Self::Scalar { trace, .. } | Self::List { trace, .. } => *trace,
        }
    }
}

fn candidate_values<S: PlanningSolution, D: Director<S>, ProgressCb: ProgressCallback<S>>(
    slot: ScalarSlotRef<'_, S>,
    entity: usize,
    limit: Option<usize>,
    first_fit: Option<ConstructionObligation>,
    phase_scope: &mut PhaseScope<'_, '_, S, D, ProgressCb>,
    values: &mut super::placement::Values,
) -> Option<()> {
    loop {
        let source = slot.construction_candidates(
            phase_scope.score_director().working_solution(),
            entity,
            limit,
        );
        let draws = if matches!(slot, ScalarSlotRef::Static(_))
            && !S::HAS_PINNED_ENTITIES
            && first_fit.is_some_and(|obligation| {
                !keep_current_allowed(slot.allows_unassigned(), obligation)
            }) {
            1
        } else {
            usize::MAX
        };
        if values
            .refill(source, draws, || {
                !matches!(
                    phase_scope.solver_scope().pending_control(),
                    crate::scope::PendingControl::Continue
                )
            })
            .is_some()
        {
            return Some(());
        }
        // A settled pause discards the partial snapshot, not this entity.
        if phase_scope
            .solver_scope_mut()
            .should_terminate_construction()
        {
            return None;
        }
    }
}

fn evaluate<S, D, ProgressCb, M>(
    move_: &M,
    candidate_index: usize,
    target: CandidateTraceConstructionTarget,
    phase_scope: &mut PhaseScope<'_, '_, S, D, ProgressCb>,
) -> Option<(S::Score, Option<CandidateTracePullToken>)>
where
    S: PlanningSolution,
    D: Director<S>,
    ProgressCb: ProgressCallback<S>,
    M: Move<S>,
{
    let (trace, started) = begin_candidate(move_, candidate_index, target, phase_scope)?;
    let score = evaluate_trial_move(phase_scope.score_director_mut(), move_);
    finish_trial(phase_scope, trace, started);
    Some((score, trace))
}

fn finish_trial<S: PlanningSolution, D: Director<S>, ProgressCb: ProgressCallback<S>>(
    phase_scope: &mut PhaseScope<'_, '_, S, D, ProgressCb>,
    trace: Option<CandidateTracePullToken>,
    started: Instant,
) {
    phase_scope.record_score_calculation();
    record_construction_candidate(phase_scope, std::time::Duration::ZERO, started.elapsed());
    if let Some(token) = trace {
        phase_scope.record_candidate_trace_disposition(token, CandidateTraceDisposition::Evaluated);
    }
}

fn begin_candidate<S, D, ProgressCb, M>(
    move_: &M,
    candidate_index: usize,
    target: CandidateTraceConstructionTarget,
    phase_scope: &mut PhaseScope<'_, '_, S, D, ProgressCb>,
) -> Option<(Option<CandidateTracePullToken>, Instant)>
where
    S: PlanningSolution,
    D: Director<S>,
    ProgressCb: ProgressCallback<S>,
    M: Move<S>,
{
    let trace = phase_scope.record_candidate_pull(
        CandidateTraceSource::Construction,
        None,
        candidate_index,
        Some(target),
        move_,
    );
    let started = Instant::now();
    if crate::pinning::move_changes_pinned(move_, phase_scope.score_director())
        || !move_.is_doable(phase_scope.score_director())
    {
        if let Some(token) = trace {
            phase_scope
                .record_candidate_trace_disposition(token, CandidateTraceDisposition::Evaluated);
            phase_scope
                .record_candidate_trace_disposition(token, CandidateTraceDisposition::NotDoable);
        }
        record_construction_candidate(phase_scope, std::time::Duration::ZERO, started.elapsed());
        return None;
    }
    Some((trace, started))
}

fn ignore<S, D, ProgressCb>(
    trace: Option<CandidateTracePullToken>,
    phase_scope: &mut PhaseScope<'_, '_, S, D, ProgressCb>,
) where
    S: PlanningSolution,
    D: Director<S>,
    ProgressCb: ProgressCallback<S>,
{
    if let Some(token) = trace {
        phase_scope
            .record_candidate_trace_disposition(token, CandidateTraceDisposition::ForagerIgnored);
    }
}

fn replace_best<'a, S, D, ProgressCb>(
    slot: &mut Option<Candidate<'a, S>>,
    candidate: Candidate<'a, S>,
    phase_scope: &mut PhaseScope<'_, '_, S, D, ProgressCb>,
) where
    S: PlanningSolution,
    D: Director<S>,
    ProgressCb: ProgressCallback<S>,
{
    let replaces = slot.as_ref().is_none_or(|current| {
        candidate.score() > current.score()
            || (candidate.score() == current.score() && candidate.order() < current.order())
    });
    if replaces {
        if let Some(previous) = slot.replace(candidate) {
            previous.ignore(phase_scope);
        }
    } else {
        candidate.ignore(phase_scope);
    }
}

fn complete_scalar<S, D, ProgressCb>(
    slot_id: crate::phase::construction::ConstructionSlotId,
    kept: bool,
    phase_scope: &mut PhaseScope<'_, '_, S, D, ProgressCb>,
) where
    S: PlanningSolution,
    S::Score: Copy,
    D: Director<S>,
    ProgressCb: ProgressCallback<S>,
{
    let mut step = StepScope::new(phase_scope);
    step.phase_scope_mut()
        .solver_scope_mut()
        .mark_scalar_slot_completed(slot_id);
    if kept {
        step.phase_scope_mut().record_construction_slot_kept();
    } else {
        step.phase_scope_mut().record_construction_slot_no_doable();
    }
    let score = step.calculate_score();
    step.set_step_score(score);
    step.complete();
}

fn commit<S, V, DM, IDM, D, ProgressCb>(
    candidate: Candidate<'_, S>,
    list_slots: &mut [FrozenRuntimeListConstructionSlot<'_, S, V, DM, IDM>],
    phase_scope: &mut PhaseScope<'_, '_, S, D, ProgressCb>,
) where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    S::Score: Copy,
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
    let score = candidate.score();
    match candidate {
        Candidate::Scalar { move_, trace, .. } => {
            if let Some(token) = trace {
                phase_scope
                    .record_candidate_trace_disposition(token, CandidateTraceDisposition::Selected);
            }
            let mut step = StepScope::new(phase_scope);
            step.phase_scope_mut().record_move_accepted();
            step.apply_committed_move(&move_);
            if let Some(token) = trace {
                step.phase_scope_mut()
                    .record_candidate_trace_disposition(token, CandidateTraceDisposition::Applied);
            }
            step.phase_scope_mut().record_move_applied();
            step.phase_scope_mut().record_construction_slot_assigned();
            step.phase_scope_mut()
                .solver_scope()
                .assert_score_consistent("global construction", score);
            step.set_step_score(score);
            step.complete();
        }
        Candidate::List {
            list_index,
            move_,
            trace,
            ..
        } => {
            if let Some(token) = trace {
                phase_scope
                    .record_candidate_trace_disposition(token, CandidateTraceDisposition::Selected);
            }
            let mut step = StepScope::new(phase_scope);
            step.phase_scope_mut().record_move_accepted();
            let list = &mut list_slots[list_index];
            step.apply_committed_change(|director| list.insert(&move_, director));
            let index = list
                .unassigned
                .binary_search(&move_.source_index)
                .expect("selected unassigned source");
            list.unassigned.remove(index);
            if let Some(token) = trace {
                step.phase_scope_mut()
                    .record_candidate_trace_disposition(token, CandidateTraceDisposition::Applied);
            }
            step.phase_scope_mut().record_move_applied();
            step.phase_scope_mut()
                .solver_scope()
                .assert_score_consistent("global construction", score);
            step.set_step_score(score);
            step.complete();
        }
    }
}
