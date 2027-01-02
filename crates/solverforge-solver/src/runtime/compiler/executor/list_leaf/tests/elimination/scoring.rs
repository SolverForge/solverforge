//! The dispatch saving only materializes after the last visit leaves.

use super::super::support::{
    descriptor, initial_plan, native_slot, selector, static_slot, ListPlan,
};
use super::{ListLeafKind, Move, MoveCursor, MoveStreamContext, RuntimeListRecipe};
use crate::__bench::CompiledRuntimeRunner;
use crate::builder::{RuntimeModel, SearchContext, VariableSlot};
use crate::phase::Phase;
use crate::scope::SolverScope;
use crate::stats::{
    CandidateTraceDisposition, CandidateTraceExecutionPolicy, CandidateTraceHeader,
    CandidateTraceIdentity, CandidateTracePhasePlan,
};
use solverforge_config::{
    AcceptorConfig, ForagerConfig, LocalSearchConfig, MoveThreadCount, PhaseConfig, SearchPolicy,
    SolverConfig, TerminationConfig,
};
use solverforge_core::{score::SoftScore, ConstraintRef, ImpactType};
use solverforge_scoring::stream::collection_extract::{source, ChangeSource};
use solverforge_scoring::{IncrementalUniConstraint, ScoreDirector};

#[test]
fn last_element_unlocks_gain() {
    check_dispatch_cost(3, true);
}

#[test]
fn more_owners_can_score_better() {
    check_dispatch_cost(1, false);
}

fn check_dispatch_cost(dispatch: i64, improves: bool) {
    let initial = || vec![vec![0, 1], vec![2, 3, 4], vec![5, 6, 7]];
    let consolidated = || vec![vec![], vec![0, 2, 3, 4], vec![1, 5, 6, 7]];
    let mut plan = initial_plan();
    plan.routes = initial();
    let penalty = IncrementalUniConstraint::new(
        ConstraintRef::new("", "dispatch and detours"),
        ImpactType::Penalty,
        source(
            (|p: &ListPlan| p.routes.as_slice()) as fn(&ListPlan) -> &[Vec<usize>],
            ChangeSource::Descriptor(0),
        ),
        |_: &ListPlan, _: &Vec<usize>| true,
        move |route: &Vec<usize>| {
            SoftScore::of(match route.as_slice() {
                [] => 0,
                [0] | [1] | [0, 1] | [2, 3, 4] | [5, 6, 7] => dispatch,
                [0, 2, 3, 4] | [1, 5, 6, 7] => dispatch + 1,
                _ => dispatch + 20,
            })
        },
        false,
    );
    let mut d = ScoreDirector::with_descriptor(plan, (penalty,), descriptor(), |p, index| {
        usize::from(index == 0) * p.routes.len()
    });
    let before = d.calculate_score();
    assert_eq!(before, SoftScore::of(-3 * dispatch));
    let after = SoftScore::of(-2 * dispatch - 2);
    assert_eq!(after > before, improves);

    // Exercise every insertion gap for both visits against the same incumbent.
    let changes = selector(ListLeafKind::Change, static_slot(), Some(7));
    let mut state = changes.selector.new_stream_state();
    let mut cursor = changes.selector.open_cursor_with_stream_state(
        &mut state,
        &changes.providers,
        &d,
        MoveStreamContext::default(),
    );
    let mut seen = [[[false; 4]; 2]; 2];
    while let Some(m) = cursor.next_owned_candidate(d.working_solution()) {
        let RuntimeListRecipe::Change { coordinates: c, .. } = m.recipe() else {
            panic!("expected a single relocation");
        };
        if c.source_entity == 0 && c.destination_entity != 0 {
            seen[c.source_position][c.destination_entity - 1][c.destination_position] = true;
        }
        assert!(m.is_doable(&d));
        let undo = m.do_move(&mut d);
        assert!(d.calculate_score() < before, "{c:?}");
        m.undo_move(&mut d, undo);
        assert_eq!(d.working_solution().routes, initial());
        assert_eq!(d.calculate_score(), before);
    }
    assert_eq!(seen, [[[true; 4]; 2]; 2]);

    // The identical two-destination repair must be offered even when it loses.
    let ruin = selector(ListLeafKind::Ruin, static_slot(), Some(7));
    let mut state = ruin.selector.new_stream_state();
    let mut cursor = ruin.selector.open_cursor_with_stream_state(
        &mut state,
        &ruin.providers,
        &d,
        MoveStreamContext::default().with_adaptive_defaults(true),
    );
    let m = cursor.next_owned_candidate(d.working_solution()).unwrap();
    assert_eq!(m.telemetry_label(), "runtime_list_eliminate");
    assert!(m.is_doable(&d));
    let undo = m.do_move(&mut d);
    assert_eq!(d.working_solution().routes, consolidated());
    assert_eq!(d.calculate_score(), after);
    m.undo_move(&mut d, undo);
    assert_eq!(d.working_solution().routes, initial());
    assert_eq!(d.calculate_score(), before);

    // Omit the selector: the compiled default union must offer this move itself.
    let mut cfg = SolverConfig {
        random_seed: Some(7),
        move_thread_count: MoveThreadCount::None,
        search_policy: Some(SearchPolicy::Adaptive),
        phases: vec![PhaseConfig::LocalSearch(LocalSearchConfig {
            acceptor: Some(AcceptorConfig::HillClimbing {}),
            forager: Some(ForagerConfig::FirstAccepted {}),
            termination: Some(TerminationConfig {
                step_count_limit: Some(1),
                ..Default::default()
            }),
            ..Default::default()
        })],
        ..Default::default()
    };
    let model = RuntimeModel::new(vec![VariableSlot::List(native_slot())]);
    let ctx = SearchContext::new(descriptor(), model, Some(7)).unwrap();
    let mut runner = CompiledRuntimeRunner::compile(&mut cfg, ctx).unwrap();
    let mut scope = SolverScope::new(d).with_seed(7);
    scope.enable_candidate_trace(
        CandidateTraceHeader::new(
            "dispatch".into(),
            CandidateTraceExecutionPolicy::known("test", std::iter::empty::<(String, String)>()),
            CandidateTracePhasePlan::known(
                "test",
                std::iter::empty::<(String, String)>(),
                Vec::new(),
            ),
            None,
        ),
        1024,
    );
    scope.start_solving();
    runner.solve(&mut scope);
    let trace = scope.stats().snapshot().candidate_trace.unwrap();
    let elimination = trace
        .pulls
        .iter()
        .find(|pull| {
            matches!(&pull.identity, Some(CandidateTraceIdentity::Operation(op)) if op.operation == "list_eliminate")
        })
        .expect("default union must evaluate whole-owner redistribution");
    let expected = if improves {
        CandidateTraceDisposition::Applied
    } else {
        CandidateTraceDisposition::AcceptorRejected
    };
    assert!(elimination.dispositions.contains(&expected));
    let routes = if improves { consolidated() } else { initial() };
    assert_eq!(scope.working_solution().routes, routes);
    assert_eq!(scope.calculate_score(), before.max(after));
}
