use super::*;
use crate::builder::{context::ListFixture, ListVariableSlot};
use crate::heuristic::selector::decorator::vec_union::productivity::Productivity;
use crate::heuristic::selector::move_selector::{MoveStreamContext, UnitResourceCursor};
use crate::heuristic::selector::nearby_list_change::DefaultCrossEntityDistanceMeter as Meter;
use crate::phase::localsearch::phase::{run_observed, SequentialEvaluator};
use crate::phase::localsearch::{FirstAcceptedForager, LateAcceptanceAcceptor, MoveCursorSource};
use crate::runtime::compiler::executor::{
    CompiledListNeighborhoodLeafAdapter, RuntimeListMove, RuntimeListNeighborhoodCursor,
    RuntimeListNeighborhoodLeaf, RuntimeListNeighborhoodStreamState,
};
use crate::runtime::compiler::ListLeafKind;
use crate::scope::SolverScope;
use solverforge_config::SolverConfig;
use solverforge_core::domain::{
    EntityClassId, EntityCollectionExtractor, EntityDescriptor, PlanningSolution,
    SolutionDescriptor, VariableDescriptor, VariableId,
};
use solverforge_scoring::{Director, ScoreDirector};
use std::any::TypeId;

#[derive(Clone, Debug)]
struct Plan {
    routes: Vec<Vec<usize>>,
    score: Option<HardSoftScore>,
}
impl PlanningSolution for Plan {
    type Score = HardSoftScore;
    fn score(&self) -> Option<HardSoftScore> {
        self.score
    }
    fn set_score(&mut self, score: Option<HardSoftScore>) {
        self.score = score;
    }
}

type Leaf = RuntimeListNeighborhoodLeaf<Plan, usize, Meter, Meter>;
type Providers = crate::builder::context::ProviderStorage<Plan, usize, Meter, Meter>;
fn leaf() -> (Leaf, Providers) {
    let slot = ListVariableSlot::new(
        "Vehicle",
        |p: &Plan| p.routes.iter().map(Vec::len).sum(),
        |p| p.routes.iter().flatten().copied().collect(),
        |p, i| p.routes[i].len(),
        |p, i, j| Some(p.routes[i].remove(j)),
        |p, i, j, v| p.routes[i].insert(j, v),
        |p, i, j| p.routes[i].get(j).copied(),
        |p, i, j, v| p.routes[i][j] = v,
        |p, i, a, b| p.routes[i][a..b].reverse(),
        |p, i, a, b| p.routes[i].drain(a..b).collect(),
        |p, i, j, v| {
            p.routes[i].splice(j..j, v);
        },
        |p, i, j| p.routes[i].remove(j),
        |p, i, j, v| p.routes[i].insert(j, v),
        |_, i| i,
        |_, v| *v,
        |p| p.routes.len(),
        Meter,
        Meter,
        "visits",
        0,
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        None,
    );
    let fixture = ListFixture::from_static(slot, 0);
    (
        CompiledListNeighborhoodLeafAdapter::from_solver_config(&SolverConfig::default())
            .lower_compiled_list(
                ListLeafKind::NearbyChange,
                crate::runtime::compiler::executor::RuntimeListNeighborhoodSpec::NearbyChange {
                    max_nearby: 2,
                },
                vec![fixture.compiled],
            )
            .unwrap(),
        fixture.providers,
    )
}

// A single leaf fixes the schedule across all histories. The phase owns the
// bias handoff, evaluation, first-accepted decision and committed edit.
struct Source<'a> {
    leaf: &'a Leaf,
    providers: &'a Providers,
    state: RuntimeListNeighborhoodStreamState,
    defaults: bool,
}
impl std::fmt::Debug for Source<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.leaf.fmt(f)
    }
}
impl<'l> MoveCursorSource<Plan, RuntimeListMove<'l, Plan, usize, Meter, Meter>> for Source<'l> {
    type Resources = ();
    type Cursor<'a>
        = UnitResourceCursor<RuntimeListNeighborhoodCursor<'l, Plan, usize, Meter, Meter>>
    where
        Self: 'a;
    fn open_cursor<'a, D: Director<Plan>>(
        &'a mut self,
        _: &mut (),
        director: &D,
        context: MoveStreamContext,
    ) -> Self::Cursor<'a> {
        UnitResourceCursor::new(self.leaf.open_cursor_with_stream_state(
            &mut self.state,
            self.providers,
            director,
            context.with_adaptive_defaults(self.defaults),
        ))
    }
}

