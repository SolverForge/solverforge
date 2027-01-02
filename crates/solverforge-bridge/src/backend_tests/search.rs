use super::*;
use crate::{try_run_dynamic_solver_with_config_parts, DynamicConstraintProvider};
use solverforge_config::SolverConfig;
use solverforge_core::domain::{EntityDescriptor, SolutionDescriptor, VariableDescriptor};
use solverforge_solver::{
    try_run_solver_with_config_and_search, QualifiedCandidateTraceRunProvenance,
    RuntimeBuildResult, RuntimeModel, ScalarVariableSlot, ScoreAnalysis, SearchContext, Solvable,
    SolverEvent, SolverManager, SolverRuntime, ValueSource, VariableSlot,
};
use std::any::TypeId;

fn preferred_score(values: &[Option<usize>]) -> DynamicScore {
    DynamicScore::soft(values.iter().filter(|&&v| v == Some(3)).count() as i64)
}

impl Solvable for DynamicRows {
    fn solve(
        self,
        runtime: SolverRuntime<Self>,
        provenance: Option<QualifiedCandidateTraceRunProvenance>,
    ) -> RuntimeBuildResult<()> {
        let mut config = if self.setup == SearchSetup::LimitOnly {
            SolverConfig::from_toml_str("[termination]\nstep_count_limit = 48")
        } else if let SearchSetup::PhaseOverride { trace } = self.setup {
            SolverConfig::from_toml_str(
                r#"
random_seed = 7
[[phases]]
type = "local_search"
search_policy = "adaptive"
[phases.termination]
step_count_limit = 48
[phases.acceptor]
type = "hill_climbing"
[phases.forager]
type = "first_accepted"
[phases.move_selector]
type = "union_move_selector"
[[phases.move_selector.selectors]]
type = "change_move_selector"
[[phases.move_selector.selectors]]
type = "swap_move_selector"
"#,
            )
            .map(|mut cfg| {
                if trace {
                    cfg.candidate_trace = Some(solverforge_config::CandidateTraceConfig::new(
                        1usize.try_into().unwrap(),
                    ));
                }
                cfg
            })
        } else if self.setup == SearchSetup::Automatic {
            SolverConfig::from_toml_str(
                r#"
random_seed = 7
[candidate_trace]
max_entries = 512
[termination]
step_count_limit = 48
"#,
            )
        } else {
            SolverConfig::from_toml_str(
                r#"
random_seed = 7
[candidate_trace]
max_entries = 512
[[phases]]
type = "local_search"
[phases.termination]
step_count_limit = 48
[phases.move_selector]
type = "union_move_selector"
[[phases.move_selector.selectors]]
type = "change_move_selector"
[[phases.move_selector.selectors]]
type = "change_move_selector"
"#,
            )
        }
        .unwrap();
        config.search_policy = self.policy;
        if self.setup == SearchSetup::DefaultSelector {
            let solverforge_config::PhaseConfig::LocalSearch(ls) = &mut config.phases[0] else {
                unreachable!()
            };
            ls.move_selector = None;
        }
        if self.setup == SearchSetup::OrderedUnion {
            use solverforge_config::{MoveSelectorConfig, PhaseConfig, SelectionOrder};
            let PhaseConfig::LocalSearch(ls) = &mut config.phases[0] else {
                unreachable!()
            };
            let Some(MoveSelectorConfig::UnionMoveSelector(union)) = &mut ls.move_selector else {
                unreachable!()
            };
            for leaf in &mut union.selectors {
                let MoveSelectorConfig::ChangeMoveSelector(change) = leaf else {
                    unreachable!()
                };
                change.selection_order = Some(SelectionOrder::Original);
            }
        }
        if self.setup != SearchSetup::LimitOnly {
            config.move_thread_count = solverforge_config::MoveThreadCount::None;
        }
        let descriptor = SolutionDescriptor::new("DynamicRows", TypeId::of::<Self>()).with_entity(
            EntityDescriptor::new("Task", TypeId::of::<Self>(), "tasks")
                .with_logical_id(EntityClassId(0))
                .with_variable(
                    VariableDescriptor::genuine("worker").with_logical_id(VariableId(0)),
                ),
        );
        let count = |s: &Self, _: usize| s.task_values.len();
        // Only the scored fixture offers worker 3; other domains keep a flat score.
        let provider = DynamicConstraintProvider {
            name: "preferred worker",
            constraints: |_: &Self| {
                use solverforge_scoring::stream::collection_extract::{source, ChangeSource};
                use solverforge_scoring::stream::ConstraintFactory;
                ConstraintFactory::<Self, DynamicScore>::new()
                    .for_each(source(
                        (|s: &Self| s.task_values.as_slice()) as fn(&Self) -> &[Option<usize>],
                        ChangeSource::Descriptor(0),
                    ))
                    .reward(|worker: &Option<usize>| {
                        DynamicScore::soft(i64::from(*worker == Some(3)))
                    })
                    .named("preferred worker")
            },
            analyze: |s| ScoreAnalysis {
                score: preferred_score(&s.task_values),
                constraints: vec![],
            },
        };
        let slot = if self.native {
            VariableSlot::Scalar(
                ScalarVariableSlot::new(
                    0,
                    0,
                    "Task",
                    |s: &Self| s.task_values.len(),
                    "worker",
                    |s, i, _| s.task_values[i],
                    |s, i, _, v| s.task_values[i] = v,
                    ValueSource::EntitySlice {
                        values_for_entity: |s: &Self, _, _| &s.candidates,
                    },
                    false,
                )
                .with_candidate_values(|s, _, _| &s.candidates),
            )
        } else {
            VariableSlot::DynamicScalar(DynamicScalarVariableSlot::new(
                EntityClassId(0),
                VariableId(0),
                "Task",
                "worker",
                false,
            ))
        };
        type Meter = solverforge_solver::DefaultCrossEntityDistanceMeter;
        let model: RuntimeModel<Self, usize, Meter, Meter> = RuntimeModel::new(vec![slot]);
        if self.native {
            try_run_solver_with_config_and_search(
                self,
                provider.constraints,
                descriptor,
                count,
                runtime,
                config,
                |_| {},
                provenance,
                move |cfg, desc| {
                    Ok(SearchContext::new(desc, model, cfg.resolved_random_seed())?.defaults())
                },
            )?;
        } else {
            try_run_dynamic_solver_with_config_parts(
                self,
                &[provider],
                descriptor,
                count,
                runtime,
                config,
                |_| {},
                provenance,
                model,
            )?;
        }
        Ok(())
    }
}

