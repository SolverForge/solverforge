use super::*;
use crate::heuristic::r#move::list_kernel::{
    group_ruin_trial, group_ruin_undo_move, replay_placements, GroupRuinPlan,
};

#[test]
fn regional_requeues_a_settled_pair_after_a_strict_gain() {
    // Regret places 1, 0, 2 in that order. Swap (0,1) costs 54 vs 46;
    // only after (1,2) lowers the cost to 44 does (0,1) win at 43.
    check(
        vec![vec![3, 0], vec![4, 1], vec![5, 2], vec![6, 7]],
        &[(0, 1), (1, 1), (2, 1)],
        handoff_cost,
        vec![vec![3, 2], vec![4, 0], vec![5, 1], vec![6, 7]],
        -43,
    );
}

#[test]
fn regional_moves_a_reversed_run_into_a_vacated_gap() {
    check(
        vec![vec![3, 0], vec![4, 1], vec![5, 2], vec![6, 7]],
        &[(0, 1), (1, 1), (2, 1)],
        |row| match row {
            [3..=5] | [6, 7] | [5, 2] | [4, 1, 0] => 0,
            [3, 0] | [3, 1] | [3, 0, 1] => 1,
            _ => 200,
        },
        vec![vec![3], vec![4, 1, 0], vec![5, 2], vec![6, 7]],
        0,
    );
}

#[test]
fn regional_reverses_only_the_repaired_run() {
    check(
        vec![vec![4, 0, 1], vec![5, 2], vec![6, 3], vec![7]],
        &[(0, 1), (0, 2), (1, 1), (2, 1)],
        |row| match row {
            [4..=7] | [4, 3, 2, 1, 0] => 0,
            [4, 0] | [4, 0, 1] | [4, 0, 1, 2] | [4, 0, 1, 2, 3] => 1,
            _ => 200,
        },
        vec![vec![4, 3, 2, 1, 0], vec![5], vec![6], vec![7]],
        0,
    );
}

#[test]
fn regional_relocates_one_stop_after_a_later_placement() {
    // Once 2 lands beside 4, the earlier placement of 0 can improve. Moving
    // 0 alone to the gap before 4 yields the cheapest complete assignment.
    check(
        vec![vec![3, 0], vec![4, 1], vec![5, 2], vec![6, 7]],
        &[(0, 1), (1, 1), (2, 1)],
        |row| match row {
            [3..=5] | [6, 7] | [3, 0] | [3, 1] | [0, 4, 2] => 0,
            [3, 0, 1] => 1,
            [4, 2] => 2,
            _ => 200,
        },
        vec![vec![3, 1], vec![0, 4, 2], vec![5], vec![6, 7]],
        0,
    );
}

fn handoff_cost(row: &[usize]) -> i64 {
    match row {
        [3..=5] | [6, 7] => 0,
        [e @ 3..=5, x @ 0..=2] => [[17, 24, 21], [5, 4, 10], [26, 17, 25]][e - 3][*x],
        _ => 200,
    }
}

#[test]
fn regional_and_seeded_greedy_share_destinations_budget_and_outer_acceptance() {
    use crate::heuristic::r#move::list_kernel::group_ruin_is_doable;
    use crate::phase::localsearch::{Acceptor, HillClimbingAcceptor};
    use rand::{rngs::SmallRng, seq::SliceRandom, SeedableRng};

    // One contiguous suffix per owner. With no other owners, both kernels
    // consider exactly the same destinations, including the original source.
    let mut initial = initial_plan();
    initial.elements.truncate(6);
    initial.routes = vec![vec![3, 0], vec![4, 1], vec![5, 2]];
    let penalty = IncrementalUniConstraint::new(
        ConstraintRef::new("", "handoff"),
        ImpactType::Penalty,
        source(
            (|p: &ListPlan| p.routes.as_slice()) as fn(&ListPlan) -> &[Vec<usize>],
            ChangeSource::Descriptor(0),
        ),
        |_: &ListPlan, _: &Vec<usize>| true,
        |r: &Vec<usize>| SoftScore::of(handoff_cost(r)),
        false,
    );
    let mut d = ScoreDirector::new(initial, (penalty,));
    let before = d.calculate_score();
    assert_eq!(before, SoftScore::of(-46));
    let slot: Slot = Slot::from_static(native_slot(), 0);
    let access = slot.access();
    // Three regret rounds, one repaired baseline and up to 32 descent trials.
    const CAP: u64 = 3 * 6 + 2 * 7 + 8 + 1 + 32;
    let mut trial = |seed: Option<u64>| {
        let mut plan = GroupRuinPlan {
            removed: (0..3).map(|owner| (owner, 1)).collect(),
            unit_ends: (1..=3).collect(),
            bounds: Default::default(),
            regional: seed.is_none(),
            eliminate: false,
            widen: true,
            chain: false,
            skip_empty_destinations: false,
        };
        // Ordinary group repair greedily places singletons in plan order.
        if let Some(seed) = seed {
            plan.removed.shuffle(&mut SmallRng::seed_from_u64(seed));
        }
        let owners = plan.sorted_owners();
        if seed.is_none() {
            let mut short = RepairBudget::new(&|| false, Some(CAP - 1));
            assert!(
                group_ruin_trial(&access, &plan, owners.as_slice(), &mut d, &mut short).is_empty()
            );
            assert!(short.interrupted);
            assert_eq!(short.record.scores, CAP - 1);
            assert_eq!(d.working_solution().routes, [[3, 0], [4, 1], [5, 2]]);
            assert_eq!(d.calculate_score(), before);
        }
        let mut budget = RepairBudget::new(&|| false, Some(CAP));
        assert!(group_ruin_is_doable(
            &access,
            &plan,
            owners.as_slice(),
            &d,
            &mut budget
        ));
        let steps = group_ruin_trial(&access, &plan, owners.as_slice(), &mut d, &mut budget);
        assert!(!budget.interrupted);
        assert_eq!(steps.len(), 3);
        let score = d.calculate_score();
        let accepted = Acceptor::<ListPlan>::is_accepted(
            &mut HillClimbingAcceptor::new(),
            &before,
            &score,
            None,
        );
        let routes = &d.working_solution().routes;
        let order = [routes[0][1], routes[1][1], routes[2][1]];
        group_ruin_undo_move(&access, &plan, &steps, &mut d);
        assert_eq!(d.working_solution().routes, [[3, 0], [4, 1], [5, 2]]);
        assert_eq!(d.calculate_score(), before);
        if seed.is_some() {
            assert_eq!(budget.record.scores, 6 + 7 + 8);
        } else {
            assert_eq!(budget.record.scores, CAP);
        }
        (order, score, accepted)
    };
    let regional = trial(None);
    assert_eq!(regional, ([2, 0, 1], SoftScore::of(-43), true));
    let greedy = (0..32).map(|seed| trial(Some(seed))).collect::<Vec<_>>();
    assert_eq!(trial(Some(0)), greedy[0]);
    assert!(greedy.contains(&regional));
    assert!(greedy.contains(&([0, 2, 1], SoftScore::of(-44), true)));
    assert!(greedy.contains(&([2, 1, 0], SoftScore::of(-51), false)));
}

