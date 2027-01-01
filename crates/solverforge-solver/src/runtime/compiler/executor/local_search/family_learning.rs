//! Independent family feedback through the compiled default selector union.
use std::any::TypeId;

use crate::__bench::CompiledRuntimeRunner;
use crate::builder::context::scalar::group::bind_scalar_groups;
use crate::builder::{RuntimeModel, ScalarVariableSlot, SearchContext, ValueSource, VariableSlot};
use crate::heuristic::selector::DefaultCrossEntityDistanceMeter as Meter;
use crate::phase::construction::grouped_scalar::FAMILY_COUNT;
use crate::phase::Phase;
use crate::planning::{scalar::target::ScalarTarget, ScalarGroup};
use crate::scope::SolverScope;
use crate::stats::{CandidateTraceExecutionPolicy, CandidateTraceHeader, CandidateTracePhasePlan};
use solverforge_config::{
    AcceptorConfig, ForagerConfig, LocalSearchConfig, MoveThreadCount, PhaseConfig, SearchPolicy,
    SolverConfig, TerminationConfig,
};
use solverforge_core::domain::{
    EntityClassId, EntityCollectionExtractor, EntityDescriptor, PlanningSolution,
    SolutionDescriptor, ValueRangeType, VariableDescriptor, VariableId,
};
use solverforge_core::score::HardSoftScore;
use solverforge_scoring::stream::collection_extract::{source, ChangeSource};
use solverforge_scoring::stream::ConstraintFactory;
use solverforge_scoring::{ConstraintSet, ScoreDirector};

type Row = [Option<usize>; 2];
const N: usize = 12;
const NAMES: [&str; 2] = ["outgoing", "incoming"];

#[derive(Clone, Debug)]
struct Plan {
    rows: Vec<Row>,
    values: Vec<usize>,
    score: Option<HardSoftScore>,
}

impl PlanningSolution for Plan {
    type Score = HardSoftScore;

    fn score(&self) -> Option<Self::Score> {
        self.score
    }

    fn set_score(&mut self, score: Option<Self::Score>) {
        self.score = score;
    }
}

fn variable<const I: usize>() -> VariableDescriptor {
    VariableDescriptor::genuine(NAMES[I])
        .with_logical_id(VariableId(I))
        .with_allows_unassigned(true)
        .with_value_range_type(ValueRangeType::EntityDependent)
        .with_usize_accessors(
            |row| row.downcast_ref::<Row>().unwrap()[I],
            |row, value| row.downcast_mut::<Row>().unwrap()[I] = value,
        )
}

fn constraints(_: &Plan) -> impl ConstraintSet<Plan, HardSoftScore> {
    // BestScore must release before assigning, then finish the handoff
    // before starting another row. Each column has a singleton domain per row.
    let handoff = ConstraintFactory::<Plan, HardSoftScore>::new()
        .for_each(source(
            (|p: &Plan| p.rows.as_slice()) as fn(&Plan) -> &[Row],
            ChangeSource::Descriptor(0),
        ))
        .penalize(|row: &Row| {
            let cost = match row {
                [Some(_), None] => 3,
                [None, None] => 2,
                [None, Some(_)] => 0,
                [Some(_), Some(_)] => 4,
            };
            HardSoftScore::of(cost, 0)
        })
        .named("Handoff");
    (handoff,)
}

fn descriptor() -> SolutionDescriptor {
    SolutionDescriptor::new("Plan", TypeId::of::<Plan>()).with_entity(
        EntityDescriptor::new("Row", TypeId::of::<Row>(), "rows")
            .with_logical_id(EntityClassId(0))
            .with_extractor(Box::new(EntityCollectionExtractor::new(
                "Row",
                "rows",
                |p: &Plan| &p.rows,
                |p: &mut Plan| &mut p.rows,
            )))
            .with_variable(variable::<0>())
            .with_variable(variable::<1>()),
    )
}

