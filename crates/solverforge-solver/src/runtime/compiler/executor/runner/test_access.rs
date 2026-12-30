use super::*;

impl<S, V, DM, IDM, H> CompiledRuntimePhaseRunner<S, V, DM, IDM, H>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    S::Score: Score,
    V: Clone + PartialEq + Send + Sync + Debug + 'static,
    DM: Clone + Send + Sync + Debug + CrossEntityDistanceMeter<S> + 'static,
    IDM: Clone + Send + Sync + Debug + CrossEntityDistanceMeter<S> + 'static,
    H: RuntimeSource<S, V, DM, IDM>,
{
    pub(crate) fn source_for_test(&self) -> &RunnerSource<S, V, DM, IDM, H> {
        &self.source
    }

    pub(in crate::runtime::compiler::executor) fn into_prepared_parts(
        self,
    ) -> (
        PreparedRuntimeExecution<S, V, DM, IDM, SourceExtension<S, V, DM, IDM, H>>,
        Vec<RetainedPhase<S, V, DM, IDM, H>>,
        DefaultRuntimeBindings<S, V, DM, IDM>,
        H::Providers,
    ) {
        (
            self.execution,
            self.prepared_phases,
            self.mandatory_bindings,
            self.source.into_providers(),
        )
    }

    pub(crate) fn phase_plan_for_test(&self, phase_index: usize) -> CandidateTracePhasePlan {
        self.phases[phase_index].candidate_trace_plan()
    }

    pub(crate) fn local_limits_for_test(
        &self,
        index: usize,
    ) -> &solverforge_config::TerminationConfig {
        let RunnerPhase::LocalSearch { local_search, .. } = &self.phases[index] else {
            panic!("expected local search")
        };
        match local_search {
            RuntimeLocalSearch::AcceptorForager {
                phase_termination, ..
            }
            | RuntimeLocalSearch::VariableNeighborhoodDescent {
                phase_termination, ..
            } => phase_termination.as_ref().unwrap(),
        }
    }
}