fn winner(mut h: History<HardSoftScore>, defaults: bool) -> Vec<Vec<usize>> {
    let descriptor = SolutionDescriptor::new("Plan", TypeId::of::<Plan>()).with_entity(
        EntityDescriptor::new("Vehicle", TypeId::of::<Vec<usize>>(), "routes")
            .with_logical_id(EntityClassId(0))
            .with_extractor(Box::new(EntityCollectionExtractor::new(
                "Vehicle",
                "routes",
                |p: &Plan| &p.routes,
                |p: &mut Plan| &mut p.routes,
            )))
            .with_variable(VariableDescriptor::list("visits").with_logical_id(VariableId(0))),
    );
    let plan = Plan {
        routes: vec![vec![0, 1, 2, 3], vec![4, 5, 6, 7]],
        score: None,
    };
    let director = ScoreDirector::simple(plan, descriptor, |p, _| p.routes.len());
    let mut scope = SolverScope::new(director).with_seed(7);
    scope.start_solving();
    scope.initialize_working_solution_as_best();
    let (leaf, providers) = leaf();
    let mut source = Source {
        leaf: &leaf,
        providers: &providers,
        state: leaf.new_stream_state(),
        defaults,
    };
    let commits = h.ledger.report.commits;
    run_observed(
        &mut source,
        &mut (),
        &mut LateAcceptanceAcceptor::default(),
        &mut FirstAcceptedForager::new(),
        Some(1),
        &mut SequentialEvaluator,
        &mut scope,
        &mut h,
    );
    assert_eq!(h.ledger.report.commits, commits + 1);
    scope.working_solution().routes.clone()
}

fn history() -> History<HardSoftScore> {
    let mut h = History::new(vec![vec![0, 0]], 1);
    h.ledger.protect_effects = true;
    h
}

fn commit(
    h: &mut History<HardSoftScore>,
    row: usize,
    before: HardSoftScore,
    after: HardSoftScore,
) -> Option<bool> {
    commit_against(h, row, before, after, before)
}

fn commit_against(
    h: &mut History<HardSoftScore>,
    row: usize,
    before: HardSoftScore,
    after: HardSoftScore,
    incumbent: HardSoftScore,
) -> Option<bool> {
    h.begin_step(before);
    let policy = h.ledger.policies[0].get_or_insert_with(|| Productivity::new(vec![1, 1], 0, 1));
    let lane = policy.reserve().unwrap();
    h.ledger.attempt(0, lane, true, false);
    h.ledger.consume(0, Trial::Retain(0));
    h.region(Some((0, row)));
    h.committed(0, before, incumbent, after, Some(incumbent.max(after)));
    h.finish_step()
}

fn dry(windows: usize, soft: i64) -> History<HardSoftScore> {
    let score = HardSoftScore::of(0, soft);
    let mut h = history();
    for _ in 0..windows {
        // Alternating regions avoid the independent neutral repeat trigger.
        for i in 0..16 {
            assert_eq!(
                commit(&mut h, i % 2, score, score),
                (i == 15).then_some(false)
            );
        }
    }
    h
}

fn productive() -> History<HardSoftScore> {
    let mut h = history();
    let score = HardSoftScore::of(0, -1);
    for i in 0..15 {
        assert_eq!(commit(&mut h, i % 2, score, score), None);
    }
    assert_eq!(
        commit(&mut h, 1, score, HardSoftScore::of(0, 0)),
        Some(true)
    );
    h
}

