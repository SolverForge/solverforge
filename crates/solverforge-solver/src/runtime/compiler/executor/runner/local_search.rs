//! One lowered local-search phase over retained compiled selector state.
//!
//! The phase owns its explicit selectors and acceptor/forager policy. The
//! enclosing runner retains the provider registry/reason arena and lends it
//! to the shared LocalSearch/VND loops at each cursor boundary.

use std::fmt::Debug;

use solverforge_config::{MoveThreadCount, ScoreTieBreak};
use solverforge_core::domain::PlanningSolution;
use solverforge_core::score::{ParseableScore, Score};
use solverforge_scoring::Director;

use crate::builder::{AnyAcceptor, AnyForager, CompiledAcceptor, CompiledForager};
use crate::heuristic::selector::nearby_list_change::CrossEntityDistanceMeter;
use crate::phase::localsearch::vnd::solve_vnd_with_resources;
use crate::phase::localsearch::{
    resolve_evaluation_policy, solve_local_search_with_resources, AcceptedCountForager, Acceptor,
    BestScoreForager, DiversifiedLateAcceptanceAcceptor, FirstLastStepScoreImprovingForager,
    LateAcceptanceAcceptor, MoveCursorSource, SimulatedAnnealingAcceptor,
};
use crate::runtime::compiler::{
    DefaultLocalSearchAcceptorPolicy, DefaultLocalSearchComponents, DefaultLocalSearchForagerPolicy,
};
use crate::scope::{ProgressCallback, SolverScope};

use super::super::local_search::{ProviderExecutionResources, RuntimeNeighborhoodState};

pub(super) enum SelectorBinding<T> {
    Owned(T),
    Omitted {
        first: bool,
        policy: Option<solverforge_config::SearchPolicy>,
    },
}

#[expect(
    clippy::large_enum_variant,
    reason = "runtime local search owns its per-solve state without heap dispatch"
)]
pub(super) enum RuntimeLocalSearch<S, V, DM, IDM>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    S::Score: Score,
    V: Clone + PartialEq + Send + Sync + Debug + 'static,
    DM: Clone + Send + Sync + Debug + CrossEntityDistanceMeter<S> + 'static,
    IDM: Clone + Send + Sync + Debug + CrossEntityDistanceMeter<S> + 'static,
{
    AcceptorForager {
        phase_termination: Option<solverforge_config::TerminationConfig>,
        selector: SelectorBinding<RuntimeNeighborhoodState<S, V, DM, IDM>>,
        components: DefaultLocalSearchComponents,
        acceptor: Option<CompiledAcceptor<S>>,
        forager: Option<CompiledForager>,
        score_tie_break: ScoreTieBreak,
        random_seed: Option<u64>,
        /// Resolved against the solve's thread pool when the phase runs, so
        /// compiling a runner never starts a pool.
        move_thread_count: MoveThreadCount,
    },
    VariableNeighborhoodDescent {
        phase_termination: Option<solverforge_config::TerminationConfig>,
        neighborhoods: Vec<RuntimeNeighborhoodState<S, V, DM, IDM>>,
        score_tie_break: ScoreTieBreak,
    },
}

impl<S, V, DM, IDM> RuntimeLocalSearch<S, V, DM, IDM>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    S::Score: Score + Copy + Ord + ParseableScore,
    V: Clone + PartialEq + Into<usize> + Send + Sync + Debug + 'static,
    DM: Clone + Send + Sync + Debug + CrossEntityDistanceMeter<S> + 'static,
    IDM: Clone + Send + Sync + Debug + CrossEntityDistanceMeter<S> + 'static,
{
    pub(super) fn solve<D, ProgressCb>(
        &mut self,
        omitted: &mut Option<RuntimeNeighborhoodState<S, V, DM, IDM>>,
        resources: &mut ProviderExecutionResources<S>,
        solver_scope: &mut SolverScope<'_, S, D, ProgressCb>,
    ) where
        D: Director<S>,
        ProgressCb: ProgressCallback<S>,
    {
        match self {
            Self::AcceptorForager {
                phase_termination,
                selector,
                components,
                acceptor,
                forager,
                score_tie_break,
                random_seed,
                move_thread_count,
            } => {
                let default_acceptor = acceptor.is_none();
                let (mut acceptor, mut forager) = build_acceptor_and_forager::<S>(
                    *components,
                    acceptor.as_ref(),
                    forager.as_ref(),
                    *score_tie_break,
                    *random_seed,
                );
                let evaluation_policy = resolve_evaluation_policy(move_thread_count);
                let selector = match selector {
                    SelectorBinding::Owned(selector) => selector,
                    SelectorBinding::Omitted { first, policy } => {
                        // The first phase starts with fresh state from lowering or a
                        // problem change. Later phases must not inherit its cursors.
                        let mut state =
                            omitted.take().expect("runner lowered the omitted selector");
                        if !*first {
                            state.reset_stream_state();
                        }
                        omitted.insert(state.with_policy(*policy, true))
                    }
                };
                let mut source = selector.borrowed_source();
                if default_acceptor && source.adaptive_search() {
                    acceptor.enable_adaptive_history();
                }
                solver_scope.with_phase_termination(
                    phase_termination.as_ref(),
                    None,
                    |solver_scope| {
                        solve_local_search_with_resources(
                            &mut source,
                            resources,
                            &mut acceptor,
                            &mut forager,
                            None,
                            evaluation_policy,
                            solver_scope,
                        );
                    },
                );
            }
            Self::VariableNeighborhoodDescent {
                phase_termination,
                neighborhoods,
                score_tie_break,
            } => {
                let mut sources = neighborhoods
                    .iter_mut()
                    .map(RuntimeNeighborhoodState::borrowed_source)
                    .collect::<Vec<_>>();
                solver_scope.with_phase_termination(
                    phase_termination.as_ref(),
                    None,
                    |solver_scope| {
                        solve_vnd_with_resources(
                            &mut sources,
                            resources,
                            None,
                            *score_tie_break,
                            solver_scope,
                        );
                    },
                );
            }
        }
    }

    /// Drops selector stream state retained from the previous problem.
    pub(super) fn reset_stream_state(&mut self) {
        match self {
            Self::AcceptorForager {
                selector: SelectorBinding::Owned(selector),
                ..
            } => selector.reset_stream_state(),
            Self::AcceptorForager {
                selector: SelectorBinding::Omitted { .. },
                ..
            } => {}
            Self::VariableNeighborhoodDescent { neighborhoods, .. } => {
                neighborhoods
                    .iter_mut()
                    .for_each(RuntimeNeighborhoodState::reset_stream_state);
            }
        }
    }
}

