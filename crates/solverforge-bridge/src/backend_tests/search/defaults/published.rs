use super::*;
use crate::{
    DynamicScalarAccess, ProviderResolutionError, RawProviderCandidate, RawProviderEdit,
    RuntimeConflictRepairProviderBinding, RuntimeHostCompoundProvider,
    RuntimeHostProviderErrorBoundary, RuntimeProviderLimits, RuntimeProviderRegistry,
};
use solverforge_config::{
    AcceptorConfig, CandidateTraceConfig, ConflictRepairMoveSelectorConfig, ForagerConfig,
    LocalSearchConfig, MoveSelectorConfig, MoveThreadCount, PhaseConfig, SearchPolicy,
    SelectionOrder, TerminationConfig, UnionMoveSelectorConfig, UnionSelectionOrder,
    UnionWeighting,
};
use solverforge_scoring::stream::collection_extract::{source, ChangeSource};
use solverforge_scoring::stream::ConstraintFactory;
use solverforge_solver::CandidateTraceDisposition::{
    Applied, DiscardedSpeculative, Evaluated, Selected,
};
use solverforge_solver::CandidateTraceIdentity::{Composite, Operation};
use solverforge_solver::{
    CandidatePullTelemetry, CandidateTraceCoordinate::Unsigned, CandidateTraceTelemetry,
    DefaultCrossEntityDistanceMeter as Meter,
};
use std::sync::Arc;

#[derive(Clone)]
struct Plan {
    workers: Vec<Option<usize>>,
    score: Option<DynamicScore>,
    policy: SearchPolicy,
    threads: MoveThreadCount,
    trace: bool,
}

impl PlanningSolution for Plan {
    type Score = DynamicScore;

    fn score(&self) -> Option<DynamicScore> {
        self.score
    }

    fn set_score(&mut self, score: Option<DynamicScore>) {
        self.score = score;
    }
}

struct Worker;

impl DynamicScalarAccess<Plan> for Worker {
    fn entity_class(&self) -> EntityClassId {
        EntityClassId(0)
    }
    fn variable(&self) -> VariableId {
        VariableId(0)
    }
    fn entity_count(&self, plan: &Plan) -> usize {
        plan.workers.len()
    }
    fn get(&self, plan: &Plan, row: usize) -> Option<usize> {
        plan.workers[row]
    }
    fn set(&self, plan: &mut Plan, row: usize, value: Option<usize>) {
        plan.workers[row] = value;
    }
    fn candidate_values<'a>(&self, _: &'a Plan, _: usize) -> &'a [usize] {
        &[0, 1, 2]
    }
    fn value_is_legal(&self, plan: &Plan, row: usize, value: usize) -> bool {
        self.candidate_values(plan, row).contains(&value)
    }
}

struct Repairs;

impl RuntimeHostProviderErrorBoundary for Repairs {
    fn raise(&self, error: ProviderResolutionError) -> ! {
        panic!("{error}")
    }
}

fn edit(row: usize, value: usize) -> RawProviderCandidate {
    RawProviderCandidate {
        reason: "transfer".into(),
        edits: vec![RawProviderEdit {
            entity_class: Some("Task".into()),
            variable_name: "worker".into(),
            entity_index: row,
            to_value: Some(value),
        }],
    }
}

impl RuntimeHostCompoundProvider<Plan> for Repairs {
    fn pull(&self, plan: &Plan, limits: RuntimeProviderLimits<'_>) -> Vec<RawProviderCandidate> {
        let RuntimeProviderLimits::Repair { constraints, .. } = limits else {
            panic!("expected repair")
        };
        // Two losses then a gain complete each 2:1 cycle. Both policies
        // start step seven with the same plan and two competing gains.
        match constraints[0].as_str() {
            "advance" => {
                let row = plan.workers.iter().position(|&w| w == Some(0)).unwrap();
                vec![edit(40, 0), edit(row, 1)]
            }
            "alternative" if plan.workers[5] == Some(1) => vec![edit(7, 2)],
            "alternative" => vec![edit(41, 0)],
            _ => panic!("unknown repair"),
        }
    }
}

