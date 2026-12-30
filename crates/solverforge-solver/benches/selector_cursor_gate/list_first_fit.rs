/* Unannotated list construction. Compare completed placements rather than
trials: a hard conflict can trigger a second insertion. Owner choice and
work counts must repeat within a tree; the order in which the source is
consumed must match across trees. */
fn list_first_fit() {
    const STOPS: usize = 500;
    let mut runners = (0..iterations())
        .map(|_| {
            let VariableSlot::List(slot) = fleet_slot() else {
                unreachable!()
            };
            #[cfg(feature = "candidate")]
            let slot = slot.with_generated_list_access();
            let context = SearchContext::new(
                fleet_descriptor(),
                RuntimeModel::new(vec![VariableSlot::List(slot)]),
                Some(SEED),
            )
            .unwrap();
            FleetRunner::compile(&mut construction_config(), context).unwrap()
        })
        .collect::<Vec<_>>();
    emit("list_first_fit", STOPS, || {
        let mut count = 0;
        let mut order = FNV_OFFSET;
        let mut identity = FNV_OFFSET;
        for runner in &mut runners {
            let plan = FleetPlan {
                routes: (0..STOPS / 10)
                    .map(|_| FleetRoute { visits: Vec::new() })
                    .collect(),
                customers: (0..STOPS).map(|id| FleetCustomer { id }).collect(),
                score: None,
            };
            let constraints = ConstraintFactory::<FleetPlan, HardSoftScore>::new()
                .for_each(source(
                    fleet_routes as fn(&FleetPlan) -> &[FleetRoute],
                    ChangeSource::Descriptor(0),
                ))
                .penalize(|r: &FleetRoute| {
                    HardSoftScore::of(
                        r.visits.len().saturating_sub(12) as i64,
                        r.visits
                            .windows(2)
                            .map(|p| p[0].abs_diff(p[1]) as i64)
                            .sum(),
                    )
                })
                .named("Stop limit and distance");
            let director =
                ScoreDirector::with_descriptor(plan, constraints, fleet_descriptor(), |p, _| {
                    p.routes.len()
                });
            let mut scope = SolverScope::new(director);
            scope.start_solving();
            runner.solve(&mut scope);
            let mut next = 0;
            let mut excess = 0;
            let mut distance = 0;
            for (owner, route) in scope.working_solution().routes.iter().enumerate() {
                excess += route.visits.len().saturating_sub(12);
                distance += route.visits.len().saturating_sub(1);
                for &stop in route.visits.iter().rev() {
                    assert_eq!(stop, next);
                    mix(&mut order, stop);
                    mix(&mut identity, owner);
                    next += 1;
                }
            }
            assert_eq!(next, STOPS);
            assert_eq!(
                scope.current_score().copied(),
                Some(HardSoftScore::of(-(excess as i64), -(distance as i64)))
            );
            mix_u64(&mut identity, scope.stats().moves_generated());
            mix_u64(&mut identity, scope.stats().score_calculations());
            count += scope.stats().moves_applied() as usize;
        }
        (count, order, identity)
    });
}
