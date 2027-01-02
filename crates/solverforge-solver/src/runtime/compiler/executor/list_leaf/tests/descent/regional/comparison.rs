//! Match score calls, including the outer evaluation of each completed repair.
use super::super::super::super::{RuntimeListMove, RuntimeListMoveUndo, RuntimeListRecipe};
use super::*;
use crate::heuristic::selector::move_selector::SearchBias;
use crate::phase::localsearch::{Acceptor, HillClimbingAcceptor};
use rand::{rngs::SmallRng, seq::SliceRandom, SeedableRng};
use solverforge_config::ListRuinSourceStrategy::{Contiguous, Random};

const INITIAL: [[usize; 2]; 3] = [[3, 0], [4, 1], [5, 2]];
const SUFFIXES: [(usize, usize); 3] = [(0, 1), (1, 1), (2, 1)];
// Every regret gap, then the repaired baseline. Descent trials come on top.
const REPAIR: u64 = 3 * 6 + 2 * 7 + 8 + 1;
const GREEDY: u64 = 6 + 7 + 8;

type Outcome = ([usize; 3], SoftScore, bool);

/// Regional repair without a seed, otherwise shuffled greedy insertion until
/// it has spent the same score calls. Returns the best score and each trial.
fn compare(
    cost: fn(&[usize]) -> i64,
    descent: u64,
    seed: Option<u64>,
) -> (SoftScore, Vec<Outcome>) {
    let regional_charge = REPAIR + descent;
    let mut initial = initial_plan();
    initial.elements.truncate(6);
    initial.routes = INITIAL.into_iter().map(Vec::from).collect();
    let penalty = IncrementalUniConstraint::new(
        ConstraintRef::new("", "handoff"),
        ImpactType::Penalty,
        source(
            (|p: &ListPlan| p.routes.as_slice()) as fn(&ListPlan) -> &[Vec<usize>],
            ChangeSource::Descriptor(0),
        ),
        |_: &ListPlan, _: &Vec<usize>| true,
        move |r: &Vec<usize>| SoftScore::of(cost(r)),
        false,
    );
    let d = &mut ScoreDirector::new(initial, (penalty,));
    let before = d.calculate_score();
    let regional = seed.is_none();
    let config = MoveSelectorConfig::ListRuinMoveSelector(ListRuinMoveSelectorConfig {
        min_ruin_count: 3,
        max_ruin_count: 3,
        moves_per_step: Some(64),
        source_strategy: if regional { Random } else { Contiguous },
        max_source_routes: if regional {
            None
        } else {
            std::num::NonZeroU8::new(3)
        },
        ..Default::default()
    });
    let slot: Slot = Slot::from_static(native_slot(), 0);
    let selector = SelectorFixture::new(ListLeafKind::Ruin, &config, vec![slot], Some(5));
    let mut state = selector.selector.new_stream_state();
    let mut context = MoveStreamContext::new(3, 9, None).with_adaptive_defaults(true);
    context.bias = SearchBias::Broaden;
    let mut cursor = selector.selector.open_cursor_with_stream_state(
        &mut state,
        &selector.providers,
        d,
        context,
    );
    // Match the source coordinates before scoring. Both leaves have exactly
    // three unrestricted destinations and retain one stop on each.
    let mut candidate = loop {
        let m = cursor.next_owned_candidate(d.working_solution()).unwrap();
        match m.recipe() {
            RuntimeListRecipe::GroupRuin { plan, .. } if plan.regional => {
                assert!(regional && plan.widen);
                if plan.removed.iter().all(|&(_, pos)| pos == 1) {
                    assert_eq!(m.owners(), &[0, 1, 2]);
                    assert_eq!(plan.removed.len(), 3);
                    break m;
                }
            }
            RuntimeListRecipe::Ruin { sources, .. } if !regional => {
                if !sources.iter().all(|(_, positions)| positions == [1]) {
                    continue;
                }
                assert!(m.is_doable(d));
                let RuntimeListRecipe::Ruin {
                    access,
                    sources,
                    skip_empty_destinations,
                    destinations,
                } = m.into_recipe()
                else {
                    unreachable!()
                };
                assert!(!skip_empty_destinations);
                assert!(destinations.owners().is_none_or(|owners| owners.eq(0..3)));
                // Plain ruin chooses the best remaining stop. Singleton
                // group units instead place greedily in the supplied order.
                let plan = GroupRuinPlan {
                    removed: sources.iter().map(|(e, pos)| (e, pos[0])).collect(),
                    unit_ends: (1..=3).collect(),
                    bounds: Default::default(),
                    regional: false,
                    eliminate: false,
                    widen: false,
                    chain: false,
                    skip_empty_destinations,
                };
                assert_eq!(plan.removed.as_slice(), SUFFIXES);
                break RuntimeListMove::new(RuntimeListRecipe::GroupRuin { access, plan });
            }
            _ => assert!(regional), // Interleaved ordinary draws.
        }
    };
    let mut rng = seed.map(SmallRng::seed_from_u64);
    if regional {
        let mut short = RepairBudget::new(&|| false, Some(regional_charge - 1));
        let undo = candidate.trial(d, &mut short);
        assert!(short.interrupted && short.incomplete);
        assert!(candidate.left_solution_unchanged(&undo));
        assert_eq!(short.record.scores, regional_charge - 1);
        assert_eq!(d.working_solution().routes, INITIAL);
        assert_eq!(d.calculate_score(), before);
    }
    let mut remaining = regional_charge + 1;
    let mut outcomes = Vec::new();
    let mut best = before;
    let mut acceptor = HillClimbingAcceptor::new();
    while remaining > 0 {
        if let Some(rng) = &mut rng {
            let RuntimeListRecipe::GroupRuin { access, mut plan } = candidate.into_recipe() else {
                unreachable!()
            };
            plan.removed.shuffle(rng);
            candidate = RuntimeListMove::new(RuntimeListRecipe::GroupRuin { access, plan });
        }
        assert!(candidate.is_doable(d));
        // Even the cheapest complete repair needs 21 calls. Spend the
        // final partial allowance on its prefix, not a phantom outer score.
        let limit = remaining - u64::from(remaining > GREEDY);
        let mut budget = RepairBudget::new(&|| false, Some(limit));
        let undo = candidate.trial(d, &mut budget);
        let charged = budget.record.scores;
        if budget.interrupted {
            assert!(budget.incomplete && candidate.left_solution_unchanged(&undo));
            assert_eq!(charged, remaining);
            remaining -= charged;
            assert_eq!(d.working_solution().routes, INITIAL);
            assert_eq!(d.calculate_score(), before);
            break;
        }
        assert_eq!(charged, if regional { regional_charge } else { GREEDY });
        remaining -= charged + 1;
        let score = d.calculate_score();
        let accepted = Acceptor::<ListPlan>::is_accepted(&mut acceptor, &before, &score, None);
        let routes = &d.working_solution().routes;
        let order = [routes[0][1], routes[1][1], routes[2][1]];
        let expected = [[3, order[0]], [4, order[1]], [5, order[2]]];
        assert_eq!(routes.as_slice(), expected);
        let mut stops = order;
        stops.sort_unstable();
        assert_eq!(stops, [0, 1, 2]);
        assert_eq!(
            score,
            SoftScore::of(-routes.iter().map(|r| cost(r)).sum::<i64>())
        );
        outcomes.push((order, score, accepted));
        candidate.undo_trial(d, undo, &mut budget.record.placements);
        assert_eq!(d.working_solution().routes, INITIAL);
        assert_eq!(d.calculate_score(), before);
        if accepted && score > best {
            let steps = budget.record.placements.unwrap();
            candidate.replay(&steps, d);
            assert_eq!(d.calculate_score(), score);
            assert_eq!(d.working_solution().routes, expected);
            candidate.undo_move(d, RuntimeListMoveUndo::Ruin(steps));
            assert_eq!(d.working_solution().routes, INITIAL);
            best = score;
        }
    }
    assert_eq!(remaining, 0);
    assert_eq!(outcomes.len(), if regional { 1 } else { 3 });
    (best, outcomes)
}