fn check(
    routes: Vec<Vec<usize>>,
    removed: &[(usize, usize)],
    cost: fn(&[usize]) -> i64,
    expected: Vec<Vec<usize>>,
    final_score: i64,
) {
    let mut initial = initial_plan();
    initial.routes = routes;
    thread_local! { static ROWS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }
    let scored = || {
        let penalty = IncrementalUniConstraint::new(
            ConstraintRef::new("", "regional"),
            ImpactType::Penalty,
            source(
                (|p: &ListPlan| p.routes.as_slice()) as fn(&ListPlan) -> &[Vec<usize>],
                ChangeSource::Descriptor(0),
            ),
            |_: &ListPlan, _: &Vec<usize>| true,
            move |r: &Vec<usize>| {
                ROWS.with(|rows| rows.set(rows.get() + 1));
                SoftScore::of(cost(r))
            },
            false,
        );
        ScoreDirector::new(initial.clone(), (penalty,))
    };
    let plan = GroupRuinPlan {
        removed: removed.iter().copied().collect(),
        unit_ends: (1..=removed.len() as u16).collect(),
        bounds: Default::default(),
        regional: true,
        eliminate: false,
        widen: true,
        chain: false,
        skip_empty_destinations: false,
    };
    let slot: Slot = Slot::from_static(native_slot(), 0);
    let slot = slot.access();
    let mut d = scored();
    let before = d.calculate_score();
    let mut budget = RepairBudget::new(&|| false, None);
    ROWS.with(|rows| rows.set(0));
    let steps = group_ruin_trial(
        &slot,
        &plan,
        plan.sorted_owners().as_slice(),
        &mut d,
        &mut budget,
    );
    // One score per regret gap and remaining singleton, then the repaired
    // baseline and at most 32 descent scores.
    let n = removed.len();
    let gaps = initial.routes[..3]
        .iter()
        .map(|r| r.len() + 1)
        .sum::<usize>()
        - n;
    let repair: usize = (0..n).map(|i| (n - i) * (gaps + i)).sum();
    assert!((1..=33).contains(&(budget.record.scores as usize - repair)));
    // Each gap can touch one route twice. A descent trial changes at most
    // two routes, once each way, even with multiple removed stops per route.
    let attempts = budget.record.scores as usize - repair - 1;
    // Both retracting the old row and inserting its replacement call the scorer.
    let limit = 2 * (2 * n + 2 * repair + 4 * attempts);
    let visits = ROWS.with(|rows| rows.get());
    assert!(visits <= limit, "{visits} rescored rows exceed {limit}");
    assert_eq!(d.working_solution().routes, expected);
    assert_eq!(d.calculate_score(), SoftScore::of(final_score));
    let mut replica = scored();
    replica.calculate_score();
    replay_placements(&slot, &plan.removed, &plan.unit_ends, &steps, &mut replica);
    assert_eq!(replica.working_solution().routes, expected);
    assert_eq!(replica.calculate_score(), SoftScore::of(final_score));
    group_ruin_undo_move(&slot, &plan, &steps, &mut d);
    assert_eq!(d.working_solution().routes, initial.routes);
    assert_eq!(d.calculate_score(), before);
    for limit in 0..budget.record.scores {
        let mut cap = RepairBudget::new(&|| false, Some(limit));
        assert!(group_ruin_trial(
            &slot,
            &plan,
            plan.sorted_owners().as_slice(),
            &mut d,
            &mut cap
        )
        .is_empty());
        assert!(cap.interrupted);
        assert_eq!(cap.record.scores, limit);
        assert_eq!(d.working_solution().routes, initial.routes);
        assert_eq!(d.calculate_score(), before);
    }
}
