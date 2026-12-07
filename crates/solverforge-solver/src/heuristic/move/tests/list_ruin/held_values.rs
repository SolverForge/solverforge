use super::cached_recreate::next;
use super::*;
use solverforge_scoring::stream::collection_extract::{source, ChangeSource};
use solverforge_scoring::stream::joiner::equal_bi;
use solverforge_scoring::stream::ConstraintFactory;
use solverforge_scoring::{ConstraintSet, EditCoupling, ListField};

/// Element keys collide: every stop shares its key with every third stop, so
/// placing one stop changes what placing another of its key scores, by the
/// same amount wherever that other stop goes.
const KEYS: usize = 3;

#[derive(Clone, Debug)]
struct Stop {
    key: usize,
}

#[derive(Clone, Debug)]
struct Van {
    visits: Vec<usize>,
    weight: i64,
}

#[derive(Clone, Debug)]
struct Plan {
    stops: Vec<Stop>,
    vans: Vec<Van>,
    score: Option<SoftScore>,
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

fn stops(plan: &Plan) -> &[Stop] {
    &plan.stops
}
fn vans(plan: &Plan) -> &[Van] {
    &plan.vans
}
fn vans_vec(plan: &Plan) -> &Vec<Van> {
    &plan.vans
}
fn vans_mut(plan: &mut Plan) -> &mut Vec<Van> {
    &mut plan.vans
}
fn van_visits(plan: &Plan, van: usize) -> &[usize] {
    &plan.vans[van].visits
}
fn van_count(plan: &Plan) -> usize {
    plan.vans.len()
}
fn visit_count(plan: &Plan, van: usize) -> usize {
    plan.vans[van].visits.len()
}
fn visit_at(plan: &Plan, van: usize, position: usize) -> Option<usize> {
    plan.vans[van].visits.get(position).copied()
}
fn remove_visit(plan: &mut Plan, van: usize, position: usize) -> usize {
    plan.vans[van].visits.remove(position)
}
fn insert_visit(plan: &mut Plan, van: usize, position: usize, visit: usize) {
    plan.vans[van].visits.insert(position, visit);
}

/// Gaps between consecutive visits, a load term and a van-specific weight on
/// the first visit, so vans are asymmetric and insertions often tie.
fn van_cost(van: &Van) -> SoftScore {
    let gaps: i64 = van
        .visits
        .windows(2)
        .map(|pair| pair[0].abs_diff(pair[1]) as i64 / 2)
        .sum();
    let load = (van.visits.len() as i64).pow(2);
    let first = van
        .visits
        .first()
        .map_or(0, |&visit| (visit % 4) as i64 * van.weight);
    SoftScore::of(gaps + load + first)
}

fn constraints() -> impl ConstraintSet<Plan, SoftScore> {
    let unplaced = ConstraintFactory::<Plan, SoftScore>::new()
        .for_each(source(stops as fn(&Plan) -> &[Stop], ChangeSource::Static))
        .if_not_exists((
            ConstraintFactory::<Plan, SoftScore>::new()
                .for_each(source(
                    vans as fn(&Plan) -> &[Van],
                    ChangeSource::Descriptor(0),
                ))
                .flattened(|van: &Van| &van.visits),
            equal_bi(|stop: &Stop| stop.key, |visit: &usize| visit % KEYS),
        ))
        .penalize(SoftScore::of(50))
        .named("unplaced");
    let cost = ConstraintFactory::<Plan, SoftScore>::new()
        .for_each(source(
            vans as fn(&Plan) -> &[Van],
            ChangeSource::Descriptor(0),
        ))
        .penalize(van_cost)
        .named("cost");
    (unplaced, cost)
}

fn descriptor() -> SolutionDescriptor {
    let extractor = Box::new(EntityCollectionExtractor::new(
        "Van", "vans", vans_vec, vans_mut,
    ));
    SolutionDescriptor::new("Plan", TypeId::of::<Plan>()).with_entity(
        EntityDescriptor::new("Van", TypeId::of::<Van>(), "vans").with_extractor(extractor),
    )
}

fn director_for(
    stop_count: usize,
    routes: &[Vec<usize>],
) -> ScoreDirector<Plan, impl ConstraintSet<Plan, SoftScore>> {
    let plan = Plan {
        stops: (0..stop_count)
            .map(|stop| Stop { key: stop % KEYS })
            .collect(),
        vans: routes
            .iter()
            .enumerate()
            .map(|(van, visits)| Van {
                visits: visits.clone(),
                weight: van as i64,
            })
            .collect(),
        score: None,
    };
    let mut director =
        ScoreDirector::with_descriptor(plan, constraints(), descriptor(), |s, _| s.vans.len());
    director.calculate_score();
    director
}

fn ruin(sources: &[(usize, Vec<usize>)], cached: bool) -> ListRuinMove<Plan, usize> {
    ListRuinMove::<Plan, usize>::new_multi_source(
        sources
            .iter()
            .map(|(van, positions)| (*van, positions.iter().copied()))
            .collect(),
        van_count,
        visit_count,
        visit_at,
        remove_visit,
        insert_visit,
        "visits",
        0,
    )
    .with_list_field(cached.then_some(van_visits as ListField<Plan>))
}

#[test]
fn held_values_recreate_places_exactly_what_full_rounds_place() {
    assert_eq!(
        director_for(2, &[vec![0], vec![1]]).edit_coupling(0, van_visits),
        EditCoupling::HeldValues
    );
    let mut state = 29u64;
    for _ in 0..300 {
        let van_count = 2 + next(&mut state) % 4;
        let stop_count = 4 + next(&mut state) % 14;
        let mut routes = vec![Vec::new(); van_count];
        for stop in 0..stop_count {
            routes[next(&mut state) % van_count].push(stop * 7 % stop_count);
        }
        let mut sources = Vec::new();
        for (van, visits) in routes.iter().enumerate() {
            let positions: Vec<usize> = (0..visits.len())
                .filter(|_| next(&mut state).is_multiple_of(3))
                .collect();
            if !positions.is_empty() {
                sources.push((van, positions));
            }
        }
        if sources.is_empty() {
            continue;
        }

        let mut full = director_for(stop_count, &routes);
        let mut cached = director_for(stop_count, &routes);
        let full_undo = ruin(&sources, false).do_move(&mut full);
        let cached_undo = ruin(&sources, true).do_move(&mut cached);
        let placed = |plan: &Plan| {
            plan.vans
                .iter()
                .map(|van| van.visits.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            placed(cached.working_solution()),
            placed(full.working_solution()),
            "routes {routes:?} sources {sources:?}"
        );
        assert_eq!(cached.calculate_score(), full.calculate_score());

        ruin(&sources, true).undo_move(&mut cached, cached_undo);
        ruin(&sources, false).undo_move(&mut full, full_undo);
        assert_eq!(placed(cached.working_solution()), routes);
        assert_eq!(placed(full.working_solution()), routes);
    }
}