#[cfg(test)]
mod tests;

pub(super) fn build_acceptor_and_forager<S>(
    components: DefaultLocalSearchComponents,
    configured_acceptor: Option<&CompiledAcceptor<S>>,
    configured_forager: Option<&CompiledForager>,
    score_tie_break: ScoreTieBreak,
    random_seed: Option<u64>,
) -> (AnyAcceptor<S>, AnyForager<S>)
where
    S: PlanningSolution,
    S::Score: Score + ParseableScore,
{
    let random_ties = matches!(score_tie_break, ScoreTieBreak::Random);
    let acceptor = configured_acceptor.map_or_else(
        || build_default_acceptor(components.acceptor),
        |acceptor| acceptor.build(random_seed),
    );
    let forager = configured_forager.map_or_else(
        || {
            if configured_acceptor.is_some_and(CompiledAcceptor::is_tabu_search) {
                AnyForager::BestScore(BestScoreForager::new(random_ties))
            } else {
                build_default_forager(components.forager, random_ties)
            }
        },
        |forager| forager.build(score_tie_break),
    );
    (acceptor, forager)
}

fn build_default_acceptor<S>(policy: DefaultLocalSearchAcceptorPolicy) -> AnyAcceptor<S>
where
    S: PlanningSolution,
    S::Score: Score,
{
    match policy {
        DefaultLocalSearchAcceptorPolicy::LateAcceptance { history_size } => {
            AnyAcceptor::LateAcceptance(LateAcceptanceAcceptor::new(history_size))
        }
        DefaultLocalSearchAcceptorPolicy::DiversifiedLateAcceptance { history_size } => {
            AnyAcceptor::DiversifiedLateAcceptance(DiversifiedLateAcceptanceAcceptor::new(
                history_size,
            ))
        }
        DefaultLocalSearchAcceptorPolicy::SimulatedAnnealing {
            decay_rate_bits,
            random_seed,
        } => match random_seed {
            Some(seed) => AnyAcceptor::SimulatedAnnealing(
                SimulatedAnnealingAcceptor::auto_calibrate_with_seed(
                    f64::from_bits(decay_rate_bits),
                    seed,
                ),
            ),
            None => AnyAcceptor::SimulatedAnnealing(SimulatedAnnealingAcceptor::default()),
        },
    }
}

fn build_default_forager<S>(
    policy: DefaultLocalSearchForagerPolicy,
    random_ties: bool,
) -> AnyForager<S>
where
    S: PlanningSolution,
    S::Score: Score,
{
    match policy {
        DefaultLocalSearchForagerPolicy::AcceptedCount { limit } => {
            AnyForager::AcceptedCount(AcceptedCountForager::new(limit, random_ties))
        }
        DefaultLocalSearchForagerPolicy::FirstLastStepScoreImproving {
            accepted_count_limit,
        } => {
            let forager = match accepted_count_limit {
                Some(limit) => FirstLastStepScoreImprovingForager::new(random_ties)
                    .with_accepted_count_limit(limit),
                None => FirstLastStepScoreImprovingForager::new(random_ties),
            };
            AnyForager::LastStepScoreImproving(forager)
        }
    }
}
