use super::*;
use crate::builder::context::scalar::group::bind_scalar_groups;
use crate::builder::{ScalarVariableSlot, ValueSource};
use crate::heuristic::selector::nearby_list_change::DefaultCrossEntityDistanceMeter as Meter;
use crate::planning::{scalar::target::ScalarTarget, ScalarGroup};
use crate::stats::choice::WorkReport;
use rand::SeedableRng;
use solverforge_core::domain::{
    EntityClassId, EntityCollectionExtractor, EntityDescriptor, PlanningSolution,
    SolutionDescriptor, ValueRangeType, VariableDescriptor, VariableId,
};
use solverforge_core::{score::SoftScore, ConstraintRef, ImpactType};
use solverforge_scoring::stream::collection_extract::{source, ChangeSource};
use solverforge_scoring::{ConstraintSet, IncrementalUniConstraint};
use std::any::TypeId;

#[derive(Clone, Debug)]
struct Plan {
    rows: Vec<Option<usize>>,
    score: Option<SoftScore>,
}

impl PlanningSolution for Plan {
    type Score = SoftScore;

    fn score(&self) -> Option<SoftScore> {
        self.score
    }

    fn set_score(&mut self, score: Option<SoftScore>) {
        self.score = score;
    }
}

fn model_descriptor() -> SolutionDescriptor {
    SolutionDescriptor::new("Plan", TypeId::of::<Plan>()).with_entity(
        EntityDescriptor::new("Row", TypeId::of::<Option<usize>>(), "rows")
            .with_logical_id(EntityClassId(0))
            .with_extractor(Box::new(EntityCollectionExtractor::new(
                "Row",
                "rows",
                |p: &Plan| &p.rows,
                |p: &mut Plan| &mut p.rows,
            )))
            .with_variable(
                VariableDescriptor::genuine("worker")
                    .with_logical_id(VariableId(0))
                    .with_allows_unassigned(true)
                    .with_value_range_type(ValueRangeType::EntityDependent)
                    .with_usize_accessors(
                        |r| *r.downcast_ref::<Option<usize>>().unwrap(),
                        |r, v| *r.downcast_mut::<Option<usize>>().unwrap() = v,
                    ),
            ),
    )
}

fn constraints(_: &Plan) -> impl ConstraintSet<Plan, SoftScore> {
    (IncrementalUniConstraint::new(
        ConstraintRef::new("", "avoid worker zero"),
        ImpactType::Penalty,
        source(
            (|p: &Plan| p.rows.as_slice()) as fn(&Plan) -> &[Option<usize>],
            ChangeSource::Descriptor(0),
        ),
        |_: &Plan, _: &Option<usize>| true,
        |row: &Option<usize>| SoftScore::of(i64::from(*row == Some(0))),
        false,
    ),)
}

fn replacement() -> Plan {
    Plan {
        rows: (0..18).map(|i| Some(if i < 8 { 1 } else { 2 })).collect(),
        score: None,
    }
}

#[derive(Debug)]
struct Blocks;

impl SolutionPartitioner<Plan> for Blocks {
    fn partition(&self, original: &Plan) -> Vec<Plan> {
        let mut left = original.clone();
        let right = left.rows.split_off(8);
        vec![
            left,
            Plan {
                rows: right,
                score: None,
            },
        ]
    }

    fn merge(&self, original: &Plan, parts: Vec<Plan>) -> Plan {
        let rows: Vec<_> = parts.into_iter().flat_map(|p| p.rows).collect();
        assert_ne!(original.rows, rows);
        Plan { rows, score: None }
    }
}

#[derive(Debug)]
enum Boundary {
    Child,
    Replace,
    Resume,
}

impl CustomSearchPhase<Plan> for Boundary {
    fn solve<D: Director<Plan>, Cb: ProgressCallback<Plan>>(
        &mut self,
        scope: &mut SolverScope<'_, Plan, D, Cb>,
    ) {
        match self {
            Self::Child => {
                let size = scope.working_solution().rows.len();
                let rows = vec![Some(if size == 8 { 1 } else { 2 }); size];
                scope.replace_working_solution_and_reinitialize(Plan { rows, score: None });
                scope.initialize_working_solution_as_best();
            }
            Self::Replace => {
                assert_ne!(scope.working_solution().rows, replacement().rows);
                scope.replace_working_solution_and_reinitialize(replacement());
                scope.update_best_solution();
            }
            Self::Resume => {
                assert_eq!(scope.working_solution().rows, replacement().rows);
                assert_eq!(scope.solution_revision(), 1);
                assert_eq!(
                    scope.working_solution_generation(),
                    scope.stats().moves_applied() + 1
                );
                // Match the fresh solve without resetting any selector or ledger.
                *scope.rng() = rand::rngs::StdRng::seed_from_u64(11);
            }
        }
    }

    fn phase_type_name(&self) -> &'static str {
        "boundary"
    }
}

