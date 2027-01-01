use super::*;

#[test]
fn stagnation_moves_a_repaired_segment_to_an_untouched_destination() {
    use crate::heuristic::selector::move_selector::SearchBias;
    let mut initial = initial_plan();
    for (end, extra, split, reverse) in [
        (4, 0, false, false),
        (70, 0, false, false),
        (4, 40, false, false),
        (70, 40, false, false),
        (23, 20, false, false),
        (4, 40, true, false),
        (4, 0, false, true),
        (70, 40, false, true),
    ] {
        initial.elements = (0..end + extra).collect();
        initial.routes = vec![vec![0, 1], vec![2], (3..end).collect()];
        if split {
            initial
                .routes
                .splice(2..2, (end..end + extra).map(|id| vec![id]));
        } else if extra != 0 {
            initial.routes.insert(2, (end..end + extra).collect());
        }
        // Regret places [1, 0] on [2]. Neither swapping the stops there nor
        // transferring just one improves the score.
        let run = if reverse { [0, 1] } else { [1, 0] };
        let penalty = IncrementalUniConstraint::new(
            ConstraintRef::new("", "handoff"),
            ImpactType::Penalty,
            source(
                (|p: &ListPlan| p.routes.as_slice()) as fn(&ListPlan) -> &[Vec<usize>],
                ChangeSource::Descriptor(0),
            ),
            |_: &ListPlan, _: &Vec<usize>| true,
            move |r: &Vec<usize>| {
                SoftScore::of(match r.as_slice() {
                    [] | [2] => 0,
                    [1, 0, 3] if !reverse => 0,
                    [0, 1, 3] if reverse => 0,
                    [id] if split && *id >= end => 0,
                    r if r.iter().copied().eq(3..end) || r.iter().copied().eq(end..end + extra) => {
                        0
                    }
                    r if end > 4 && r.iter().copied().eq((3..end).chain(run)) => 0,
                    [0, 2] | [1, 2] | [1, 0, 2] => 1,
                    _ => 10,
                })
            },
            false,
        );
        let mut d = ScoreDirector::new(initial.clone(), (penalty,));
        assert_eq!(d.calculate_score(), SoftScore::of(-10));
        let slot = Slot::from_static(native_slot(), 0);
        let config =
            MoveSelectorConfig::ListRuinMoveSelector(ListRuinMoveSelectorConfig::default());
        let selector = SelectorFixture::new(ListLeafKind::Ruin, &config, vec![slot], Some(7));
        for (bias, target) in [
            (SearchBias::Focus(0, 0), -1),
            (SearchBias::Ordinary, -1),
            (SearchBias::Broaden, 0),
            (SearchBias::Escape, 0),
        ] {
            let mut context = MoveStreamContext::default().with_adaptive_defaults(true);
            context.bias = bias;
            let mut state = selector.selector.new_stream_state();
            let mut cursor = selector.selector.open_cursor_with_stream_state(
                &mut state,
                &selector.providers,
                &d,
                context,
            );
            let m = cursor.next_owned_candidate(d.working_solution()).unwrap();
            let mut budget = RepairBudget::new(&|| false, None);
            let undo = m.trial(&mut d, &mut budget);
            assert_eq!(d.calculate_score(), SoftScore::of(target), "{bias:?}");
            assert!(budget.record.scores <= 512);
            if target == 0 {
                let expected = if end == 4 {
                    vec![run[0], run[1], 3]
                } else {
                    (3..end).chain(run).collect()
                };
                let mut routes = initial.routes.clone();
                routes[0].clear();
                *routes.last_mut().unwrap() = expected;
                assert_eq!(d.working_solution().routes, routes);
            }
            let mut replica = super::super::support::director(initial.clone());
            m.replay(m.placements(&undo).unwrap(), &mut replica);
            assert_eq!(
                replica.working_solution().routes,
                d.working_solution().routes
            );
            m.undo_move(&mut d, undo);
            assert_eq!(d.working_solution().routes, initial.routes);
            assert_eq!(d.calculate_score(), SoftScore::of(-10));
            if reverse && target == 0 && end == 4 {
                for limit in 0..budget.record.scores {
                    let mut cut = RepairBudget::new(&|| false, Some(limit));
                    let undo = m.trial(&mut d, &mut cut);
                    assert_eq!(cut.record.scores, limit);
                    assert!(cut.interrupted && m.placements(&undo).unwrap().is_empty());
                    assert_eq!(d.working_solution().routes, initial.routes);
                    m.undo_move(&mut d, undo);
                    assert_eq!(d.calculate_score(), SoftScore::of(-10));
                }
            }
        }
    }
}

