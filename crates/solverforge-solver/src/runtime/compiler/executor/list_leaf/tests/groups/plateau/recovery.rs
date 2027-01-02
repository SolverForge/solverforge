mod ordinary_ruin;

use super::{director, initial_plan, run, ListPlan};
use crate::scope::SolverScope;
use crate::stats::choice::{TurnTrace, TURN_TRACE};
use crate::stats::{CandidateTraceDisposition, CandidateTraceIdentity, CandidateTraceTelemetry};
use solverforge_config::MoveThreadCount;
use solverforge_core::{score::SoftScore, ConstraintRef, ImpactType};
use solverforge_scoring::stream::collection_extract::{source, ChangeSource};
use solverforge_scoring::{IncrementalUniConstraint, ScoreDirector};

fn plan() -> ListPlan {
    let mut plan = initial_plan();
    plan.elements = (0..32).collect();
    plan.routes = vec![(0..16).collect(), (16..32).collect()];
    plan
}

fn winners(trace: &CandidateTraceTelemetry) -> Vec<&CandidateTraceIdentity> {
    trace
        .pulls
        .iter()
        .filter(|p| p.dispositions.contains(&CandidateTraceDisposition::Applied))
        .map(|p| p.identity.as_ref().expect("compiled list identity"))
        .collect()
}

fn rewarded(initial: ListPlan, target: &[usize], end: u64) -> CandidateTraceTelemetry {
    let reward = IncrementalUniConstraint::new(
        ConstraintRef::new("", "target route"),
        ImpactType::Reward,
        source(
            (|p: &ListPlan| p.routes.as_slice()) as fn(&ListPlan) -> &[Vec<usize>],
            ChangeSource::Descriptor(0),
        ),
        |_: &ListPlan, route: &Vec<usize>| route == target,
        |_: &Vec<usize>| SoftScore::of(1),
        false,
    );
    let scored = ScoreDirector::with_descriptor(
        initial,
        (reward,),
        super::super::super::support::descriptor(),
        |p, index| usize::from(index == 0) * p.routes.len(),
    );
    let mut recovered = SolverScope::new(scored).with_seed(7);
    run(&mut recovered, false, MoveThreadCount::None, end)
}

#[test]
fn compiled_new_best_resumes_live_families_immediately_after_two_dry_windows() {
    let flat = || SolverScope::new(director(plan())).with_seed(7);
    let mut control = flat();
    let dry = run(&mut control, false, MoveThreadCount::None, 256);
    // Every winner crosses a leaf and its union. Count only the multi-lane node.
    let union = dry.search_choices().find(|r| r.lane > 0).unwrap().node;
    let lanes: Vec<_> = dry.search_choices().filter(|r| r.node == union).collect();
    assert_eq!(lanes.iter().map(|r| r.commits).sum::<u64>(), 256);
    assert!(lanes.len() > 1);
    assert!(lanes.iter().all(|r| r.context_changes == 1));
    let ordinary: u64 = lanes.iter().map(|r| r.commits - r.plateau_commits).sum();
    let dry_moves = winners(&dry);
    assert_eq!(dry_moves.len(), 256);

    // Replay the first escape turn with a real, time-independent reward for
    // its changed route. The control keeps the same turn but earns nothing.
    let mut before = flat();
    let progress = run(&mut before, false, MoveThreadCount::None, ordinary);
    let attempts: u64 = progress
        .search_choices()
        .filter(|r| r.node == union)
        .map(|r| r.attempts)
        .sum();
    assert!(attempts >= 2 * 8 * lanes.len() as u64);
    let mut after = flat();
    let win = ordinary + 1;
    let prefix = run(&mut after, false, MoveThreadCount::None, win);
    let target = after
        .working_solution()
        .routes
        .iter()
        .zip(&before.working_solution().routes)
        .filter(|(new, old)| new != old)
        .map(|(new, _)| new)
        .max_by_key(|route| route.len())
        .expect("escape changes a route");
    let end = win + 5 * lanes.len() as u64;
    TURN_TRACE.set(Some(TurnTrace::default()));
    let trace = rewarded(plan(), target, end);
    let turns = TURN_TRACE.take().unwrap();
    let moves = winners(&trace);
    assert_eq!(moves.len(), end as usize);
    assert_eq!(moves[..win as usize], dry_moves[..win as usize]);
    let start = win as usize;
    let stop = start + lanes.len();
    assert_ne!(moves[start..stop], dry_moves[start..stop]);
    let rows: Vec<_> = trace.search_choices().filter(|r| r.node == union).collect();
    assert_eq!(rows.iter().map(|r| r.new_bests).sum::<u64>(), 1);
    assert_eq!(rows.iter().map(|r| r.plateau_commits).sum::<u64>(), 1);
    assert!(rows.iter().all(|r| r.context_changes == 2));
    // Neither context has a policy on its first opening. The next restart
    // must carry age from progress rather than the single escape turn.
    let resumed = &turns.debts[ordinary as usize - 1];
    assert!(resumed.iter().any(|&(_, age, _)| age > 1));
    assert_eq!(
        prefix.search_choices().filter(|r| r.node == union).count(),
        rows.len()
    );
    for (prior, current) in prefix
        .search_choices()
        .filter(|r| r.node == union)
        .zip(&rows)
    {
        if prior.commits > 0 {
            assert!(current.commits > prior.commits, "starved lane {prior:?}");
        }
    }
}