fn after(boundary: Option<&str>) -> (WorkReport, Vec<CandidateTraceIdentity>, Vec<Option<usize>>) {
    // Both omitted selectors use the same compiled arena. The first phase
    // populates its assignment index and learns before the same-size write.
    let mut config = String::from("random_seed=11\nsearch_policy=\"adaptive\"\n");
    if let Some(writer) = boundary {
        config.push_str(
            r#"
[[phases]]
type="local_search"
[phases.termination]
step_count_limit=191
[phases.forager]
type="first_accepted"
"#,
        );
        config.push_str(writer);
        config.push_str(
            r#"
[[phases]]
type="custom"
name="resume"
"#,
        );
    }
    config.push_str(
        r#"
[[phases]]
type="local_search"
[phases.termination]
step_count_limit=192
[phases.forager]
type="first_accepted"
"#,
    );
    let mut cfg = SolverConfig::from_toml_str(&config).unwrap();
    cfg.move_thread_count = MoveThreadCount::None;
    let slot = ScalarVariableSlot::new(
        0,
        0,
        "Row",
        |p: &Plan| p.rows.len(),
        "worker",
        |p, i, _| p.rows[i],
        |p, i, _, v| p.rows[i] = v,
        ValueSource::EntitySlice {
            values_for_entity: |_, _, _| &[0, 1, 2],
        },
        true,
    )
    .with_candidate_values(|_, _, _| &[0, 1, 2]);
    let groups = bind_scalar_groups(
        vec![ScalarGroup::assignment(
            "assignment",
            ScalarTarget::from_descriptor_index(0, "worker"),
        )],
        &[slot],
    );
    let model = RuntimeModel::new(vec![VariableSlot::Scalar(slot)]).with_scalar_groups(groups);
    let ctx: SearchContext<Plan, usize, Meter, Meter> =
        SearchContext::new(model_descriptor(), model, Some(11)).unwrap();
    let (context, extensions) = ctx
        .defaults()
        .partitioner("blocks", |_| Blocks)
        .phase("child", |_| Boundary::Child)
        .phase("replace", |_| Boundary::Replace)
        .phase("resume", |_| Boundary::Resume)
        .into_runtime_parts();
    let graph = compile_runtime_graph(cfg, RuntimeGraphInput::new(context, extensions)).unwrap();
    let mut runner =
        CompiledRuntimePhaseRunner::try_new(CompiledRuntimeExecutor::new(graph)).unwrap();
    let descriptor = model_descriptor();
    let mut initial = replacement();
    if boundary.is_some() {
        initial.rows.fill(Some(0));
    }
    let scores = constraints(&initial);
    let scored = ScoreDirector::with_replicas(initial, scores, constraints, &descriptor, |p, _| {
        p.rows.len()
    });
    let mut scope = SolverScope::new(scored).with_seed(11);
    let empty = std::iter::empty::<(String, String)>;
    scope.enable_candidate_trace(
        CandidateTraceHeader::new(
            "membership".into(),
            CandidateTraceExecutionPolicy::known("parent", empty()),
            CandidateTracePhasePlan::known("parent", empty(), vec![]),
            None,
        ),
        4096,
    );
    scope.start_solving();
    runner.solve(&mut scope);
    let mut trace = scope.stats().snapshot().candidate_trace.unwrap();
    assert!(!trace.truncated);
    assert_eq!(trace.choices.len(), 1 + usize::from(boundary.is_some()));
    if boundary.is_some() {
        assert!(trace.choices[0]
            .nodes
            .iter()
            .flatten()
            .any(|lane| lane.credited_commits > 0));
    }
    for phase in &trace.choices {
        assert!(phase.commits > 0);
        assert!(!phase.updates.is_empty());
        assert!(phase
            .nodes
            .iter()
            .flatten()
            .any(|lane| lane.work.index_rows >= 18));
    }
    let last = trace.pulls.last().unwrap().phase_index;
    let report = trace.choices.pop().unwrap();
    let moves: Vec<_> = trace
        .pulls
        .into_iter()
        .filter(|p| {
            p.phase_index == last && p.dispositions.contains(&CandidateTraceDisposition::Applied)
        })
        .map(|p| p.identity.unwrap())
        .collect();
    assert_eq!(moves.len() as u64, report.commits);
    (report, moves, scope.working_solution().rows.clone())
}

#[test]
fn partition_merge_rebuilds_membership_and_starts_with_fresh_credit() {
    let partition = r#"
[[phases]]
type="partitioned_search"
partitioner="blocks"
thread_count={count=2}
[[phases.child_phases]]
type="custom"
name="child"
"#;
    assert_eq!(after(Some(partition)), after(None));
}

#[test]
fn working_solution_replacement_rebuilds_membership_and_starts_with_fresh_credit() {
    let replace = r#"
[[phases]]
type="custom"
name="replace"
"#;
    assert_eq!(after(Some(replace)), after(None));
}