#[test]
fn failed_union_tail_only_changes_debt_when_requested() {
    use crate::heuristic::selector::decorator::UnionScheduler;
    use crate::heuristic::selector::move_selector::CandidateId;
    use crate::phase::localsearch::parallel::MAX_PARALLEL_EVALUATION_WINDOW as WIDTH;
    use crate::stats::choice::{Ledger, TurnTrace, TURN_TRACE};
    use solverforge_config::UnionSelectionOrder;

    let run = |width: usize, drain: bool| {
        let mut ledger = Ledger::new(vec![vec![0; 3]], WIDTH);
        ledger.protect_effects = true;
        ledger.start_step();
        let mut union = UnionScheduler::new(
            3,
            UnionSelectionOrder::StratifiedRandom,
            MoveStreamContext::new(1, 21, None),
            vec![1, 2, 3],
        );
        union.activate(0, &mut ledger);
        for i in 0..width {
            ledger.slot(i);
            let id = CandidateId::new(i);
            let (_, actual) = union
                .next_observed(3, 0, &mut ledger, |_, _| Some(id))
                .unwrap();
            assert_eq!(actual, id);
        }
        let failed_tail = width < WIDTH && (drain || width > 1);
        if failed_tail {
            ledger.slot(width);
            assert!(union
                .next_observed(3, 0, &mut ledger, |_, w| {
                    w.meter.probes += 1;
                    None
                })
                .is_none());
        }
        // Cancellation before dispatch still pays for the requested first pull.
        ledger.consume(0, Trial::Unscored);
        ledger.close_window(drain);
        for lane in &ledger.report.nodes[0] {
            assert_eq!(lane.failed, u64::from(drain));
            assert_eq!(lane.work.probes, u128::from(drain));
            assert_eq!(
                lane.speculative_work.probes,
                u128::from(!drain && failed_tail)
            );
        }
        TURN_TRACE.set(Some(TurnTrace::default()));
        ledger.start_step();
        let trace = TURN_TRACE.take().unwrap();
        assert_eq!(trace.debts.len(), 1);
        let policy = ledger.policies[0].as_mut().unwrap();
        let next: [usize; 6] = std::array::from_fn(|_| policy.reserve().unwrap());
        (ledger.report.consumed, trace.debts, next)
    };
    let serial = run(1, false);
    assert_eq!(run(WIDTH, false), serial);
    assert_eq!(run(WIDTH - 1, false), serial);
    assert_ne!(run(1, true).1, serial.1);
}

#[test]
fn progress_does_not_trigger_escape() {
    let ordinary = winner(history(), true);
    let focused = winner(productive(), true);
    assert_eq!(focused[0], [0, 1, 2, 3]);
    assert_ne!(focused[1], [4, 5, 6, 7]);
    assert_ne!(focused, ordinary);
    assert_eq!(winner(productive(), false), ordinary);
}

#[test]
fn neutral_cycle_changes_priority() {
    let neutral = |row| {
        let mut h = history();
        let score = HardSoftScore::of(0, 0);
        assert_eq!(commit(&mut h, 1, score, score), None);
        assert_eq!(commit(&mut h, row, score, score), None);
        h
    };
    let ordinary = winner(history(), true);
    assert_eq!(winner(neutral(0), true), ordinary);
    assert_eq!(winner(neutral(1), false), ordinary);
    let repeated = winner(neutral(1), true);
    assert_ne!(repeated, ordinary);
    assert_eq!(repeated, winner(dry(1, 0), true));

    // Alternate regions so only a returning fingerprint can broaden the next move.
    let alternating = |last| {
        let mut h = history();
        let score = HardSoftScore::of(0, 0);
        for (row, key) in [(1, 7), (0, 11), (1, last)] {
            h.fingerprint(key);
            assert_eq!(commit(&mut h, row, score, score), None);
        }
        h
    };
    assert_eq!(winner(alternating(13), true), ordinary);
    assert_eq!(winner(alternating(7), true), repeated);
    assert_eq!(winner(alternating(7), false), ordinary);
}

#[test]
fn dry_search_expands_then_recovers() {
    let ordinary = winner(history(), true);
    let broad = winner(dry(1, 0), true);
    assert_ne!(ordinary, broad);
    assert_eq!(winner(dry(2, 0), true), broad);
    assert_eq!(winner(dry(1, 0), false), ordinary);
    assert_eq!(winner(dry(2, 0), false), ordinary);
    // The same working gain must not refocus search if it only ties the best.
    let low = HardSoftScore::of(0, -1);
    let high = HardSoftScore::of(0, 0);
    let mut rebound = dry(2, 0);
    assert_eq!(commit(&mut rebound, 0, high, low), None);
    assert_eq!(commit_against(&mut rebound, 1, low, high, high), None);
    assert_eq!(rebound.bias(), SearchBias::Escape);
    assert_eq!(winner(rebound, true), broad);

    let mut recovered = dry(2, -1);
    assert_eq!(commit(&mut recovered, 1, low, high), None);
    assert_eq!(recovered.context, Context::Plateau);
    let selected = winner(recovered, true);
    assert_eq!(selected, winner(productive(), true));
    assert_ne!(selected, broad);
}