fn config(plan: &Plan) -> SolverConfig {
    let branch = |name: &str| {
        MoveSelectorConfig::ConflictRepairMoveSelector(ConflictRepairMoveSelectorConfig {
            constraints: vec![name.into()],
            selection_order: Some(SelectionOrder::Original),
            ..Default::default()
        })
    };
    let union = UnionMoveSelectorConfig {
        selection_order: Some(UnionSelectionOrder::StratifiedRandom),
        weighting: Some(UnionWeighting::Fixed),
        weights: vec![2, 1],
        selectors: vec![branch("advance"), branch("alternative")],
        ..Default::default()
    };
    SolverConfig {
        random_seed: Some(7),
        search_policy: Some(plan.policy),
        move_thread_count: plan.threads.clone(),
        candidate_trace: plan
            .trace
            .then(|| CandidateTraceConfig::new(64usize.try_into().unwrap())),
        phases: vec![PhaseConfig::LocalSearch(LocalSearchConfig {
            acceptor: Some(AcceptorConfig::HillClimbing {}),
            forager: Some(ForagerConfig::FirstAccepted {}),
            move_selector: Some(MoveSelectorConfig::UnionMoveSelector(union)),
            termination: Some(TerminationConfig {
                step_count_limit: Some(7),
                ..Default::default()
            }),
            ..Default::default()
        })],
        ..Default::default()
    }
}

fn score(plan: &Plan) -> DynamicScore {
    DynamicScore::hard_soft(
        -(plan.workers.iter().filter(|&&w| w == Some(0)).count() as i64),
        0,
    )
}

impl Solvable for Plan {
    fn solve(
        self,
        runtime: SolverRuntime<Self>,
        provenance: Option<QualifiedCandidateTraceRunProvenance>,
    ) -> RuntimeBuildResult<()> {
        let cfg = config(&self);
        let descriptor = SolutionDescriptor::new("Plan", TypeId::of::<Self>()).with_entity(
            EntityDescriptor::new("Task", TypeId::of::<Self>(), "workers")
                .with_logical_id(EntityClassId(0))
                .with_variable(
                    VariableDescriptor::genuine("worker").with_logical_id(VariableId(0)),
                ),
        );
        let slot = DynamicScalarVariableSlot::with_access(
            EntityClassId(0),
            VariableId(0),
            "Task",
            "worker",
            false,
            Arc::new(Worker),
        );
        let repairs = ["advance", "alternative"]
            .into_iter()
            .enumerate()
            .map(
                |(declared_index, name)| RuntimeConflictRepairProviderBinding {
                    declared_index,
                    declared_constraints: [name.into()].into(),
                    callback: Arc::new(Repairs),
                },
            )
            .collect();
        let registry = RuntimeProviderRegistry::new(vec![], repairs, Arc::new(Repairs)).unwrap();
        let model: RuntimeModel<Self, usize, Meter, Meter> =
            RuntimeModel::new(vec![VariableSlot::DynamicScalar(slot)])
                .with_runtime_provider_registry(registry);
        let provider = DynamicConstraintProvider {
            name: "staffing",
            constraints: |_: &Self| {
                ConstraintFactory::<Self, DynamicScore>::new()
                    .for_each(source(
                        (|s: &Self| s.workers.as_slice()) as fn(&Self) -> &[Option<usize>],
                        ChangeSource::Descriptor(0),
                    ))
                    .penalize(|w: &Option<usize>| {
                        DynamicScore::hard_soft(i64::from(*w == Some(0)), 0)
                    })
                    .named("uncovered")
            },
            analyze: |plan| ScoreAnalysis {
                score: score(plan),
                constraints: vec![],
            },
        };
        try_run_dynamic_solver_with_config_parts(
            self,
            &[provider],
            descriptor,
            |s, _| s.workers.len(),
            runtime,
            cfg,
            |_| {},
            provenance,
            model,
        )?;
        Ok(())
    }
}

fn run(
    policy: SearchPolicy,
    threads: MoveThreadCount,
    trace: bool,
) -> (
    solverforge_solver::SolverTelemetry,
    Option<CandidateTraceTelemetry>,
    Vec<Option<usize>>,
) {
    static MANAGER: SolverManager<Plan> = SolverManager::new();
    let mut workers = vec![Some(0); 42];
    workers[40..].fill(Some(1));
    let (id, mut events) = MANAGER
        .solve(Plan {
            workers,
            score: None,
            policy,
            threads,
            trace,
        })
        .unwrap();
    let (summary, best) = loop {
        match events.blocking_recv().unwrap() {
            SolverEvent::Completed { solution, metadata } => {
                assert_eq!(solution.score(), Some(score(&solution)));
                break (metadata.telemetry, solution.workers);
            }
            SolverEvent::Failed { error, .. } => panic!("{error}"),
            SolverEvent::Cancelled { .. } => panic!("cancelled"),
            _ => {}
        }
    };
    let detail = MANAGER.get_telemetry_detail(id).unwrap().candidate_trace;
    MANAGER.delete(id).unwrap();
    assert!(summary.candidate_trace.is_none());
    (summary, detail, best)
}