fn run_search(
    native: bool,
    ordered: bool,
    policy: Option<solverforge_config::SearchPolicy>,
) -> (
    solverforge_solver::CandidateTraceTelemetry,
    Vec<Option<usize>>,
) {
    let setup = if ordered {
        SearchSetup::OrderedUnion
    } else {
        SearchSetup::Union
    };
    run_rows(native, setup, policy, vec![Some(0); 8], vec![0, 1, 2])
}

fn run_rows(
    native: bool,
    setup: SearchSetup,
    policy: Option<solverforge_config::SearchPolicy>,
    task_values: Vec<Option<usize>>,
    candidates: Vec<usize>,
) -> (
    solverforge_solver::CandidateTraceTelemetry,
    Vec<Option<usize>>,
) {
    let (_, trace, values) = completed(native, setup, policy, task_values, candidates);
    (trace.unwrap(), values)
}

fn completed(
    native: bool,
    setup: SearchSetup,
    policy: Option<solverforge_config::SearchPolicy>,
    task_values: Vec<Option<usize>>,
    candidates: Vec<usize>,
) -> (
    solverforge_solver::SolverTelemetry,
    Option<solverforge_solver::CandidateTraceTelemetry>,
    Vec<Option<usize>>,
) {
    static MANAGER: SolverManager<DynamicRows> = SolverManager::new();

    let (id, mut events) = MANAGER
        .solve(DynamicRows {
            native,
            setup,
            policy,
            task_values,
            candidates,
            vehicle_routes: vec![],
            score: None,
        })
        .unwrap();
    let (telemetry, final_values) = loop {
        match events.blocking_recv().unwrap() {
            SolverEvent::Completed { solution, metadata } => {
                assert_eq!(
                    solution.score(),
                    Some(preferred_score(&solution.task_values))
                );
                break (metadata.telemetry, solution.task_values);
            }
            SolverEvent::Failed { error, .. } => panic!("{error}"),
            SolverEvent::Cancelled { .. } => panic!("cancelled"),
            _ => {}
        }
    };
    let trace = MANAGER.get_telemetry_detail(id).unwrap().candidate_trace;
    MANAGER.delete(id).unwrap();
    (telemetry, trace, final_values)
}

mod construction;
mod defaults;

fn attribute<'a>(
    node: &'a solverforge_solver::CandidateTracePhasePlan,
    key: &str,
) -> Option<&'a str> {
    node.attributes
        .iter()
        .find(|a| a.key == key)
        .map(|a| a.value.as_str())
}

