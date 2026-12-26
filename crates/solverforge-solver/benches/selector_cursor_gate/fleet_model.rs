/* The fleet gate model: customers with demands on vehicle routes held as
plain value lists, scored like a capacitated vehicle routing model: a
customer missing from every route (an existence check over the flattened
routes), each route's overload and each route's distance. Declared by hand,
the way generated model code declares one. */

const FLEET_ROUTES: usize = 24;
const FLEET_EMPTY_ROUTES: usize = 8;
const FLEET_VISITS_PER_ROUTE: usize = 12;
const FLEET_CAPACITY: i64 = 70;
const FLEET_RECREATE_MOVES: usize = 16;

#[derive(Clone, Debug)]
struct FleetRoute {
    visits: Vec<usize>,
}

#[derive(Clone, Debug)]
struct FleetCustomer {
    id: usize,
}

#[derive(Clone, Debug)]
struct FleetPlan {
    routes: Vec<FleetRoute>,
    customers: Vec<FleetCustomer>,
    score: Option<HardSoftScore>,
}

impl PlanningSolution for FleetPlan {
    type Score = HardSoftScore;

    fn score(&self) -> Option<Self::Score> {
        self.score
    }

    fn set_score(&mut self, score: Option<Self::Score>) {
        self.score = score;
    }

    #[cfg(feature = "candidate")]
    fn generated_list_owner_count(&self, _: usize) -> usize {
        self.routes.len()
    }

    #[cfg(feature = "candidate")]
    fn generated_list(&self, _: usize, owner: usize) -> Option<&[usize]> {
        self.routes.get(owner).map(|r| r.visits.as_slice())
    }

    #[cfg(feature = "candidate")]
    fn generated_list_mut(&mut self, _: usize, owner: usize) -> Option<&mut Vec<usize>> {
        self.routes.get_mut(owner).map(|r| &mut r.visits)
    }
}

impl CrossEntityDistanceMeter<FleetPlan> for PositionDistanceMeter {
    fn distance(
        &self,
        _solution: &FleetPlan,
        source_entity: usize,
        source_position: usize,
        destination_entity: usize,
        destination_position: usize,
    ) -> f64 {
        source_entity.abs_diff(destination_entity) as f64 * 100.0
            + source_position.abs_diff(destination_position) as f64
    }
}

type FleetContext = SearchContext<FleetPlan, usize, PositionDistanceMeter, PositionDistanceMeter>;
type FleetRunner =
    CompiledRuntimeRunner<FleetPlan, usize, PositionDistanceMeter, PositionDistanceMeter>;
type FleetNeighborhood =
    CompiledNeighborhood<FleetPlan, usize, PositionDistanceMeter, PositionDistanceMeter>;
type FleetSlot = VariableSlot<FleetPlan, usize, PositionDistanceMeter, PositionDistanceMeter>;

/// Node 0 is the depot; customer `c` is node `c + 1`.
fn fleet_travel(from: usize, to: usize) -> i64 {
    ((from * 31 + to * 17) % 41) as i64 + from.abs_diff(to) as i64
}

fn fleet_distance(route: &FleetRoute) -> i64 {
    let mut previous = 0;
    let mut total = 0;
    for &customer in &route.visits {
        total += fleet_travel(previous, customer + 1);
        previous = customer + 1;
    }
    total + fleet_travel(previous, 0)
}

fn fleet_routes(plan: &FleetPlan) -> &[FleetRoute] {
    plan.routes.as_slice()
}

fn fleet_customers(plan: &FleetPlan) -> &[FleetCustomer] {
    plan.customers.as_slice()
}

/* Route rows see only their route, so they read demands from problem data
set once, the way a routing model reads its shared problem data. */
static FLEET_DEMANDS: OnceLock<Vec<i64>> = OnceLock::new();

fn fleet_demand(customer: usize) -> i64 {
    FLEET_DEMANDS
        .get()
        .expect("fleet demands are set before scoring")[customer]
}

fn fleet_route_load(route: &FleetRoute) -> i64 {
    route
        .visits
        .iter()
        .map(|&customer| fleet_demand(customer))
        .sum()
}

fn fleet_constraints() -> impl ConstraintSet<FleetPlan, HardSoftScore> {
    let factory = ConstraintFactory::<FleetPlan, HardSoftScore>::new;
    let routes = || {
        source(
            fleet_routes as fn(&FleetPlan) -> &[FleetRoute],
            ChangeSource::Descriptor(0),
        )
    };
    (
        factory()
            .for_each(source(
                fleet_customers as fn(&FleetPlan) -> &[FleetCustomer],
                ChangeSource::Static,
            ))
            .if_not_exists((
                factory()
                    .for_each(routes())
                    .flattened(|route: &FleetRoute| &route.visits),
                equal_bi(
                    |customer: &FleetCustomer| customer.id,
                    |visit: &usize| *visit,
                ),
            ))
            .penalize(HardSoftScore::of_hard(1))
            .named("Unassigned"),
        factory()
            .for_each(routes())
            .filter(|route: &FleetRoute| !route.visits.is_empty())
            .penalize(|route: &FleetRoute| {
                HardSoftScore::of_hard((fleet_route_load(route) - FLEET_CAPACITY).max(0))
            })
            .named("Capacity"),
        factory()
            .for_each(routes())
            .filter(|route: &FleetRoute| !route.visits.is_empty())
            .penalize(|route: &FleetRoute| HardSoftScore::of_soft(fleet_distance(route)))
            .named("Distance"),
    )
}

