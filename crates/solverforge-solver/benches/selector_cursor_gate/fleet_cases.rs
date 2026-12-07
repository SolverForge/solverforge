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
    FleetRunner::compile(&local_search_config(move_selector), fleet_context())
        .expect("the fleet configuration must compile")
        .into_local_search_neighborhood()
        .expect("the fleet configuration's first phase is a local search")
}

/* Pulls every candidate of one step once for the order hash and count,
then times `iterations()` steps that do, score and undo each candidate. */
fn fleet_scored_case(case: &str, expected_count: usize, move_selector: MoveSelectorConfig) {
    let mut director = fleet_director();
    black_box(director.calculate_score());
    let mut neighborhood = fleet_neighborhood(move_selector);
    let mut order_hash = FNV_OFFSET;
    {
        let mut count = 0;
        let mut cursor = neighborhood.open_cursor(&director, step_context());
        while let Some(candidate_id) = cursor.next_candidate(&mut director) {
            cursor
                .visit_candidate(candidate_id, FleetTraceFold(&mut order_hash))
                .expect("a pulled candidate stays live until released");
            assert!(cursor.release_candidate(candidate_id));
            count += 1;
        }
        assert_eq!(count, expected_count, "{case} candidate count changed");
    }
    emit(case, expected_count, || {
        let mut count = 0;
        let mut scores = FNV_OFFSET;
        for _ in 0..iterations() {
            let mut cursor = neighborhood.open_cursor(&director, step_context());
            while let Some(candidate_id) = cursor.next_candidate(&mut director) {
                cursor
                    .visit_candidate(candidate_id, FleetDoScoreUndo(&mut director, &mut scores))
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
        FLEET_RECREATE_MOVES,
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
    fleet_scored_case(
        "list_scored",
        FLEET_SCORED_MOVES,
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
        }),
    );
}
