use std::time::Instant;

use rand::RngExt;
use solverforge_config::ScoreTieBreak;
use solverforge_core::domain::PlanningSolution;
use solverforge_scoring::Director;
use tracing::info;

use crate::heuristic::r#move::list_kernel::RuinUndo;
use crate::heuristic::r#move::Move;
use crate::heuristic::selector::move_selector::{
    CandidateId, MoveStreamContext, ResourceMoveCursor,
};
use crate::phase::control::{
    settle_search_interrupt, should_interrupt_after_step, should_interrupt_before_candidate,
    should_interrupt_before_evaluation, StepInterrupt,
};
use crate::phase::localsearch::evaluation::{
    account_trial, pull_candidate, record_evaluated_move, trial_on_demand, CandidateEvaluation,
};
use crate::phase::localsearch::forager::reservoir_pick;
use crate::phase::localsearch::phase::candidate_selector_label;
use crate::phase::localsearch::step_source::StepSource;
use crate::phase::localsearch::vnd::telemetry::VndProgress;
use crate::phase::localsearch::CursorResources;
use crate::scope::{PhaseScope, ProgressCallback, SolverScope, StepScope};
use crate::stats::{
    format_duration, whole_units_per_second, CandidateTraceDisposition, CandidateTracePullToken,
    CandidateTraceSource,
};
use std::borrow::BorrowMut;

/// Borrows the active neighborhood and shared resources through winner replay,
/// returning both before the next neighborhood opens.
///
/// `score_tie_break` chooses among equally scored best improving moves of a
/// neighborhood: `Random` by seeded reservoir selection from the step's seed,
/// `First` the first one.
pub(crate) fn solve_vnd_with_resources<S, D, ProgressCb, Tag, Source, R>(
    neighborhoods: &mut [Source],
    resources: &mut R,
    step_limit: Option<u64>,
    score_tie_break: ScoreTieBreak,
    solver_scope: &mut SolverScope<'_, S, D, ProgressCb>,
) where
    S: PlanningSolution,
    D: Director<S>,
    ProgressCb: ProgressCallback<S>,
    Source: StepSource<S, Tag, R>,
{
    let phase_name = "Variable Neighborhood Descent";
    let mut phase_scope = PhaseScope::with_phase_type(solver_scope, 0, phase_name);
    let phase_index = phase_scope.phase_index();
    let mut current_score = phase_scope.calculate_score();
    let mut progress = VndProgress::new();
    let mut k = 0usize;

    info!(
        event = "phase_start",
        phase = phase_name,
        phase_index = phase_index,
        score = %current_score,
    );
    phase_scope.report_progress();

    while k < neighborhoods.len() {
        if phase_scope.solver_scope_mut().should_terminate() {
            break;
        }

        if let Some(limit) = step_limit {
            if phase_scope.step_count() >= limit {
                break;
            }
        }

        let mut step_scope = StepScope::new(&mut phase_scope);
        let step_seed = step_scope
            .phase_scope_mut()
            .solver_scope_mut()
            .rng()
            .random::<u64>();
        let stream_context = MoveStreamContext::new(step_scope.step_index(), step_seed, None)
            .at_generation(
                step_scope
                    .phase_scope()
                    .solver_scope()
                    .working_solution_generation(),
            )
            .with_move_signatures(false);
        let mut storage = Source::Storage::default();
        let (mut cursor, mut step_resources) = neighborhoods[k].open_step(
            resources,
            &mut storage,
            step_scope.score_director(),
            stream_context,
        );

        let (search, repair) = find_best_improving_move(
            &mut cursor,
            step_resources.borrow_mut(),
            &mut step_scope,
            &current_score,
            &mut progress,
            TieBreak::new(score_tie_break, step_seed),
        );
        step_resources
            .borrow_mut()
            .flush_step_telemetry(step_scope.phase_scope_mut().stats_mut());
        match search {
            MoveSearchResult::Found(
                selected_index,
                selected_score,
                selector_index,
                selected_trace_token,
            ) => {
                if let Some(token) = selected_trace_token {
                    step_scope
                        .phase_scope_mut()
                        .record_candidate_trace_disposition(
                            token,
                            CandidateTraceDisposition::Selected,
                        );
                }
                cursor
                    .candidate(selected_index)
                    .expect("selected VND candidate id must remain borrowable until commit");
                step_scope.apply_committed_change(|score_director| {
                    if let Some(steps) = repair {
                        let winner = cursor.take_candidate(selected_index);
                        Source::Cursor::replay(&winner, &steps, score_director);
                    } else {
                        cursor.apply_owned_candidate(selected_index, score_director);
                    }
                });
                if let Some(token) = selected_trace_token {
                    step_scope
                        .phase_scope_mut()
                        .record_candidate_trace_disposition(
                            token,
                            CandidateTraceDisposition::Applied,
                        );
                }
                if let Some(selector_index) = selector_index {
                    step_scope
                        .phase_scope_mut()
                        .record_selector_move_accepted(selector_index);
                    step_scope
                        .phase_scope_mut()
                        .record_selector_move_applied(selector_index);
                } else {
                    step_scope.phase_scope_mut().record_move_accepted();
                    step_scope.phase_scope_mut().record_move_applied();
                }
                step_scope.set_step_score(selected_score);
                current_score = selected_score;
                step_scope.phase_scope_mut().update_best_solution();
                step_scope.complete();
                k = 0;
            }
            MoveSearchResult::NotFound => {
                step_scope.complete();
                k += 1;
            }
            MoveSearchResult::Interrupted => match settle_search_interrupt(&mut step_scope) {
                StepInterrupt::Restart => continue,
                StepInterrupt::TerminatePhase => break,
            },
        }
    }

    phase_scope.report_progress();
    let duration = phase_scope.elapsed();
    let steps = phase_scope.step_count();
    let speed = whole_units_per_second(progress.moves_evaluated(), duration);
    let stats = phase_scope.stats();
    info!(
        event = "phase_end",
        phase = phase_name,
        phase_index = phase_index,
        duration = %format_duration(duration),
        steps = steps,
        moves_generated = stats.moves_generated,
        moves_evaluated = stats.moves_evaluated,
        moves_accepted = stats.moves_accepted,
        moves_score_improving = stats.moves_score_improving(),
        moves_applied_improving = stats.moves_applied_improving(),
        score_calculations = stats.score_calculations,
        generation_time = %format_duration(stats.generation_time()),
        evaluation_time = %format_duration(stats.evaluation_time()),
        speed = speed,
        score = %current_score,
    );
}