#[test]
fn widened_gain_requeues_each_boundary_once_without_rescanning_empty_owners() {
    use super::super::support::slot_with_lengths;
    use crate::heuristic::r#move::list_kernel::{group_ruin_trial, GroupRuinPlan};
    use std::cell::Cell;

    const EMPTY: usize = 64;
    thread_local! {
        static READS: Cell<[usize; EMPTY]> = const { Cell::new([0; EMPTY]) };
    }
    let mut initial = initial_plan();
    initial.elements.truncate(4);
    initial.routes = vec![vec![0, 1], vec![2]];
    initial.routes.resize_with(2 + EMPTY, Vec::new);
    initial.routes.push(vec![3]);
    let slot: Slot = Slot::from_static(
        slot_with_lengths(|p, e| {
            if (2..2 + EMPTY).contains(&e) {
                let mut reads = READS.get();
                reads[e - 2] += 1;
                READS.set(reads);
            }
            p.routes[e].len()
        }),
        0,
    );
    let penalty = IncrementalUniConstraint::new(
        ConstraintRef::new("", "segment handoff"),
        ImpactType::Penalty,
        source(
            (|p: &ListPlan| p.routes.as_slice()) as fn(&ListPlan) -> &[Vec<usize>],
            ChangeSource::Descriptor(0),
        ),
        |_: &ListPlan, _: &Vec<usize>| true,
        |r: &Vec<usize>| {
            SoftScore::of(match r.as_slice() {
                [] | [2] | [3] | [1, 0, 3] => 0,
                [0, 2] | [1, 0, 2] => 1,
                [1, 2] => 2,
                [2, 1] => 3,
                _ => 10,
            })
        },
        false,
    );
    let plan = GroupRuinPlan {
        removed: [(0, 0), (0, 1)].into_iter().collect(),
        unit_ends: (1..=2).collect(),
        bounds: Default::default(),
        regional: false,
        eliminate: true,
        widen: true,
        chain: false,
        skip_empty_destinations: true,
    };
    let mut d = ScoreDirector::new(initial, (penalty,));
    assert_eq!(d.calculate_score(), SoftScore::of(-10));
    let mut budget = RepairBudget::new(&|| false, None);
    READS.set([0; EMPTY]);
    let steps = group_ruin_trial(&slot.access(), &plan, &[], &mut d, &mut budget);
    assert_eq!(READS.get(), [1; EMPTY]);
    assert_eq!(steps.as_slice(), &[(2 + EMPTY, 0, 0), (2 + EMPTY, 0, 1)]);
    assert_eq!(d.working_solution().routes[2 + EMPTY], [1, 0, 3]);
    assert_eq!(d.calculate_score(), SoftScore::of(0));

    // Regret places [1, 0, 2]. After a losing swap, the intact transfer wins
    // while 0 is still pending. Reopen 1 but do not enqueue a second 0.
    let regret = 2 * 4 + 5;
    let through_gain = 1 + 2; // repaired baseline, swap, transfer
    let head = 1 + 4 + 2 + 1 + 2; // swap, cross pair/single, local pair/single
    let suffix = 2 + 2; // cross and local singleton gaps
    assert_eq!(budget.record.scores, regret + through_gain + head + suffix);
}

