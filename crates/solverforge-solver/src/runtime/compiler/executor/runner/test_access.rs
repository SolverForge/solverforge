use super::*;
use crate::runtime::compiler::partitioned::PartitionConfig;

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
        self.phases[phase_index].candidate_trace_plan(
            &self.config,
            &self.prepared_phases[phase_index],
            &self.mandatory_bindings,
            &self.omitted_eligibility,
            &self.partitions,
        )
    }

    pub(crate) fn local_limits_for_test(
        &self,
        index: usize,
    ) -> &solverforge_config::TerminationConfig {
        self.config
            .local_search(index)
            .termination
            .as_ref()
            .unwrap()
    }
}

impl<'a, S, V, DM, IDM, H> CompiledRuntimePhaseRunner<S, V, DM, IDM, H, &PartitionConfig<'a>>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    S::Score: Score,
    V: Clone + PartialEq + Send + Sync + Debug + 'static,
    DM: Clone + Send + Sync + Debug + CrossEntityDistanceMeter<S> + 'static,
    IDM: Clone + Send + Sync + Debug + CrossEntityDistanceMeter<S> + 'static,
    H: RuntimeSource<S, V, DM, IDM>,
{
    pub(in crate::runtime::compiler::executor) fn partition_for_test(
        &self,
    ) -> &PartitionConfig<'a> {
        for (index, prepared) in self.prepared_phases.iter().enumerate() {
            if let PreparedRuntimePhase::Construction(construction) = prepared {
                let (config, _) = construction.borrow_work(
                    &self.mandatory_bindings,
                    &self.source.providers().scalar_groups,
                );
                let solverforge_config::PhaseConfig::ConstructionHeuristic(original) =
                    &self.config.phases()[index]
                else {
                    panic!()
                };
                assert!(std::ptr::eq(config, original));
            }
        }
        self.config
    }
}
