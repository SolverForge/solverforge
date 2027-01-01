/// Construction heuristic phase that builds an initial solution.
///
/// This phase iterates over uninitialized entities and assigns values
/// to their planning variables using a greedy approach.
///
/// # Type Parameters
/// * `S` - The planning solution type
/// * `M` - The move type
/// * `P` - The entity placer type
/// * `Fo` - The forager type
pub(crate) struct ConstructionHeuristicPhase<S, M, P, Fo>
where
    S: PlanningSolution,
    M: Move<S>,
    P: EntityPlacer<S, M>,
    Fo: ConstructionForager<S, M>,
{
    placer: P,
    forager: Fo,
    construction_obligation: ConstructionObligation,
    _phantom: PhantomData<fn() -> (S, M)>,
}

impl<S, M, P, Fo> ConstructionHeuristicPhase<S, M, P, Fo>
where
    S: PlanningSolution,
    M: Move<S>,
    P: EntityPlacer<S, M>,
    Fo: ConstructionForager<S, M>,
{
    pub(crate) fn new(placer: P, forager: Fo) -> Self {
        Self {
            placer,
            forager,
            construction_obligation: ConstructionObligation::default(),
            _phantom: PhantomData,
        }
    }

    pub(crate) fn with_construction_obligation(
        mut self,
        construction_obligation: ConstructionObligation,
    ) -> Self {
        self.construction_obligation = construction_obligation;
        self
    }
}

impl<S, M, P, Fo> Debug for ConstructionHeuristicPhase<S, M, P, Fo>
where
    S: PlanningSolution,
    M: Move<S>,
    P: EntityPlacer<S, M> + Debug,
    Fo: ConstructionForager<S, M> + Debug,
{
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ConstructionHeuristicPhase")
            .field("placer", &self.placer)
            .field("forager", &self.forager)
            .finish()
    }
}

impl<S, D, BestCb, M, P, Fo> Phase<S, D, BestCb> for ConstructionHeuristicPhase<S, M, P, Fo>
where
    S: PlanningSolution,
    S::Score: Copy,
    D: Director<S>,
    BestCb: ProgressCallback<S>,
    M: Move<S>,
    P: EntityPlacer<S, M>,
    Fo: ConstructionForager<S, M>,
{
    fn solve(&mut self, solver_scope: &mut SolverScope<S, D, BestCb>) {
        run_construction_phase(solver_scope, 0, "Construction Heuristic", |phase_scope| {
            let mut placement_cursor = self.placer.open_cursor(phase_scope.score_director());

            loop {
                if phase_scope
                    .solver_scope_mut()
                    .should_terminate_construction()
                {
                    break;
                }

                let placement_generation_started = Instant::now();
                let mut placement_generation_interrupted = false;
                // The grouped-scalar placement machinery invokes the stop
                // closure at candidate-enumeration granularity (dozens of
                // sites per candidate try); forwarding every call to the
                // solver control poll makes the wall-clock read dominate
                // construction at scale. A batcher forwards at most once
                // per poll window, keeping the verdict latched so a stop
                // seen on any forwarded call stays sticky for the window.
                let mut stop_polls = 0usize;
                let mut stop_latched = false;
                let next_placement = placement_cursor.next_placement(
                    phase_scope.score_director(),
                    |placement| placement_completed(placement, phase_scope.solver_scope()),
                    || {
                        stop_polls += 1;
                        if !stop_latched && stop_polls.is_multiple_of(P::STOP_POLL_INTERVAL) {
                            stop_latched = !matches!(
                                phase_scope.solver_scope().pending_control(),
                                crate::scope::PendingControl::Continue
                            );
                        }
                        placement_generation_interrupted |= stop_latched;
                        stop_latched
                    },
                );
                phase_scope.record_generation_time(placement_generation_started.elapsed());
                let Some(mut placement) = next_placement else {
                    let terminated = phase_scope
                        .solver_scope_mut()
                        .should_terminate_construction();
                    if placement_generation_interrupted && !terminated {
                        continue;
                    }
                    break;
                };

                let mut step_scope = StepScope::new(phase_scope);

                // Time the whole streamed selection once. Per-candidate evaluation
                // time is tracked separately, so the remainder is cursor generation
                // and forager bookkeeping without a clock read for every tiny move.
                let evaluation_before = step_scope.phase_scope().stats().evaluation_time();
                let selection_started = Instant::now();
                let selection_result = self.forager.select_move_index(
                    &mut placement,
                    self.construction_obligation,
                    &mut step_scope,
                );
                let selection_elapsed = selection_started.elapsed();
                let evaluation_elapsed = step_scope
                    .phase_scope()
                    .stats()
                    .evaluation_time()
                    .saturating_sub(evaluation_before);
                step_scope
                    .phase_scope_mut()
                    .record_generation_time(selection_elapsed.saturating_sub(evaluation_elapsed));

                // Use forager to pick the best move index for this placement.
                let selection = match selection_result {
                    Some(selection) => selection,
                    None => match settle_construction_interrupt(&mut step_scope) {
                        StepInterrupt::Restart => {
                            continue;
                        }
                        StepInterrupt::TerminatePhase => break,
                    },
                };

                commit_selection(
                    &mut placement,
                    selection,
                    self.construction_obligation,
                    &mut step_scope,
                );

                step_scope.complete();
                placement_cursor.recycle(placement);
            }

            let previous_best_score = phase_scope.solver_scope().best_score().copied();

            // Update best solution at end of phase
            phase_scope.update_best_solution();
            if phase_scope.solver_scope().current_score() == previous_best_score.as_ref() {
                phase_scope.promote_current_solution_on_score_tie();
            }
        });
    }

    fn phase_type_name(&self) -> &'static str {
        "ConstructionHeuristic"
    }
}