#[test]
fn regional_and_seeded_greedy_share_destinations_budget_and_outer_acceptance() {
    let regional = compare(handoff_cost, 32, None);
    let optimum = ([2, 0, 1], SoftScore::of(-43), true);
    assert_eq!(regional, (optimum.1, vec![optimum]));
    let mut tied = false;
    let mut second_best = false;
    let mut rejected = false;
    for seed in 0..32 {
        let greedy = compare(handoff_cost, 32, Some(seed));
        assert_eq!(greedy, compare(handoff_cost, 32, Some(seed)));
        let (best, trials) = greedy;
        assert!(best <= regional.0);
        assert_eq!(best == regional.0, trials.contains(&optimum));
        tied |= best == regional.0;
        second_best |= best == SoftScore::of(-44);
        rejected |= trials.contains(&([2, 1, 0], SoftScore::of(-51), false));
    }
    assert!(tied && second_best && rejected);
}

#[test]
fn seeded_greedy_beats_regional_repair_when_regret_takes_a_contested_stop_first() {
    // Stop 0 has the largest regret and takes 5, which costs 11 in all.
    // Giving 5 to stop 1 costs 10, but that takes a three-way rotation: every
    // exchange costs at least 30 and sharing a route costs 200. Descent runs
    // out of moves after 24 trials, so three greedy repairs cost the same.
    let cost: fn(&[usize]) -> i64 =
        |row| assignment_cost(row, [[30, 9, 0], [10, 30, 2], [0, 0, 30]]);
    let regional = compare(cost, 24, None);
    let settled = ([1, 2, 0], SoftScore::of(-11), true);
    assert_eq!(regional, (settled.1, vec![settled]));
    let optimum = ([2, 0, 1], SoftScore::of(-10), true);
    let mut won = false;
    for seed in 0..32 {
        let (best, trials) = compare(cost, 24, Some(seed));
        assert!(best <= optimum.1);
        assert_eq!(best == optimum.1, trials.contains(&optimum));
        won |= best > regional.0;
    }
    assert!(won);
}