fn evaluations(trace: &CandidateTraceTelemetry) -> Vec<&CandidatePullTelemetry> {
    trace
        .pulls
        .iter()
        .filter(|p| !p.dispositions.contains(&DiscardedSpeculative))
        .inspect(|p| assert!(p.dispositions.contains(&Evaluated)))
        .collect()
}

#[test]
fn dynamic_redirect_matches_evaluated_and_committed_repair() {
    for threads in [
        MoveThreadCount::None,
        MoveThreadCount::Count(2.try_into().unwrap()),
    ] {
        let (on, live, learned) = run(SearchPolicy::Adaptive, threads.clone(), true);
        let (off, absent, replay) = run(SearchPolicy::Adaptive, threads.clone(), false);
        let (_, control, fixed) = run(SearchPolicy::Static, threads, true);
        let (live, control) = (live.unwrap(), control.unwrap());
        assert!(!live.truncated && !control.truncated);
        assert!(absent.is_none());
        // All seven winners fit in completion telemetry. The two competing
        // repairs tie on score, so also compare the rows changed by the winner.
        assert_eq!(on.applied_move_trace.len(), 7);
        assert_eq!(off.applied_move_trace, on.applied_move_trace);
        assert_eq!(replay, learned);
        let root = |r: &solverforge_solver::SearchChoiceOutcome| r.search == 0 && r.node == 2;
        let edge = live
            .search_choices()
            .filter(root)
            .find(|r| r.redirect.is_some())
            .unwrap();
        let event = edge.redirect.unwrap();
        assert_eq!((event.updated_after, event.attempt), (18, 20));
        assert_eq!((edge.lane, event.previous_lane), (0, 1));
        for summary in [&on, &off] {
            let winner = summary
                .selector_telemetry
                .iter()
                .find(|s| s.selector_index == edge.lane)
                .unwrap();
            assert_eq!(winner.moves_applied, 7);
        }
        assert_eq!(event.before, (2, 3));
        assert_eq!(edge.final_share, Some(event.after));
        assert!(u128::from(event.after.0) * 4 > event.after.1 * 3);
        assert!(control
            .search_choices()
            .filter(root)
            .all(|r| r.redirect.is_none() && r.final_share.is_none()));

        let actual = evaluations(&live);
        let baseline = evaluations(&control);
        let at = event.attempt as usize - 1;
        assert_eq!((actual.len(), baseline.len()), (at + 1, at + 1));
        // Global pull ordinals include discarded speculative candidates.
        for (a, b) in actual[..at].iter().zip(&baseline) {
            assert_eq!(
                (a.step_index, a.selector_index),
                (b.step_index, b.selector_index)
            );
            assert_eq!(a.identity, b.identity);
            assert_eq!(a.dispositions, b.dispositions);
        }
        assert_eq!(&learned[6..8], &[Some(1), Some(0)]);
        assert_eq!(&fixed[6..8], &[Some(0), Some(2)]);
        for (trace, pulls, lane, row, value, workers) in [
            (&live, actual, edge.lane, 6, 1, learned),
            (&control, baseline, event.previous_lane, 7, 2, fixed),
        ] {
            let winner = pulls[at];
            assert_eq!(winner.step_index, 6);
            assert_eq!(winner.selector_index, Some(lane));
            assert_eq!(winner.dispositions, [Evaluated, Selected, Applied]);
            let Some(Composite(repair)) = &winner.identity else {
                panic!("expected a provider repair")
            };
            let [Operation(change)] = repair.children.as_slice() else {
                panic!("expected one scalar edit")
            };
            assert_eq!(change.components, [Unsigned(row), Unsigned(value)]);
            let mut expected = vec![Some(0); 42];
            expected[40..].fill(Some(1));
            expected[..6].fill(Some(1));
            expected[row as usize] = Some(value as usize);
            assert_eq!(workers, expected);
            let rows: Vec<_> = trace.search_choices().filter(root).collect();
            assert_eq!(rows.len(), 2);
            for choice in rows {
                let mut evaluated = 0;
                let mut applied = 0;
                for pull in pulls
                    .iter()
                    .filter(|p| p.selector_index == Some(choice.lane))
                {
                    evaluated += 1;
                    applied += u64::from(pull.dispositions.contains(&Applied));
                }
                assert_eq!(choice.evaluated, evaluated);
                assert_eq!(choice.attempts, evaluated);
                assert_eq!(choice.commits, applied);
                assert_eq!(choice.new_bests, choice.commits);
            }
        }
    }
}