#[test]
fn compiled_groups_retain_opposite_family_preferences_across_steps() {
    let slots = [0, 1].map(|i| {
        ScalarVariableSlot::new(
            0,
            i,
            "Row",
            |p: &Plan| p.rows.len(),
            NAMES[i],
            |p, row, column| p.rows[row][column],
            |p, row, column, value| p.rows[row][column] = value,
            ValueSource::EntitySlice {
                values_for_entity: |p: &Plan, row, _| &p.values[row..=row],
            },
            true,
        )
    });
    let groups = bind_scalar_groups(
        NAMES
            .into_iter()
            .map(|name| {
                ScalarGroup::assignment(name, ScalarTarget::from_descriptor_index(0, name))
                    .with_required_entity(|_: &Plan, _| false)
            })
            .collect(),
        &slots,
    );
    let model = RuntimeModel::new(slots.into_iter().map(VariableSlot::Scalar).collect())
        .with_scalar_groups(groups);
    let context: SearchContext<Plan, usize, Meter, Meter> =
        SearchContext::new(descriptor(), model, Some(7)).unwrap();
    let mut cfg = SolverConfig {
        random_seed: Some(7),
        search_policy: Some(SearchPolicy::Adaptive),
        move_thread_count: MoveThreadCount::None,
        phases: vec![PhaseConfig::LocalSearch(LocalSearchConfig {
            acceptor: Some(AcceptorConfig::HillClimbing {}),
            forager: Some(ForagerConfig::BestScore {}),
            termination: Some(TerminationConfig {
                step_count_limit: Some(2 * N as u64),
                ..Default::default()
            }),
            ..Default::default()
        })],
        ..Default::default()
    };
    let mut runner = CompiledRuntimeRunner::compile(&mut cfg, context).unwrap();
    let initial = Plan {
        rows: (0..N).map(|i| [Some(i), None]).collect(),
        values: (0..N).collect(),
        score: None,
    };
    let scores = constraints(&initial);
    let director = ScoreDirector::with_descriptor(initial, scores, descriptor(), |p, i| {
        usize::from(i == 0) * p.rows.len()
    });
    let mut scope = SolverScope::new(director).with_seed(7);
    scope.enable_candidate_trace(
        CandidateTraceHeader::new(
            "handoff".to_string(),
            CandidateTraceExecutionPolicy::known("test", std::iter::empty::<(String, String)>()),
            CandidateTracePhasePlan::known("test", std::iter::empty::<(String, String)>(), vec![]),
            None,
        ),
        16384,
    );
    scope.start_solving();
    runner.solve(&mut scope);
    assert_eq!(scope.best_score(), Some(&HardSoftScore::of(0, 0)));
    let mut trace = scope.stats().snapshot().candidate_trace.unwrap();
    assert!(!trace.truncated);
    let report = trace.choices.remove(0);
    assert_eq!(report.commits, 2 * N as u64);
    // Each compiled group has one leaf followed by its AssignmentMoveFamily lanes.
    const ASSIGN: usize = 1 + 15;
    const RELEASE: usize = 1 + 16;
    for (node, winner, other) in [(0, RELEASE, ASSIGN), (1, ASSIGN, RELEASE)] {
        let row = &report.nodes[node];
        assert_eq!(row.len(), 1 + FAMILY_COUNT);
        assert_eq!(row[winner].committed, N as u64);
        assert_eq!(row[winner].direct_gain, 4 * N as u128);
        assert_eq!(row[other].direct_gain, 0);
        let shares = &report.shares[node];
        assert!(shares[winner].unwrap().0 > shares[other].unwrap().0);
        // A redirect compares a later consumed turn against the previous
        // window. Final weights alone could be published after the last step.
        assert!(report.redirects.iter().any(|(&(id, lane), event)| {
            id == node && lane > 0 && event.attempt > event.updated_after
        }));
    }
}