#[test]
fn compiled_single_region_progress_prevents_plateau_entry() {
    // Every edit has the same source region, independently of the score.
    let single = || {
        let mut p = plan();
        p.routes = vec![(0..p.elements.len()).collect()];
        p
    };
    let flat = |steps| {
        let mut scope = SolverScope::new(director(single())).with_seed(7);
        let trace = run(&mut scope, false, MoveThreadCount::None, steps);
        (trace, scope)
    };
    let (dry, _) = flat(256);
    let union = dry.search_choices().find(|r| r.lane > 0).unwrap().node;
    let lanes: Vec<_> = dry.search_choices().filter(|r| r.node == union).collect();
    assert!(lanes
        .iter()
        .all(|r| r.context_changes == 1 && r.new_bests == 0));
    let ordinary: u64 = lanes.iter().map(|r| r.commits - r.plateau_commits).sum();
    let end = ordinary + lanes.len() as u64;
    let dry_moves = winners(&dry);
    assert_eq!(dry_moves.len(), 256);
    assert!(end < 256);

    // Reward the closing move of the second window, before any escape turn.
    let (_, before_escape) = flat(ordinary);
    let productive = rewarded(single(), &before_escape.working_solution().routes[0], end);
    let moves = winners(&productive);
    assert_eq!(moves.len(), end as usize);
    let split = ordinary as usize;
    assert_eq!(moves[..split], dry_moves[..split]);
    let rows: Vec<_> = productive
        .search_choices()
        .filter(|r| r.node == union)
        .collect();
    assert_eq!(rows.iter().map(|r| r.new_bests).sum::<u64>(), 1);
    assert!(rows
        .iter()
        .all(|r| r.plateau_commits == 0 && r.context_changes == 0));
    assert_ne!(moves[split..], dry_moves[split..end as usize]);
}

#[test]
fn compiled_escape_order_is_confined_to_adaptive_defaults() {
    use super::{config, run_configured, ListLeafKind, MoveSelectorConfig};
    use solverforge_config::{SearchPolicy, UnionMoveSelectorConfig};

    for policy in [SearchPolicy::Static, SearchPolicy::Adaptive] {
        let trace = |freeze| {
            let explicit = (policy == SearchPolicy::Adaptive).then(|| {
                MoveSelectorConfig::UnionMoveSelector(UnionMoveSelectorConfig {
                    selectors: vec![
                        config(ListLeafKind::NearbyChange),
                        config(ListLeafKind::NearbySwap),
                        config(ListLeafKind::Ruin),
                    ],
                    ..Default::default()
                })
            });
            let mut scope = SolverScope::new(director(initial_plan())).with_seed(7);
            run_configured(
                &mut scope,
                freeze,
                MoveThreadCount::None,
                128,
                policy,
                explicit,
            )
        };
        let live = trace(false);
        let frozen = trace(true);
        assert_eq!(winners(&live).len(), 128);
        assert_eq!(live.pulls, frozen.pulls);
        // Explicit selectors still learn and enter plateau, but their declared
        // ordering stays intact. Static defaults never enter that context.
        assert_eq!(
            live.search_choices().any(|row| row.plateau_commits > 0),
            policy == SearchPolicy::Adaptive
        );
    }
}