enum MoveSearchResult<Sc> {
    Found(
        CandidateId,
        Sc,
        Option<usize>,
        Option<CandidateTracePullToken>,
    ),
    NotFound,
    Interrupted,
}

#[allow(clippy::drop_non_drop)]
fn find_best_improving_move<S, D, ProgressCb, M, C, Resources>(
    cursor: &mut C,
    resources: &mut Resources,
    step_scope: &mut StepScope<'_, '_, '_, S, D, ProgressCb>,
    current_score: &S::Score,
    progress: &mut VndProgress,
    mut ties: TieBreak,
) -> (MoveSearchResult<S::Score>, Option<RuinUndo>)
where
    S: PlanningSolution,
    D: Director<S>,
    ProgressCb: ProgressCallback<S>,
    M: Move<S>,
    C: ResourceMoveCursor<S, M, Resources>,
{
    let mut best: Option<(CandidateId, S::Score, Option<CandidateTracePullToken>)> = None;
    let mut repair = None;
    let mut stopped = false;
    loop {
        if should_interrupt_before_candidate(step_scope) {
            stopped = true;
            break;
        }
        let generation_started = Instant::now();
        let (candidate, interrupted) = pull_candidate(cursor, resources, step_scope, &mut ());
        if interrupted {
            stopped = true;
            break;
        }
        let Some(candidate_index) = candidate else {
            break;
        };
        let generation_elapsed = generation_started.elapsed();
        let mov = cursor
            .candidate(candidate_index)
            .expect("discovered candidate id must remain borrowable");
        let selector_index = cursor.selector_index(candidate_index);
        let trace_token = step_scope.phase_scope_mut().record_candidate_pull(
            CandidateTraceSource::VariableNeighborhoodDescent,
            selector_index,
            candidate_index.index(),
            None,
            &mov,
        );
        if let Some(selector_index) = selector_index {
            step_scope
                .phase_scope_mut()
                .record_selector_generated_move_lazy(
                    selector_index,
                    || candidate_selector_label(&mov),
                    generation_elapsed,
                );
        } else {
            step_scope
                .phase_scope_mut()
                .record_generated_move(generation_elapsed);
        }
        progress.record_generated();

        if should_interrupt_before_evaluation(step_scope) {
            if let Some(token) = trace_token {
                step_scope
                    .phase_scope_mut()
                    .record_candidate_trace_disposition(
                        token,
                        CandidateTraceDisposition::InterruptedBeforeEvaluation,
                    );
            }
            stopped = true;
            break;
        }
        let evaluation_started = Instant::now();
        let (outcome, record) =
            trial_on_demand::<_, _, _, _, C, Resources>(&mov, step_scope, *current_score);
        step_scope
            .phase_scope_mut()
            .solver_scope_mut()
            .record_inner_scores(record.scores);
        let move_score = match account_trial(
            &mov,
            step_scope,
            *current_score,
            selector_index,
            evaluation_started.elapsed(),
            outcome,
        ) {
            CandidateEvaluation::Interrupted { .. } => {
                if let Some(token) = trace_token {
                    step_scope
                        .phase_scope_mut()
                        .record_candidate_trace_disposition(
                            token,
                            CandidateTraceDisposition::InterruptedBeforeEvaluation,
                        );
                }
                stopped = true;
                break;
            }
            CandidateEvaluation::Scored(score) => {
                if let Some(token) = trace_token {
                    step_scope
                        .phase_scope_mut()
                        .record_candidate_trace_disposition(
                            token,
                            CandidateTraceDisposition::Evaluated,
                        );
                }
                score
            }
            CandidateEvaluation::NotDoable(_) => {
                if let Some(token) = trace_token {
                    let phase_scope = step_scope.phase_scope_mut();
                    phase_scope.record_candidate_trace_disposition(
                        token,
                        CandidateTraceDisposition::Evaluated,
                    );
                    phase_scope.record_candidate_trace_disposition(
                        token,
                        CandidateTraceDisposition::NotDoable,
                    );
                }
                progress.record_evaluated();
                progress.maybe_report(step_scope);
                drop(mov);
                assert!(cursor.release_candidate(candidate_index));
                continue;
            }
            CandidateEvaluation::RejectedByHardImprovement(_) => {
                if let Some(token) = trace_token {
                    let phase_scope = step_scope.phase_scope_mut();
                    phase_scope.record_candidate_trace_disposition(
                        token,
                        CandidateTraceDisposition::Evaluated,
                    );
                    phase_scope.record_candidate_trace_disposition(
                        token,
                        CandidateTraceDisposition::RejectedByHardImprovement,
                    );
                }
                progress.record_evaluated();
                progress.maybe_report(step_scope);
                drop(mov);
                assert!(cursor.release_candidate(candidate_index));
                continue;
            }
            CandidateEvaluation::RejectedByScoreImprovement(_) => {
                if let Some(token) = trace_token {
                    let phase_scope = step_scope.phase_scope_mut();
                    phase_scope.record_candidate_trace_disposition(
                        token,
                        CandidateTraceDisposition::Evaluated,
                    );
                    phase_scope.record_candidate_trace_disposition(
                        token,
                        CandidateTraceDisposition::RejectedByScoreImprovement,
                    );
                }
                progress.record_evaluated();
                progress.maybe_report(step_scope);
                drop(mov);
                assert!(cursor.release_candidate(candidate_index));
                continue;
            }
        };

        record_evaluated_move(step_scope, selector_index, evaluation_started);
        progress.record_evaluated();
        progress.maybe_report(step_scope);

        if move_score > *current_score {
            let replaces_best = match &best {
                Some((_, best_score, _)) => ties.replaces(move_score.cmp(best_score)),
                None => {
                    ties.first();
                    false
                }
            };
            match &best {
                Some(_) if replaces_best => {
                    let (previous_best, _, previous_token) = best
                        .take()
                        .expect("VND best candidate must exist before replacement");
                    drop(mov);
                    assert!(cursor.release_candidate(previous_best));
                    if let Some(token) = previous_token {
                        step_scope
                            .phase_scope_mut()
                            .record_candidate_trace_disposition(
                                token,
                                CandidateTraceDisposition::ForagerIgnored,
                            );
                    }
                    repair = record.placements;
                    best = Some((candidate_index, move_score, trace_token));
                }
                None => {
                    repair = record.placements;
                    best = Some((candidate_index, move_score, trace_token));
                }
                _ => {
                    drop(mov);
                    assert!(cursor.release_candidate(candidate_index));
                    if let Some(token) = trace_token {
                        step_scope
                            .phase_scope_mut()
                            .record_candidate_trace_disposition(
                                token,
                                CandidateTraceDisposition::ForagerIgnored,
                            );
                    }
                }
            }
        } else {
            drop(mov);
            assert!(cursor.release_candidate(candidate_index));
            if let Some(token) = trace_token {
                step_scope
                    .phase_scope_mut()
                    .record_candidate_trace_disposition(
                        token,
                        CandidateTraceDisposition::ForagerIgnored,
                    );
            }
        }
    }

    if stopped || should_interrupt_after_step(step_scope) {
        if let Some((_, _, Some(token))) = best.take() {
            step_scope
                .phase_scope_mut()
                .record_candidate_trace_disposition(
                    token,
                    CandidateTraceDisposition::ForagerIgnored,
                );
        }
        return (MoveSearchResult::Interrupted, None);
    }

    match best {
        Some((index, score, token)) => {
            let selector_index = cursor.selector_index(index);
            (
                MoveSearchResult::Found(index, score, selector_index, token),
                repair,
            )
        }
        None => (MoveSearchResult::NotFound, None),
    }
}

/// Tie state of one VND step: how many equally scored best improving moves
/// were seen, and whether a later one may replace the current best.
struct TieBreak {
    random: bool,
    step_seed: u64,
    equal_count: u64,
}

impl TieBreak {
    fn new(score_tie_break: ScoreTieBreak, step_seed: u64) -> Self {
        Self {
            random: matches!(score_tie_break, ScoreTieBreak::Random),
            step_seed,
            equal_count: 0,
        }
    }

    /// Records the first improving move of the step.
    fn first(&mut self) {
        self.equal_count = 1;
    }

    /// Whether an improving move comparing `ordering` to the current best
    /// replaces it: a better one always does, an equal one by seeded
    /// reservoir selection under `Random`.
    fn replaces(&mut self, ordering: std::cmp::Ordering) -> bool {
        match ordering {
            std::cmp::Ordering::Greater => {
                self.equal_count = 1;
                true
            }
            std::cmp::Ordering::Equal => {
                self.equal_count += 1;
                self.random && reservoir_pick(self.step_seed, self.equal_count)
            }
            std::cmp::Ordering::Less => false,
        }
    }
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