#[test]
fn explicit_union_static_replay() {
    use solverforge_config::SearchPolicy;
    use solverforge_solver::CandidateTraceDisposition::Applied;
    let run = |native, ordered, policy| {
        let (trace, values) = run_search(native, ordered, policy);
        assert!(!trace.truncated);
        fn find<'a>(
            node: &'a solverforge_solver::CandidateTracePhasePlan,
            key: &str,
        ) -> Option<&'a str> {
            attribute(node, key).or_else(|| node.children.iter().find_map(|c| find(c, key)))
        }
        let attr = |key: &str| find(&trace.header.resolved_phase_plan, key);

        assert_eq!(attr("search_policy"), Some("static"));
        assert_eq!(
            attr("search_policy_reason"),
            Some(if policy.is_none() {
                "not_qualified"
            } else {
                "solver_request"
            })
        );
        let moves = trace
            .pulls
            .into_iter()
            .filter(|p| p.dispositions.contains(&Applied))
            .map(|p| (p.selector_index.unwrap(), p.identity.unwrap()))
            .collect::<Vec<_>>();
        assert_eq!(moves.len(), 48);
        (moves, values)
    };
    // Random leaves preserve each backend's historical salts. Compare exact
    // edits with static replay there and across backends for original order.
    for native in [true, false] {
        assert_eq!(
            run(native, false, None),
            run(native, false, Some(SearchPolicy::Static))
        );
    }
    let typed = run(true, true, None);
    let dynamic = run(false, true, None);
    assert_eq!(typed, run(true, true, Some(SearchPolicy::Static)));
    assert_eq!(dynamic, run(false, true, Some(SearchPolicy::Static)));
    assert_eq!(typed.1, dynamic.1);
    assert_eq!(typed.0, dynamic.0);
}
#[test]
fn explicit_order_wins_inside_an_adaptive_union() {
    use solverforge_config::SearchPolicy;
    use solverforge_solver::{
        CandidateTraceCoordinate::Unsigned, CandidateTraceDisposition::Applied,
        CandidateTraceIdentity::Operation,
    };

    let run = |native| {
        let (trace, values) = run_search(native, true, Some(SearchPolicy::Adaptive));
        assert!(!trace.truncated);
        assert_eq!(trace.unencoded_identity_count, 0);
        assert_eq!(
            trace
                .search_choices()
                .filter(|r| r.final_share.is_some())
                .count(),
            2
        );
        let mut applied = 0;
        let mut workers = [0; 2];
        let mut reached = [false; 2];
        for pull in &trace.pulls {
            let Some(Operation(op)) = &pull.identity else {
                panic!("expected a scalar operation");
            };
            assert_eq!(op.operation, "scalar_change");
            assert_eq!(pull.step_index, applied);
            let lane = pull.selector_index.unwrap();
            reached[lane] = true;
            assert_eq!(op.components, [Unsigned(0), Unsigned(workers[lane])]);
            workers[lane] += 1;
            if pull.dispositions.contains(&Applied) {
                // The first doable change toggles row zero between 0 and 1.
                assert_eq!(op.components[1], Unsigned(1 - applied % 2));
                applied += 1;
                workers = [0; 2];
            }
        }
        assert_eq!(reached, [true; 2]);
        assert_eq!(applied, 48);
        // All moves tie, so the published incumbent is the initial plan.
        assert_eq!(values, vec![Some(0); 8]);
        (trace.pulls, values)
    };
    assert_eq!(run(true), run(false));
}

#[test]
fn bridge_and_native_expose_the_same_adaptive_choices() {
    let run = |native| {
        let (trace, _) = run_search(
            native,
            false,
            Some(solverforge_config::SearchPolicy::Adaptive),
        );
        let rows: Vec<_> = trace
            .search_choices()
            .filter(|r| r.final_share.is_some())
            .collect();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows.iter().map(|r| r.commits).sum::<u64>(), 48);
        assert!(rows.iter().all(|r| r.context_changes > 0));
        assert!(!trace.truncated);
        use solverforge_solver::CandidateTraceDisposition::{Applied, NotDoable};
        let applied: Vec<_> = trace
            .pulls
            .iter()
            .filter(|p| p.dispositions.contains(&Applied))
            .map(|p| p.selector_index.unwrap())
            .collect();
        for row in &rows {
            let skipped = trace
                .pulls
                .iter()
                .filter(|p| {
                    p.selector_index == Some(row.lane) && p.dispositions.contains(&NotDoable)
                })
                .count() as u64;
            assert_eq!(row.attempts, row.evaluated + skipped);
            // Each lane loads one domain per visited step (domain, three
            // values, current assignment), even when its first pull is a no-op.
            let loads = trace
                .pulls
                .iter()
                .filter(|p| p.selector_index == Some(row.lane))
                .map(|p| p.step_index)
                .collect::<std::collections::BTreeSet<_>>()
                .len();
            assert_eq!(row.work.probes, 5 * loads as u128);
            assert_eq!(
                row.commits,
                applied.iter().filter(|&&lane| lane == row.lane).count() as u64
            );
            assert_eq!(
                row.attempts,
                trace
                    .pulls
                    .iter()
                    .filter(|p| p.selector_index == Some(row.lane))
                    .count() as u64
            );
        }
        // Compare decisions across backends, accounting for each backend's
        // non-doable candidates against its own full pull stream above.
        (
            applied,
            rows.iter()
                .map(|r| {
                    (
                        r.evaluated,
                        solverforge_solver::SearchChoiceWork {
                            probes: 0, // Checked against this backend's visited steps above.
                            ..r.work
                        },
                        r.context_changes,
                        r.final_share,
                    )
                })
                .collect::<Vec<_>>(),
        )
    };
    assert_eq!(run(true), run(false));
}
