#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use solverforge_core::domain::{
        DynamicListAccess, DynamicListAccessCapabilities, DynamicListMetadata,
        DynamicListMetadataCapabilities, EntityClassId, PlanningSolution, VariableId,
    };
    use solverforge_core::score::SoftScore;

    use crate::builder::context::list_access::{RouteAccess, RouteSequenceAccess, SavingsAccess};
    use crate::builder::context::{ListFixture, ListVariableSlot, SavingsMetricClassPolicy};
    use crate::heuristic::selector::nearby_list_change::DefaultCrossEntityDistanceMeter;

    #[derive(Clone, Debug)]
    struct Plan {
        score: Option<SoftScore>,
        routes: Vec<Vec<usize>>,
    }

    impl PlanningSolution for Plan {
        type Score = SoftScore;

        fn score(&self) -> Option<Self::Score> {
            self.score
        }

        fn set_score(&mut self, score: Option<Self::Score>) {
            self.score = score;
        }
    }

    #[derive(Debug)]
    struct Access;

    impl DynamicListAccess<Plan> for Access {
        fn entity_class(&self) -> EntityClassId {
            EntityClassId(0)
        }

        fn variable(&self) -> VariableId {
            VariableId(0)
        }

        fn entity_count(&self, solution: &Plan) -> usize {
            solution.routes.len()
        }

        fn element_count(&self, solution: &Plan) -> usize {
            solution
                .routes
                .iter()
                .flatten()
                .copied()
                .max()
                .map_or(0, |value| value + 1)
        }

        fn element(&self, _solution: &Plan, element_index: usize) -> Option<usize> {
            Some(element_index)
        }

        fn assigned_elements(&self, solution: &Plan) -> Vec<usize> {
            solution.routes.iter().flatten().copied().collect()
        }

        fn len(&self, solution: &Plan, row: usize) -> usize {
            solution.routes[row].len()
        }

        fn get(&self, solution: &Plan, row: usize, position: usize) -> Option<usize> {
            solution.routes.get(row)?.get(position).copied()
        }

        fn insert(&self, solution: &mut Plan, row: usize, position: usize, value: usize) {
            solution.routes[row].insert(position, value);
        }

        fn remove(&self, solution: &mut Plan, row: usize, position: usize) -> Option<usize> {
            (position < solution.routes[row].len()).then(|| solution.routes[row].remove(position))
        }

        fn capabilities(&self) -> DynamicListAccessCapabilities {
            DynamicListAccessCapabilities {
                replace: true,
                ..DynamicListAccessCapabilities::default()
            }
        }

        fn replace(&self, solution: &mut Plan, row: usize, values: Vec<usize>) -> bool {
            let Some(route) = solution.routes.get_mut(row) else {
                return false;
            };
            *route = values;
            true
        }
    }

    #[derive(Debug)]
    struct Metadata(DynamicListMetadataCapabilities);

    impl DynamicListMetadata<Plan> for Metadata {
        fn entity_class(&self) -> EntityClassId {
            EntityClassId(0)
        }

        fn variable(&self) -> VariableId {
            VariableId(0)
        }

        fn capabilities(&self) -> DynamicListMetadataCapabilities {
            self.0
        }

        fn element_owner(&self, _solution: &Plan, _element: usize) -> Option<usize> {
            None
        }

        fn construction_order_key(&self, _solution: &Plan, _element: usize) -> Option<i64> {
            None
        }

        fn precedence_duration(&self, _solution: &Plan, _element: usize) -> Option<usize> {
            None
        }

        fn extend_precedence_successors(
            &self,
            _solution: &Plan,
            _element: usize,
            _successors: &mut Vec<usize>,
        ) -> bool {
            false
        }

        fn cross_position_distance(
            &self,
            _solution: &Plan,
            _from_entity: usize,
            _from_position: usize,
            _to_entity: usize,
            _to_position: usize,
        ) -> Option<f64> {
            None
        }

        fn intra_position_distance(
            &self,
            _solution: &Plan,
            _entity: usize,
            _from_position: usize,
            _to_position: usize,
        ) -> Option<f64> {
            None
        }

        fn route_depot(&self, _solution: &Plan, _entity: usize) -> Option<usize> {
            Some(7)
        }

        fn route_distance(
            &self,
            _solution: &Plan,
            _entity: usize,
            _from: usize,
            _to: usize,
        ) -> Option<i64> {
            Some(101)
        }

        fn route_feasible(
            &self,
            _solution: &Plan,
            _entity: usize,
            _route: &[usize],
        ) -> Option<bool> {
            Some(false)
        }

        fn savings_depot(&self, _solution: &Plan, _entity: usize) -> Option<usize> {
            Some(3)
        }

        fn savings_metric_class(&self, _solution: &Plan, _entity: usize) -> Option<usize> {
            Some(11)
        }

        fn savings_distance(
            &self,
            _solution: &Plan,
            _entity: usize,
            _from: usize,
            _to: usize,
        ) -> Option<i64> {
            Some(202)
        }

        fn savings_feasible(
            &self,
            _solution: &Plan,
            _entity: usize,
            _route: &[usize],
        ) -> Option<bool> {
            Some(true)
        }
    }

    fn dynamic_slot(
        capabilities: DynamicListMetadataCapabilities,
    ) -> ListFixture<Plan, usize, DefaultCrossEntityDistanceMeter, DefaultCrossEntityDistanceMeter>
    {
        ListFixture::from_dynamic(
            solverforge_core::domain::DynamicListVariableSlot::with_access_and_metadata(
                EntityClassId(0),
                VariableId(0),
                "Vehicle",
                "visits",
                Arc::new(Access),
                Arc::new(Metadata(capabilities)),
            )
            .expect("access and metadata identities match"),
        )
    }

    #[test]
    fn dynamic_repartition_reads_nodes_and_requires_unrestricted_route_metadata() {
        let plan = Plan {
            score: None,
            routes: vec![vec![], vec![81, 13]],
        };
        let caps = DynamicListMetadataCapabilities {
            route: true,
            ..Default::default()
        };
        let slot = dynamic_slot(caps);
        let slot = slot.access();
        assert!(slot.supports_repartition());
        assert_eq!(slot.route_node(&plan, 1, 0), Some(81));
        assert_eq!(slot.route_node(&plan, 0, 0), None);
        assert_eq!(slot.route_node(&plan, 1, 2), None);
        assert_eq!(slot.route_node(&plan, 2, 0), None);
        for excluded in [
            DynamicListMetadataCapabilities {
                savings: true,
                ..Default::default()
            },
            DynamicListMetadataCapabilities {
                element_owner: true,
                ..caps
            },
            DynamicListMetadataCapabilities {
                precedence_successors: true,
                ..caps
            },
        ] {
            assert!(!dynamic_slot(excluded).access().supports_repartition());
        }
    }

    #[derive(Debug, PartialEq)]
    struct Payload;

    impl Clone for Payload {
        fn clone(&self) -> Self {
            panic!("route probes must not clone payloads")
        }
    }

    type Meter = DefaultCrossEntityDistanceMeter;
    type Typed = ListVariableSlot<Plan, Payload, Meter, Meter>;

    fn typed() -> Typed {
        Typed::new(
            "Vehicle",
            |_| unreachable!(),
            |_| unreachable!(),
            |plan, owner| plan.routes[owner].len(),
            |_, _, _| unreachable!(),
            |_, _, _, _| unreachable!(),
            |_, _, _| panic!("route probes must not materialize payloads"),
            |_, _, _, _| unreachable!(),
            |_, _, _, _| unreachable!(),
            |_, _, _, _| unreachable!(),
            |_, _, _, _| unreachable!(),
            |_, _, _| unreachable!(),
            |_, _, _, _| unreachable!(),
            |_, _| unreachable!(),
            |_, _| panic!("source keys are not route nodes"),
            |plan| plan.routes.len(),
            DefaultCrossEntityDistanceMeter,
            DefaultCrossEntityDistanceMeter,
            "visits",
            0,
            Some(|_, _| panic!("route probes must not snapshot routes")),
            Some(|plan, owner, route| plan.routes[owner] = route),
            Some(|_, owner| 90 + owner),
            Some(|_, _, from, to| (from * 100 + to) as i64),
            Some(|_, _, route| route.first() == Some(&81)),
            None,
            None,
            None,
            None,
        )
        .with_list_field(|plan, owner| &plan.routes[owner])
    }

    #[test]
    fn static_route_probes_borrow_nodes_without_payload_conversion() {
        let slot = ListFixture::from_static(typed(), 0);
        let slot = slot.access();
        let mut plan = Plan {
            score: None,
            routes: vec![vec![], vec![81, 13]],
        };
        assert!(slot.supports_repartition());
        assert_eq!(slot.route_node(&plan, 1, 1), Some(13));
        assert_eq!(slot.route_node(&plan, 0, 0), None);
        assert_eq!(slot.route_node(&plan, 1, 2), None);
        assert_eq!(slot.route_node(&plan, 2, 0), None);
        assert_eq!(slot.route_depot(&plan, 1), Ok(91));
        assert_eq!(slot.route_distance(&plan, 1, 81, 13), Ok(8113));
        assert_eq!(slot.route_feasible(&plan, 1, &[81, 13]), Ok(true));
        assert_eq!(slot.route_feasible(&plan, 1, &[13, 81]), Ok(false));
        slot.replace_route(&mut plan, 1, vec![13, 81]).unwrap();
        assert_eq!(slot.route_node(&plan, 1, 1), Some(81));
    }

    #[test]
    fn static_repartition_requires_strict_hooks_and_independent_nodes() {
        let mut implicit = typed();
        implicit.route_feasible_fn = None;
        let slot = ListFixture::from_static(implicit, 0);
        let slot = slot.access();
        assert!(slot.validate_route().is_ok());
        assert!(!slot.supports_repartition());

        let mut owned_only = typed();
        owned_only.list_field = None;
        let slot = ListFixture::from_static(owned_only, 0);
        let slot = slot.access();
        assert!(!slot.supports_repartition());
        let plan = Plan {
            score: None,
            routes: vec![vec![81]],
        };
        assert_eq!(slot.route_node(&plan, 0, 0), None);

        let mut no_distance = typed();
        no_distance.route_distance_fn = None;
        let mut no_depot = typed();
        no_depot.route_depot_fn = None;
        let mut no_read = typed();
        no_read.route_get_fn = None;
        let mut no_replace = typed();
        no_replace.route_set_fn = None;
        for excluded in [
            no_distance,
            no_depot,
            no_read,
            no_replace,
            typed().with_element_owner_fn(Some(|_, _| None)),
            typed().with_element_group_fn(Some(|_, _, _| {})),
            typed().with_precedence_hooks(None, Some(|_, _, _| {})),
            typed().with_precedence_hooks(Some(|_, _| 1), Some(|_, _, _| {})),
        ] {
            assert!(!ListFixture::from_static(excluded, 0)
                .access()
                .supports_repartition());
        }
    }

    #[test]
    fn route_and_savings_bundles_remain_independent_for_runtime_slots() {
        let slot = dynamic_slot(DynamicListMetadataCapabilities {
            route: true,
            savings: true,
            ..Default::default()
        });
        let slot = slot.access();
        let plan = Plan {
            score: None,
            routes: vec![vec![4, 9]],
        };

        assert_eq!(RouteAccess::route_depot(&slot, &plan, 0), Ok(7));
        assert_eq!(RouteAccess::route_distance(&slot, &plan, 0, 4, 9), Ok(101));
        assert_eq!(
            RouteAccess::route_feasible(&slot, &plan, 0, &[4, 9]),
            Ok(false)
        );

        assert_eq!(SavingsAccess::savings_depot(&slot, &plan, 0), Ok(3));
        assert_eq!(
            slot.savings_metric_class_policy(),
            SavingsMetricClassPolicy::ExplicitDynamicProvider
        );
        assert_eq!(SavingsAccess::savings_metric_class(&slot, &plan, 0), Ok(11));
        assert_eq!(
            SavingsAccess::savings_distance(&slot, &plan, 0, 4, 9),
            Ok(202)
        );
        assert_eq!(
            SavingsAccess::savings_feasible(&slot, &plan, 0, &[4, 9]),
            Ok(true)
        );
    }
}
