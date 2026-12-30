//! The root owns the declaration tree. Scoped workers borrow one subtree.

use solverforge_config::{
    ConstructionHeuristicConfig, LocalSearchConfig, PartitionedSearchConfig, PhaseConfig,
    SolverConfig, TerminationConfig,
};
use std::borrow::Borrow;
use std::time::Duration;

/// A runner owns either the root settings or a shared view of one subtree.
/// Root construction moves into the prepared phase (including the consuming
/// scalar handoff); workers must leave their siblings' declarations intact.
pub(crate) trait RuntimeConfig: Send {
    type Construction: Borrow<ConstructionHeuristicConfig> + Send;
    fn root(&self) -> &SolverConfig;
    fn phases(&self) -> &[PhaseConfig];
    fn termination(&self) -> Option<&TerminationConfig>;
    fn construction(&mut self, index: usize) -> Self::Construction;
    fn local_search(&self, index: usize) -> &LocalSearchConfig {
        let PhaseConfig::LocalSearch(config) = &self.phases()[index] else {
            unreachable!("local search must retain its configured phase index")
        };
        config
    }
}

impl RuntimeConfig for SolverConfig {
    type Construction = ConstructionHeuristicConfig;
    fn root(&self) -> &SolverConfig {
        self
    }
    fn phases(&self) -> &[PhaseConfig] {
        &self.phases
    }
    fn termination(&self) -> Option<&TerminationConfig> {
        self.termination.as_ref()
    }
    fn construction(&mut self, index: usize) -> Self::Construction {
        let PhaseConfig::ConstructionHeuristic(config) = &mut self.phases[index] else {
            unreachable!("construction must retain its configured phase index")
        };
        std::mem::take(config)
    }
}

#[derive(Debug)]
pub(crate) struct PartitionConfig<'a> {
    root: &'a SolverConfig,
    phases: &'a [PhaseConfig],
    termination: Option<TerminationConfig>,
}

impl<'a> RuntimeConfig for &PartitionConfig<'a> {
    type Construction = &'a ConstructionHeuristicConfig;
    fn root(&self) -> &SolverConfig {
        self.root
    }
    fn phases(&self) -> &[PhaseConfig] {
        self.phases
    }
    fn termination(&self) -> Option<&TerminationConfig> {
        self.termination.as_ref()
    }
    fn construction(&mut self, index: usize) -> Self::Construction {
        let PhaseConfig::ConstructionHeuristic(config) = &self.phases[index] else {
            unreachable!("construction must retain its configured phase index")
        };
        config
    }
}

/// Only time and step limits apply before the merged score is available.
pub(crate) fn partition_child_config<'a>(
    parent: &'a impl RuntimeConfig,
    partitioned: &'a PartitionedSearchConfig,
) -> PartitionConfig<'a> {
    PartitionConfig {
        root: parent.root(),
        phases: &partitioned.child_phases,
        termination: partition_bounds(parent.termination(), partitioned.termination.as_ref()),
    }
}

fn partition_bounds(
    solve: Option<&TerminationConfig>,
    phase: Option<&TerminationConfig>,
) -> Option<TerminationConfig> {
    let time_limit = earliest(
        solve.and_then(TerminationConfig::time_limit),
        phase.and_then(TerminationConfig::time_limit),
    );
    let step_count_limit = earliest(
        solve.and_then(|config| config.step_count_limit),
        phase.and_then(|config| config.step_count_limit),
    );
    (time_limit.is_some() || step_count_limit.is_some()).then(|| TerminationConfig {
        seconds_spent_limit: time_limit.map(|limit: Duration| limit.as_secs()),
        step_count_limit,
        ..TerminationConfig::default()
    })
}

fn earliest<T: Ord>(left: Option<T>, right: Option<T>) -> Option<T> {
    match (left, right) {
        (Some(left), Some(right)) => Some(left.min(right)),
        (left, right) => left.or(right),
    }
}
