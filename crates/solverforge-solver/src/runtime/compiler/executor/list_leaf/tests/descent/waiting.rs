//! Travel alone prefers the greedy route. Waiting reverses that preference.
use super::*;

fn schedule(route: &[usize]) -> (i64, i64, i64) {
    const TRAVEL: [[i64; 4]; 5] = [
        [0, 4, 1, 3],
        [5, 0, 1, 1],
        [5, 5, 0, 3],
        [4, 1, 5, 0],
        [3, 3, 1, 4], // depot
    ];
    const WINDOWS: [(i64, i64); 4] = [(5, 18), (4, 20), (2, 9), (7, 11)];
    let (mut previous, mut departure) = (4, 0);
    let (mut travel, mut waiting, mut late) = (0, 0, 0);
    for &stop in route {
        let leg = TRAVEL[previous][stop];
        let arrival = departure + leg;
        let (open, close) = WINDOWS[stop];
        let service = arrival.max(open);
        travel += leg;
        waiting += service - arrival;
        late += (service - close).max(0);
        departure = service + 1;
        previous = stop;
    }
    (travel, waiting, late)
}

#[test]
fn waiting_time_descent_trades_travel_for_less_idle_time_and_replays() {
    let scored = || {
        let mut initial = initial_plan();
        initial.elements.truncate(4);
        initial.routes = vec![vec![0, 1], vec![2, 3]];
        let penalty = IncrementalUniConstraint::new(
            ConstraintRef::new("", "service windows and waiting"),
            ImpactType::Penalty,
            source(
                (|p: &ListPlan| p.routes.as_slice()) as fn(&ListPlan) -> &[Vec<usize>],
                ChangeSource::Descriptor(0),
            ),
            |_: &ListPlan, row: &Vec<usize>| !row.is_empty(),
            |row: &Vec<usize>| {
                let (travel, waiting, late) = schedule(row);
                SoftScore::of(10 + travel + 4 * waiting + 100 * late)
            },
            false,
        );
        ScoreDirector::new(initial, (penalty,))
    };
    let mut d = scored();
    assert_eq!(d.calculate_score(), SoftScore::of(-47));
    let slot: Slot = Slot::from_static(native_slot(), 0);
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
    let mut state = selector.new_stream_state();
    let mut cursor = selector.open_cursor_with_stream_state(
        &mut state,
        &d,
        MoveStreamContext::default().with_adaptive_defaults(true),
    );
    let m = cursor.next_owned_candidate(d.working_solution()).unwrap();
    assert_eq!(m.telemetry_label(), "runtime_list_eliminate");
    // Stop 0 has positive regret, while 1 has two equally good gaps.
    // Inserting 1 last leaves it after 3. Swapping the two cuts waiting.
    assert_eq!(schedule(&[0, 2, 3, 1]), (8, 2, 0));
    let mut budget = RepairBudget::new(&|| false, None);
    let undo = m.trial(&mut d, &mut budget);
    assert_eq!(d.working_solution().routes, [vec![], vec![1, 2, 3, 0]]);
    assert_eq!(schedule(&d.working_solution().routes[1]), (11, 1, 0));
    assert_eq!(d.calculate_score(), SoftScore::of(-25));
    let mut replica = scored();
    assert_eq!(replica.calculate_score(), SoftScore::of(-47));
    m.replay(budget.record.placements.as_ref().unwrap(), &mut replica);
    assert_eq!(
        replica.working_solution().routes,
        d.working_solution().routes
    );
    assert_eq!(replica.calculate_score(), SoftScore::of(-25));
    m.undo_move(&mut d, undo);
    assert_eq!(d.working_solution().routes, [vec![0, 1], vec![2, 3]]);
    assert_eq!(d.calculate_score(), SoftScore::of(-47));
    for limit in 0..budget.record.scores {
        let mut cap = RepairBudget::new(&|| false, Some(limit));
        let rejected = m.trial(&mut d, &mut cap);
        assert!(cap.interrupted && m.left_solution_unchanged(&rejected));
        assert_eq!(cap.record.scores, limit);
        assert!(cap.record.placements.is_none());
        assert_eq!(d.working_solution().routes, [vec![0, 1], vec![2, 3]]);
        assert_eq!(d.calculate_score(), SoftScore::of(-47));
    }
}
