use super::*;
use crate::builder::context::scalar::group::bind_scalar_groups;
use crate::planning::ScalarGroup;
use crate::stats::choice::WorkReport;
use crate::stats::{CandidateTraceDisposition, CandidateTraceIdentity};
use solverforge_config::MoveThreadCount;
use solverforge_scoring::stream::collection_extract::{source, ChangeSource};
use solverforge_scoring::{ConstraintSet, ScoreDirector};
type Slot = (Option<usize>, usize);
use solverforge_scoring::stream::{
    collector::{consecutive_runs, Runs},
    ConstraintFactory,
};
#[derive(Clone, Debug)]
struct Schedule {
    slots: Vec<(Option<usize>, usize)>,
    score: Option<HardSoftScore>,
}
impl solverforge_core::domain::PlanningSolution for Schedule {
    type Score = HardSoftScore;
    fn score(&self) -> Option<HardSoftScore> {
        self.score
    }
    fn set_score(&mut self, score: Option<HardSoftScore>) {
        self.score = score;
    }
}
fn schedule_descriptor() -> SolutionDescriptor {
    SolutionDescriptor::new("Schedule", TypeId::of::<Schedule>()).with_entity(
        EntityDescriptor::new("Slot", TypeId::of::<Slot>(), "slots")
            .with_logical_id(EntityClassId(0))
            .with_extractor(Box::new(EntityCollectionExtractor::new(
                "Slot",
                "slots",
                |plan: &Schedule| &plan.slots,
                |plan: &mut Schedule| &mut plan.slots,
            )))
            .with_variable(
                VariableDescriptor::genuine("line")
                    .with_logical_id(VariableId(0))
                    .with_allows_unassigned(true)
                    .with_value_range_type(ValueRangeType::EntityDependent)
                    .with_usize_accessors(
                        |shift| shift.downcast_ref::<Slot>().unwrap().0,
                        |shift, value| shift.downcast_mut::<Slot>().unwrap().0 = value,
                    ),
            ),
    )
}

fn constraints(_: &Schedule) -> impl ConstraintSet<Schedule, HardSoftScore> {
    let penalty = ConstraintFactory::<Schedule, HardSoftScore>::new()
        .for_each(source(
            (|s: &Schedule| s.slots.as_slice()) as fn(&Schedule) -> &[(Option<usize>, usize)],
            ChangeSource::Descriptor(0),
        ))
        .group_by(
            |slot: &(Option<usize>, usize)| slot.0,
            consecutive_runs(|slot: &(Option<usize>, usize)| slot.1 as i64),
        )
        .penalize(|line: &Option<usize>, runs: &Runs| {
            HardSoftScore::of(0, i64::from(*line == Some(1) && runs.len() > 1))
        })
        .named("Line one fragmentation");

    let coverage = ConstraintFactory::<Schedule, HardSoftScore>::new()
        .for_each(source(
            (|s: &Schedule| s.slots.as_slice()) as fn(&Schedule) -> &[Slot],
            ChangeSource::Descriptor(0),
        ))
        .group_by(
            |slot: &Slot| slot.0,
            solverforge_scoring::stream::collector::count(),
        )
        .penalize(|line: &Option<usize>, n: &usize| {
            HardSoftScore::of(n.abs_diff(if *line == Some(1) { 3 } else { 2 }) as i64, 0)
        })
        .named("Line coverage");
    (coverage, penalty)
}
fn trajectory(workers: usize) -> (WorkReport, Vec<CandidateTraceIdentity>) {
    let mut cfg = SolverConfig::from_toml_str(
        r#"
random_seed=7
search_policy="adaptive"
[[phases]]
type="local_search"
[phases.termination]
step_count_limit=128
"#,
    )
    .unwrap();
    cfg.move_thread_count = if workers == 1 {
        MoveThreadCount::None
    } else {
        MoveThreadCount::Count(workers.try_into().unwrap())
    };
    let slot = ScalarVariableSlot::new(
        0,
        0,
        "Slot",
        |s: &Schedule| s.slots.len(),
        "line",
        |s, i, _| s.slots[i].0,
        |s, i, _, v| s.slots[i].0 = v,
        ValueSource::EntitySlice {
            values_for_entity: |_, _, _| &[0, 1],
        },
        true,
    );
    let group = bind_scalar_groups(
        vec![
            ScalarGroup::assignment("line", ScalarTarget::from_descriptor_index(0, "line"))
                .with_required_entity(|_: &Schedule, _| true)
                .with_sequence_key(|s: &Schedule, i, _| Some(s.slots[i].1)),
        ],
        &[slot],
    )
    .remove(0);

    let model = RuntimeModel::new(vec![VariableSlot::Scalar(slot)]).with_scalar_groups(vec![group]);
    let context: SearchContext<Schedule, usize, Meter, Meter> =
        SearchContext::new(schedule_descriptor(), model, Some(7)).unwrap();
    let mut runner = CompiledRuntimeRunner::compile(&mut cfg, context).unwrap();
    let descriptor = schedule_descriptor();
    let initial = Schedule {
        slots: vec![
            (Some(0), 0),
            (Some(1), 1),
            (Some(0), 2),
            (Some(1), 3),
            (Some(1), 6),
        ],
        score: None,
    };
    let scores = constraints(&initial);
    let director =
        ScoreDirector::with_replicas(initial, scores, constraints, &descriptor, |s, i| {
            usize::from(i == 0) * s.slots.len()
        });
    let mut scope = SolverScope::new(director).with_seed(7);

    use crate::stats::{
        CandidateTraceExecutionPolicy, CandidateTraceHeader, CandidateTracePhasePlan,
    };
    scope.enable_candidate_trace(
        CandidateTraceHeader::new(
            "compiled-choices".to_string(),
            CandidateTraceExecutionPolicy::known("test", std::iter::empty::<(String, String)>()),
            CandidateTracePhasePlan::known(
                "test",
                std::iter::empty::<(String, String)>(),
                Vec::new(),
            ),
            None,
        ),
        16384,
    );
    scope.start_solving();
    runner.solve(&mut scope);
    assert_eq!(scope.best_score(), Some(&HardSoftScore::of(0, 0)));
    let best = scope.best_solution().unwrap();
    let mut loads = [0; 2];
    let mut points = vec![];
    for &(line, point) in &best.slots {
        loads[line.unwrap()] += 1;
        if line == Some(1) {
            points.push(point);
        }
    }
    assert_eq!(loads, [2, 3]);
    assert!(points.windows(2).all(|p| p[0] + 1 == p[1]));
    let mut trace = scope.stats().snapshot().candidate_trace.unwrap();
    assert!(!trace.truncated);
    let moves: Vec<_> = trace
        .pulls
        .into_iter()
        .filter(|p| p.dispositions.contains(&CandidateTraceDisposition::Applied))
        .map(|p| p.identity.unwrap())
        .collect();
    let report = trace.choices.remove(0);
    assert_eq!(moves.len() as u64, report.commits);
    assert!(report
        .updates
        .iter()
        .any(|(_, w)| w.windows(2).any(|p| p[0] != p[1])));
    (report, moves)
}
#[test]
fn learned_line_repair_preserves_coverage_and_replays() {
    let (serial, moves) = trajectory(1);
    for workers in [2, 4] {
        let (parallel, actual) = trajectory(workers);
        assert_eq!(moves, actual);
        assert_eq!(serial.consumed, parallel.consumed);
        assert_eq!(serial.updates, parallel.updates);
    }
}
