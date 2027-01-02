//! The dispatch saving only materializes after the last visit leaves.

use super::super::support::{
    descriptor, initial_plan, native_slot, selector, static_slot, ListPlan,
};
use super::{
    ListLeafKind, ListRuinMoveSelectorConfig, ListRuinSourceStrategy, Move, MoveCursor,
    MoveSelectorConfig, MoveStreamContext, NonZeroU8, RuntimeListRecipe,
};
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
    check_dispatch_cost(5, true);
}

#[test]
fn more_owners_can_score_better() {
    check_dispatch_cost(1, false);
}

fn check_dispatch_cost(dispatch: i64, improves: bool) {
    let initial = || vec![vec![0, 1], vec![2, 3, 4], vec![5, 6, 7]];
    let consolidated = || vec![vec![], vec![0, 2, 3, 4], vec![1, 5, 6, 7]];
    let director = || {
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
                    // The cheapest first insertion blocks visit 1's only cheap gap.
                    [0, 5, 6, 7] => dispatch + 1,
                    [0, 2, 3, 4] | [1, 5, 6, 7] => dispatch + 2,
                    _ => dispatch + 20,
                })
            },
            false,
        );
        ScoreDirector::with_descriptor(plan, (penalty,), descriptor(), |p, index| {
            usize::from(index == 0) * p.routes.len()
        })
    };
    let mut d = director();
    let before = d.calculate_score();
    assert_eq!(before, SoftScore::of(-3 * dispatch));
    let after = SoftScore::of(-2 * dispatch - 4);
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

    // Both repairs remove exactly visits 0 and 1 and can use only occupied
    // destinations. Contiguous greedy repair spends the cheap gap on 0;
    // whole-owner regret reserves it for 1. Omission exercises the default union.
    let contiguous = MoveSelectorConfig::ListRuinMoveSelector(ListRuinMoveSelectorConfig {
        min_ruin_count: 2,
        max_ruin_count: 2,
        max_source_list_len: Some(2),
        max_source_routes: NonZeroU8::new(1),
        moves_per_step: Some(1),
        skip_empty_destinations: true,
        source_strategy: ListRuinSourceStrategy::Contiguous,
        ..Default::default()
    });
    for move_selector in [Some(contiguous), None] {
        let eliminate = move_selector.is_none();
        let mut cfg = SolverConfig {
            random_seed: Some(7),
            move_thread_count: MoveThreadCount::None,
            search_policy: Some(if eliminate {
                SearchPolicy::Adaptive
            } else {
                SearchPolicy::Static
            }),
            phases: vec![PhaseConfig::LocalSearch(LocalSearchConfig {
                move_selector,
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
        let mut incumbent = director();
        assert_eq!(incumbent.calculate_score(), before);
        let mut scope = SolverScope::new(incumbent).with_seed(7);
        scope.enable_candidate_trace(
            CandidateTraceHeader::new(
                "dispatch".into(),
                CandidateTraceExecutionPolicy::known(
                    "test",
                    std::iter::empty::<(String, String)>(),
                ),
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
        let identity = if eliminate {
            CandidateTraceIdentity::logical_move(0, "visits", "list_eliminate", [0usize, 0, 0, 1])
        } else {
            CandidateTraceIdentity::logical_move(0, "visits", "list_ruin", [0usize, 2, 0, 1])
        };
        let repair = trace
            .pulls
            .iter()
            .find(|pull| pull.identity.as_ref() == Some(&identity))
            .expect("compiled selector must evaluate both positions of owner 0 together");
        let applied = eliminate && improves;
        let expected = if applied {
            CandidateTraceDisposition::Applied
        } else {
            CandidateTraceDisposition::AcceptorRejected
        };
        assert!(repair.dispositions.contains(&expected));
        let routes = if applied { consolidated() } else { initial() };
        assert_eq!(scope.working_solution().routes, routes);
        assert_eq!(
            scope.calculate_score(),
            if applied { after } else { before }
        );
    }
}
