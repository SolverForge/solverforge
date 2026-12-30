/* Fleet cases: compiled list neighborhoods executed against the fleet
model's constraints, so they measure what a capacitated routing solve pays
per candidate, scoring included:
- `list_recreate`: the compiled list ruin-and-recreate neighborhood, every
  candidate done, scored and undone; recreate trials each removed customer
  at every position of every route, empty routes included;
- `list_scored`: nearby list change and swap and route-internal 3-opt in one
  union, every candidate done, scored and undone.

The cross-tree order hash covers the candidate sequence; scores feed the
per-tree identity hash. */

/// Does, scores and undoes a fleet candidate, folding its score.
struct FleetDoScoreUndo<'a, D>(&'a mut D, &'a mut u64);

impl<D: Director<FleetPlan>> CandidateVisitor<FleetPlan> for FleetDoScoreUndo<'_, D> {
    type Output = ();

    fn visit<M: Move<FleetPlan>>(self, candidate: MoveCandidateRef<'_, FleetPlan, M>) {
        let undo = candidate.do_move(self.0);
        let score = self.0.calculate_score();
        mix_u64(self.1, score.hard() as u64);
        mix_u64(self.1, score.soft() as u64);
        candidate.undo_move(self.0, undo);
    }
}

/// Folds a fleet candidate's logical-coordinate identity into the order hash.
struct FleetTraceFold<'a>(&'a mut u64);

impl CandidateVisitor<FleetPlan> for FleetTraceFold<'_> {
    type Output = ();

    fn visit<M: Move<FleetPlan>>(self, candidate: MoveCandidateRef<'_, FleetPlan, M>) {
        let identity = candidate
            .candidate_trace_identity()
            .expect("compiled runtime candidates expose a logical identity");
        mix_trace_identity(self.0, &identity);
    }
}

fn fleet_neighborhood(move_selector: MoveSelectorConfig) -> FleetNeighborhood {
    FleetRunner::compile(&mut local_search_config(move_selector), fleet_context())
        .expect("the fleet configuration must compile")
        .into_local_search_neighborhood()
        .expect("the fleet configuration's first phase is a local search")
}

/* Pulls every candidate of one step once for the order hash and count,
then times `iterations()` steps that do, score and undo each candidate. */
fn fleet_scored_case(case: &str, move_selector: MoveSelectorConfig) {
    measure_fleet(
        case,
        &mut fleet_director(),
        fleet_neighborhood(move_selector),
    );
}

// Reuse list storage as machine queues. Jobs run down the columns, so a
// local reorder can change completion times on several downstream machines.
fn list_precedence() {
    fn duration(_: &FleetPlan, task: usize) -> usize {
        1 + task * 7 % 13
    }
    fn successors(plan: &FleetPlan, task: usize, out: &mut Vec<usize>) {
        let next = task + FLEET_VISITS_PER_ROUTE;
        if next < fleet_element_count(plan) {
            out.push(next);
        }
    }
    fn machine(_: &FleetPlan, task: usize) -> Option<usize> {
        Some(task / FLEET_VISITS_PER_ROUTE)
    }
    let VariableSlot::List(slot) = fleet_slot() else {
        unreachable!()
    };
    let slot = slot
        .with_precedence_hooks(
            Some(|plan, task| duration(plan, *std::borrow::Borrow::<usize>::borrow(&task))),
            Some(|plan, task, out| {
                successors(plan, *std::borrow::Borrow::<usize>::borrow(&task), out)
            }),
        )
        .with_element_owner_fn(Some(|plan, task| machine(plan, *task)));
    let context = SearchContext::new(
        fleet_descriptor(),
        RuntimeModel::new(vec![VariableSlot::List(slot)]),
        Some(SEED),
    )
    .expect("the machine queues must bind");
    let selector = MoveSelectorConfig::ListPrecedenceMoveSelector(
        solverforge_config::ListPrecedenceMoveConfig {
            selection_order: CANONICAL,
            selection_metric: None,
            target: VariableTargetConfig::default(),
        },
    );
    let neighborhood = FleetRunner::compile(&mut local_search_config(selector), context)
        .expect("the precedence selector must compile")
        .into_local_search_neighborhood()
        .expect("the first phase must be local search");
    let constraints = solverforge_scoring::ListPrecedenceMakespanConstraint::new(
        solverforge_core::ConstraintRef::new("", "makespan"),
        0,
        fleet_element_count,
        duration,
        successors,
        fleet_entity_count,
        fleet_list_len,
        fleet_list_get,
    )
    .with_expected_owner(Some(machine));
    let mut director =
        ScoreDirector::with_descriptor(fleet_plan(), constraints, fleet_descriptor(), |plan, _| {
            plan.routes.len()
        });
    let initial = director.calculate_score();
    assert_eq!(initial.hard(), 0);
    assert!(initial.soft() < 0);
    measure_fleet("list_precedence", &mut director, neighborhood);
    assert_eq!(director.calculate_score(), initial);
}

fn measure_fleet(
    case: &str,
    director: &mut impl Director<FleetPlan>,
    mut neighborhood: FleetNeighborhood,
) {
    black_box(director.calculate_score());
    let mut order_hash = FNV_OFFSET;
    let mut expected_count = 0;
    {
        let mut cursor = neighborhood.open_cursor(director, step_context());
        while let Some(candidate_id) = cursor.next_candidate(director) {
            cursor
                .visit_candidate(candidate_id, FleetTraceFold(&mut order_hash))
                .expect("a pulled candidate stays live until released");
            assert!(cursor.release_candidate(candidate_id));
            expected_count += 1;
        }
    }
    assert!(expected_count > 0);
    emit(case, expected_count, || {
        let mut count = 0;
        let mut scores = FNV_OFFSET;
        for _ in 0..iterations() {
            let mut cursor = neighborhood.open_cursor(director, step_context());
            while let Some(candidate_id) = cursor.next_candidate(director) {
                cursor
                    .visit_candidate(candidate_id, FleetDoScoreUndo(director, &mut scores))
                    .expect("a pulled candidate stays live until released");
                assert!(cursor.release_candidate(candidate_id));
                count += 1;
            }
        }
        (count, order_hash, scores)
    });
}

fn list_recreate() {
    fleet_scored_case(
        "list_recreate",
        MoveSelectorConfig::ListRuinMoveSelector(ListRuinMoveSelectorConfig {
            min_ruin_count: 2,
            max_ruin_count: 6,
            moves_per_step: Some(FLEET_RECREATE_MOVES),
            selection_order: CANONICAL,
            ..ListRuinMoveSelectorConfig::default()
        }),
    );
}

fn list_scored() {
    fleet_scored_case("list_scored", fleet_union());
}

fn fleet_union() -> MoveSelectorConfig {
    MoveSelectorConfig::UnionMoveSelector(UnionMoveSelectorConfig {
        selectors: vec![
            MoveSelectorConfig::NearbyListChangeMoveSelector(NearbyListChangeMoveConfig {
                max_nearby: 8,
                selection_order: CANONICAL,
                ..NearbyListChangeMoveConfig::default()
            }),
            MoveSelectorConfig::NearbyListSwapMoveSelector(NearbyListSwapMoveConfig {
                max_nearby: 8,
                selection_order: CANONICAL,
                ..NearbyListSwapMoveConfig::default()
            }),
            MoveSelectorConfig::KOptMoveSelector(KOptMoveSelectorConfig {
                k: 3,
                min_segment_len: 1,
                max_nearby: 4,
                selection_order: CANONICAL,
                ..KOptMoveSelectorConfig::default()
            }),
        ],
        ..UnionMoveSelectorConfig::default()
    })
}