#[test]
fn nearby_escape_breaks_a_neutral_cycle_only_when_owners_may_change() {
    use super::{config, native_slot, selector, ListLeafKind, Slot};
    use crate::heuristic::r#move::Move;
    use crate::heuristic::selector::move_selector::SearchBias::{self, *};
    use crate::heuristic::selector::move_selector::{MoveCursor, MoveStreamContext};

    fn identities<M: Move<ListPlan>>(moves: &[M]) -> Vec<CandidateTraceIdentity> {
        moves
            .iter()
            .map(|m| m.candidate_trace_identity().unwrap())
            .collect()
    }
    let initial = || {
        let mut plan = initial_plan();
        plan.elements = (0..4).collect();
        plan.routes = vec![vec![0, 1], vec![2, 3]];
        plan
    };
    for kind in [ListLeafKind::NearbyChange, ListLeafKind::NearbySwap] {
        for fixed in [false, true] {
            let mut slot = native_slot();
            if fixed {
                slot = slot.with_element_owner_fn(Some(|_, element| Some(*element / 2)));
            }
            let selector = selector(kind, config(kind), Slot::from_static(slot, 0));
            let open = |state: &mut _,
                        d: &ScoreDirector<ListPlan, ()>,
                        bias: SearchBias,
                        adaptive: bool| {
                let mut context =
                    MoveStreamContext::new(3, 7, None).with_adaptive_defaults(adaptive);
                context.bias = bias;
                let mut cursor = selector.selector.open_cursor_with_stream_state(
                    state,
                    &selector.providers,
                    d,
                    context,
                );
                let mut moves = Vec::new();
                while let Some(m) = cursor.next_owned_candidate(d.working_solution()) {
                    assert!(moves.len() < 32);
                    moves.push(m);
                }
                // An exhausted opening stays exhausted.
                assert!(cursor.next_owned_candidate(d.working_solution()).is_none());
                moves
            };
            let mut d = director(initial());
            let mut state = selector.selector.new_stream_state();

            // Taking the nearest move twice reverses a route and restores it.
            let ordinary = open(&mut state, &d, Ordinary, true);
            ordinary[0].do_move(&mut d);
            let turned = [vec![1, 0], vec![2, 3]];
            assert_eq!(d.working_solution().routes, turned);
            open(&mut state, &d, Ordinary, true)[0].do_move(&mut d);
            assert_eq!(d.working_solution().routes, initial().routes);

            for bias in [Broaden, Escape] {
                let stalled = open(&mut state, &d, bias, true);
                if fixed {
                    // One legal destination per stop leaves nothing to widen.
                    assert_eq!(identities(&stalled), identities(&ordinary));
                } else {
                    assert_ne!(identities(&stalled)[0], identities(&ordinary)[0]);
                }
                let explicit = open(&mut state, &d, bias, false);
                assert_eq!(identities(&explicit), identities(&ordinary));
            }

            open(&mut state, &d, Escape, true)[0].do_move(&mut d);
            let routes = &d.working_solution().routes;
            if fixed {
                assert_eq!(*routes, turned);
            } else {
                // The selected move leaves the cycle by crossing routes.
                assert!(routes[1].contains(&0), "{kind:?}: {routes:?}");
            }

            // Progress first revisits the changed route, then the same stream
            // returns to the order an unused static stream gives this plan.
            let mut fresh = selector.selector.new_stream_state();
            let expected = identities(&open(&mut fresh, &d, Ordinary, false));
            let focused = open(&mut state, &d, Focus(0, 1), true);
            assert_ne!(identities(&focused)[0], expected[0]);
            assert_eq!(identities(&open(&mut state, &d, Ordinary, true)), expected);
        }
    }
}
