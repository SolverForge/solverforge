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
        let selector = RuntimeListNeighborhoodSelector::new(
            RuntimeListNeighborhoodPlan::from_compiled(
                ListLeafKind::Ruin,
                &config,
                vec![slot],
                Some(7),
            )
            .unwrap(),
        );
        for (bias, target) in [
            (SearchBias::Focus(0, 0), -1),
            (SearchBias::Ordinary, -1),
            (SearchBias::Broaden, 0),
            (SearchBias::Escape, 0),
        ] {
            let mut context = MoveStreamContext::default().with_adaptive_defaults(true);
            context.bias = bias;
            let mut state = selector.new_stream_state();
            let mut cursor = selector.open_cursor_with_stream_state(&mut state, &d, context);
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
            m.replay(budget.record.placements.as_ref().unwrap(), &mut replica);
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
                    assert!(cut.interrupted && cut.record.placements.is_none());
                    assert_eq!(d.working_solution().routes, initial.routes);
                    m.undo_move(&mut d, undo);
                    assert_eq!(d.calculate_score(), SoftScore::of(-10));
                }
            }
        }
    }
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
    let selector = RuntimeListNeighborhoodSelector::new(
        RuntimeListNeighborhoodPlan::from_compiled(
            ListLeafKind::Ruin,
            &config,
            vec![slot],
            Some(7),
        )
        .unwrap(),
    );
    for bias in [SearchBias::Broaden, SearchBias::Escape] {
        let mut context = MoveStreamContext::default().with_adaptive_defaults(true);
        context.bias = bias;
        let mut state = selector.new_stream_state();
        let mut cursor = selector.open_cursor_with_stream_state(&mut state, &d, context);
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
        m.replay(budget.record.placements.as_ref().unwrap(), &mut replica);
        assert_eq!(
            replica.working_solution().routes,
            d.working_solution().routes
        );
        m.undo_move(&mut d, undo);
        assert_eq!(d.working_solution().routes, initial.routes);
        assert_eq!(d.calculate_score(), SoftScore::of(-10));
    }
}