#[test]
fn widened_gain_leaves_an_untried_tail_exchange_for_the_other_boundary() {
    use crate::heuristic::r#move::list_kernel::{group_ruin_trial, GroupRuinPlan};

    let mut initial = initial_plan();
    initial.elements = (0..5).collect();
    initial.routes = vec![vec![0, 1, 2], vec![3], vec![4]];
    let penalty = IncrementalUniConstraint::new(
        ConstraintRef::new("", "tail handoff"),
        ImpactType::Penalty,
        source(
            (|p: &ListPlan| p.routes.as_slice()) as fn(&ListPlan) -> &[Vec<usize>],
            ChangeSource::Descriptor(0),
        ),
        |_: &ListPlan, _: &Vec<usize>| true,
        |r: &Vec<usize>| {
            SoftScore::of(match r.as_slice() {
                // Regret places 0, 1, then 2. Swapping 0 and 2 cuts cost 10 to 5.
                [] | [3] | [4] | [3, 0] | [3, 2, 1] | [4, 2, 1] => 0,
                [4, 2] => 2,
                [3, 2] => 3,
                [2, 4] => 4,
                [4, 0] => 5,
                [3, 0, 1] => 8,
                [1, 3] | [1, 4] => 50,
                _ => 100,
            })
        },
        false,
    );
    let plan = GroupRuinPlan {
        removed: (0..3).map(|i| (0, i)).collect(),
        unit_ends: (1..=3).collect(),
        bounds: Default::default(),
        regional: false,
        eliminate: true,
        widen: true,
        chain: false,
        skip_empty_destinations: true,
    };
    let slot: Slot = Slot::from_static(native_slot(), 0);
    let mut d = ScoreDirector::new(initial, (penalty,));
    assert_eq!(d.calculate_score(), SoftScore::of(-100));
    let mut budget = RepairBudget::new(&|| false, None);
    let steps = group_ruin_trial(&slot.access(), &plan, &[], &mut d, &mut budget);
    // The head of [2, 1] spends its quota on swaps and transfers. Only the
    // later boundary at 0 can still exchange the two tails in this pass.
    assert_eq!(steps.as_slice(), &[(1, 1, 0), (2, 1, 1), (2, 1, 2)]);
    assert_eq!(
        d.working_solution().routes,
        [vec![], vec![3, 0], vec![4, 2, 1]]
    );
    assert_eq!(d.calculate_score(), SoftScore::of(0));
    let regret = 3 * 4 + 2 * 5 + 6;
    assert!(budget.record.scores <= regret + 1 + 32);
}

#[test]
fn a_long_destination_cannot_starve_the_next_repaired_boundary() {
    use crate::heuristic::selector::move_selector::SearchBias;
    let mut initial = initial_plan();
    initial.elements = (0..44).collect();
    initial.routes = vec![vec![0, 1], vec![2], vec![3], (4..44).collect()];
    let penalty = IncrementalUniConstraint::new(
        ConstraintRef::new("", "late consolidation"),
        ImpactType::Penalty,
        source(
            (|p: &ListPlan| p.routes.as_slice()) as fn(&ListPlan) -> &[Vec<usize>],
            ChangeSource::Descriptor(0),
        ),
        |_: &ListPlan, _: &Vec<usize>| true,
        |r: &Vec<usize>| {
            SoftScore::of(match r.as_slice() {
                // High regret places 0 on [3] first. Only after 1 lands on [2]
                // does moving 0 again allow both deliveries on the same route.
                [] | [2] | [3] | [0, 1, 2] => 0,
                r if r.iter().copied().eq(4..44) => 0,
                [0, 3] => 1,
                [1, 2] => 2,
                [2, 1] => 3,
                _ => 10,
            })
        },
        false,
    );
    let mut d = ScoreDirector::new(initial.clone(), (penalty,));
    assert_eq!(d.calculate_score(), SoftScore::of(-10));
    let slot = Slot::from_static(native_slot(), 0);
    let config = MoveSelectorConfig::ListRuinMoveSelector(ListRuinMoveSelectorConfig::default());
    let selector = SelectorFixture::new(ListLeafKind::Ruin, &config, vec![slot], Some(7));
    for bias in [SearchBias::Broaden, SearchBias::Escape] {
        let mut context = MoveStreamContext::default().with_adaptive_defaults(true);
        context.bias = bias;
        let mut state = selector.selector.new_stream_state();
        let mut cursor = selector.selector.open_cursor_with_stream_state(
            &mut state,
            &selector.providers,
            &d,
            context,
        );
        let m = cursor.next_owned_candidate(d.working_solution()).unwrap();
        let mut budget = RepairBudget::new(&|| false, None);
        let undo = m.trial(&mut d, &mut budget);
        assert_eq!(d.calculate_score(), SoftScore::of(0));
        assert_eq!(
            d.working_solution().routes,
            [vec![], vec![0, 1, 2], vec![3], (4..44).collect()]
        );
        assert!(budget.record.scores <= 512);
        let mut replica = super::super::support::director(initial.clone());
        m.replay(m.placements(&undo).unwrap(), &mut replica);
        assert_eq!(
            replica.working_solution().routes,
            d.working_solution().routes
        );
        m.undo_move(&mut d, undo);
        assert_eq!(d.working_solution().routes, initial.routes);
        assert_eq!(d.calculate_score(), SoftScore::of(-10));
    }
}