/* Customers are numbered densely, route by route; the last routes start
empty. */
fn fleet_plan() -> FleetPlan {
    let customer_count = (FLEET_ROUTES - FLEET_EMPTY_ROUTES) * FLEET_VISITS_PER_ROUTE;
    FLEET_DEMANDS.get_or_init(|| {
        (0..customer_count)
            .map(|customer| ((customer * 7) % 9) as i64 + 1)
            .collect()
    });
    let routes = (0..FLEET_ROUTES)
        .map(|route| FleetRoute {
            visits: if route < FLEET_ROUTES - FLEET_EMPTY_ROUTES {
                (0..FLEET_VISITS_PER_ROUTE)
                    .map(|visit| route * FLEET_VISITS_PER_ROUTE + visit)
                    .collect()
            } else {
                Vec::new()
            },
        })
        .collect();
    FleetPlan {
        routes,
        customers: (0..customer_count).map(|id| FleetCustomer { id }).collect(),
        score: None,
    }
}

fn fleet_routes_vec(plan: &FleetPlan) -> &Vec<FleetRoute> {
    &plan.routes
}

fn fleet_routes_vec_mut(plan: &mut FleetPlan) -> &mut Vec<FleetRoute> {
    &mut plan.routes
}

fn fleet_descriptor() -> SolutionDescriptor {
    let extractor = Box::new(EntityCollectionExtractor::new(
        "Route",
        "routes",
        fleet_routes_vec,
        fleet_routes_vec_mut,
    ));
    let entity = EntityDescriptor::new("Route", TypeId::of::<FleetRoute>(), "routes")
        .with_extractor(extractor)
        .with_variable(VariableDescriptor::list("visits"));
    SolutionDescriptor::new("FleetPlan", TypeId::of::<FleetPlan>()).with_entity(entity)
}

fn fleet_director(
) -> ScoreDirector<FleetPlan, impl ConstraintSet<FleetPlan, HardSoftScore>, SolutionDescriptor> {
    ScoreDirector::with_descriptor(
        fleet_plan(),
        fleet_constraints(),
        fleet_descriptor(),
        |plan, _| plan.routes.len(),
    )
}

fn fleet_entity_count(plan: &FleetPlan) -> usize {
    plan.routes.len()
}

fn fleet_element_count(plan: &FleetPlan) -> usize {
    plan.customers.len()
}

fn fleet_assigned(plan: &FleetPlan) -> Vec<usize> {
    plan.routes
        .iter()
        .flat_map(|route| route.visits.iter().copied())
        .collect()
}

fn fleet_list_len(plan: &FleetPlan, entity: usize) -> usize {
    plan.routes[entity].visits.len()
}

fn fleet_list_get(plan: &FleetPlan, entity: usize, position: usize) -> Option<usize> {
    plan.routes.get(entity)?.visits.get(position).copied()
}

fn fleet_list_set(plan: &mut FleetPlan, entity: usize, position: usize, value: usize) {
    plan.routes[entity].visits[position] = value;
}

fn fleet_list_remove(plan: &mut FleetPlan, entity: usize, position: usize) -> Option<usize> {
    let visits = &mut plan.routes[entity].visits;
    (position < visits.len()).then(|| visits.remove(position))
}

fn fleet_list_take(plan: &mut FleetPlan, entity: usize, position: usize) -> usize {
    plan.routes[entity].visits.remove(position)
}

fn fleet_list_insert(plan: &mut FleetPlan, entity: usize, position: usize, value: usize) {
    plan.routes[entity].visits.insert(position, value);
}

fn fleet_list_reverse(plan: &mut FleetPlan, entity: usize, start: usize, end: usize) {
    plan.routes[entity].visits[start..end].reverse();
}

fn fleet_sublist_remove(
    plan: &mut FleetPlan,
    entity: usize,
    start: usize,
    end: usize,
) -> Vec<usize> {
    plan.routes[entity].visits.drain(start..end).collect()
}

fn fleet_sublist_insert(plan: &mut FleetPlan, entity: usize, position: usize, values: Vec<usize>) {
    plan.routes[entity]
        .visits
        .splice(position..position, values);
}

fn fleet_index_to_element(_plan: &FleetPlan, index: usize) -> usize {
    index
}

fn fleet_source_key(_plan: &FleetPlan, element: &usize) -> usize {
    *element
}

#[cfg(feature = "candidate")]
fn fleet_visits(plan: &FleetPlan, entity: usize) -> &[usize] {
    plan.routes[entity].visits.as_slice()
}

fn fleet_slot() -> FleetSlot {
    let slot = ListVariableSlot::new(
        "Route",
        fleet_element_count,
        fleet_assigned,
        fleet_list_len,
        fleet_list_remove,
        fleet_list_insert,
        fleet_list_get,
        fleet_list_set,
        fleet_list_reverse,
        fleet_sublist_remove,
        fleet_sublist_insert,
        fleet_list_take,
        fleet_list_insert,
        fleet_index_to_element,
        fleet_source_key,
        fleet_entity_count,
        PositionDistanceMeter,
        PositionDistanceMeter,
        "visits",
        0,
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        None,
    );
    // The list accessor exists from the candidate tree on; a baseline
    // without it recreates with full rounds.
    #[cfg(feature = "candidate")]
    let slot = slot.with_list_field(fleet_visits);
    VariableSlot::List(slot)
}

fn fleet_context() -> FleetContext {
    SearchContext::new(
        fleet_descriptor(),
        RuntimeModel::new(vec![fleet_slot()]),
        Some(SEED),
    )
    .expect("the fleet gate model must bind to its descriptor")
}
