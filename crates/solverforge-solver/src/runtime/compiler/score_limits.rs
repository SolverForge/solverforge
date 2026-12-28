use solverforge_config::{
    AcceptorConfig, LocalSearchType, PhaseConfig, SolverConfig, TerminationConfig,
};
use solverforge_core::score::ParseableScore;

use super::types::{RuntimeCompileError, RuntimeCompileErrorKind};

/// Rejects every `best_score_limit` in `config` that does not parse as the
/// model's score, naming its key path, so no solve starts with a limit it
/// would otherwise ignore.
pub(super) fn validate_best_score_limits<Sc: ParseableScore>(
    config: &SolverConfig,
) -> Result<(), RuntimeCompileError> {
    validate_termination::<Sc>(config.termination.as_ref(), "termination")?;
    let score_without_budget = config
        .termination
        .as_ref()
        .is_some_and(|limits| limits.best_score_limit.is_some() && !has_partition_budget(limits));
    validate_phases::<Sc>(&config.phases, "phases", score_without_budget, false)
}

fn has_partition_budget(limits: &TerminationConfig) -> bool {
    limits.time_limit().is_some() || limits.step_count_limit.is_some()
}

fn validate_phases<Sc: ParseableScore>(
    phases: &[PhaseConfig],
    path: &str,
    score_without_budget: bool,
    in_partition: bool,
) -> Result<(), RuntimeCompileError> {
    for (index, phase) in phases.iter().enumerate() {
        let path = format!("{path}[{index}]");
        match phase {
            PhaseConfig::ConstructionHeuristic(config) => validate_termination::<Sc>(
                config.termination.as_ref(),
                &format!("{path}.construction.termination"),
            )?,
            PhaseConfig::LocalSearch(config) => {
                let path = format!("{path}.local_search.termination");
                validate_termination::<Sc>(config.termination.as_ref(), &path)?;
                // Strict descent ends at a local optimum. Other acceptors can
                // keep moving between equally scored solutions before merge.
                if in_partition
                    && score_without_budget
                    && config.local_search_type != LocalSearchType::VariableNeighborhoodDescent
                    && !matches!(config.acceptor, Some(AcceptorConfig::HillClimbing {}))
                    && !config.termination.as_ref().is_some_and(|limits| {
                        has_partition_budget(limits)
                            || limits.best_score_limit.is_some()
                            || limits.unimproved_step_count_limit.is_some()
                            || limits.unimproved_time_limit().is_some()
                    })
                {
                    return Err(RuntimeCompileError {
                        path,
                        kind: RuntimeCompileErrorKind::InvalidValue {
                            message: "the solve's best_score_limit is checked only after merge; \
                                      configure child termination or a time or step limit on the \
                                      solve or partitioned phase"
                                .to_string(),
                        },
                    });
                }
            }
            PhaseConfig::PartitionedSearch(config) => {
                let path = format!("{path}.partitioned_search");
                validate_termination::<Sc>(
                    config.termination.as_ref(),
                    &format!("{path}.termination"),
                )?;
                reject_merged_score_limits(
                    config.termination.as_ref(),
                    &format!("{path}.termination"),
                )?;
                validate_phases::<Sc>(
                    &config.child_phases,
                    &format!("{path}.child_phases"),
                    score_without_budget
                        && !config
                            .termination
                            .as_ref()
                            .is_some_and(has_partition_budget),
                    true,
                )?;
            }
            PhaseConfig::Custom(_) => {}
        }
    }
    Ok(())
}

/// A partitioned phase's termination bounds its partitions, which see only
/// their own part of the solution; a limit on the merged solution's score,
/// or on its improvement, cannot be checked there.
fn reject_merged_score_limits(
    config: Option<&TerminationConfig>,
    path: &str,
) -> Result<(), RuntimeCompileError> {
    let Some(config) = config else {
        return Ok(());
    };
    let key = if config.best_score_limit.is_some() {
        "best_score_limit"
    } else if config.unimproved_step_count_limit.is_some() {
        "unimproved_step_count_limit"
    } else if config.unimproved_seconds_spent_limit.is_some() {
        "unimproved_seconds_spent_limit"
    } else {
        return Ok(());
    };
    Err(RuntimeCompileError {
        path: format!("{path}.{key}"),
        kind: RuntimeCompileErrorKind::InvalidValue {
            message: "needs the merged solution's score, which a partition cannot check; a \
                      partitioned phase is bounded by time and step count limits"
                .to_string(),
        },
    })
}

fn validate_termination<Sc: ParseableScore>(
    config: Option<&TerminationConfig>,
    path: &str,
) -> Result<(), RuntimeCompileError> {
    let Some(score) = config.and_then(|config| config.best_score_limit.as_deref()) else {
        return Ok(());
    };
    match Sc::parse(score) {
        Ok(_) => Ok(()),
        Err(error) => Err(RuntimeCompileError {
            path: format!("{path}.best_score_limit"),
            kind: RuntimeCompileErrorKind::InvalidValue {
                message: format!("`{score}` is not a valid score for this model: {error}"),
            },
        }),
    }
}
