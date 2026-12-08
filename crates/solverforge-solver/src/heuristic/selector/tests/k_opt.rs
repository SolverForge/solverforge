use crate::heuristic::selector::k_opt::config::KOptConfig;
use crate::heuristic::selector::k_opt::iterators::binomial;
use crate::heuristic::selector::k_opt::selector::KOptMoveSelector;
// Tests for k-opt move selector.

use solverforge_core::domain::{
    EntityCollectionExtractor, EntityDescriptor, PlanningSolution, SolutionDescriptor,
};
use solverforge_core::score::SoftScore;
use solverforge_scoring::ScoreDirector;
use std::any::TypeId;

use crate::heuristic::r#move::Move;
use crate::heuristic::selector::entity::FromSolutionEntitySelector;
use crate::heuristic::selector::MoveSelector;

#[derive(Clone, Debug)]
struct Tour {
    cities: Vec<i32>,
}

#[derive(Clone, Debug)]
struct TspSolution {
    tours: Vec<Tour>,
    score: Option<SoftScore>,
}

impl PlanningSolution for TspSolution {
    type Score = SoftScore;
    fn score(&self) -> Option<Self::Score> {
        self.score
    }
    fn set_score(&mut self, score: Option<Self::Score>) {
        self.score = score;
    }
}

fn get_tours(s: &TspSolution) -> &Vec<Tour> {
    &s.tours
}
fn get_tours_mut(s: &mut TspSolution) -> &mut Vec<Tour> {
    &mut s.tours
}
fn list_len(s: &TspSolution, entity_idx: usize) -> usize {
    s.tours.get(entity_idx).map_or(0, |t| t.cities.len())
}
fn list_get(s: &TspSolution, entity_idx: usize, pos: usize) -> Option<i32> {
    s.tours
        .get(entity_idx)
        .and_then(|t| t.cities.get(pos))
        .copied()
}
fn sublist_remove(s: &mut TspSolution, entity_idx: usize, start: usize, end: usize) -> Vec<i32> {
    s.tours
        .get_mut(entity_idx)
        .map(|t| t.cities.drain(start..end).collect())
        .unwrap_or_default()
}
fn sublist_insert(s: &mut TspSolution, entity_idx: usize, pos: usize, items: Vec<i32>) {
    if let Some(t) = s.tours.get_mut(entity_idx) {
        for (i, item) in items.into_iter().enumerate() {
            t.cities.insert(pos + i, item);
        }
    }
}

fn create_director(tours: Vec<Tour>) -> ScoreDirector<TspSolution, ()> {
    let solution = TspSolution { tours, score: None };
    let extractor = Box::new(EntityCollectionExtractor::new(
        "Tour",
        "tours",
        get_tours,
        get_tours_mut,
    ));
    let entity_desc =
        EntityDescriptor::new("Tour", TypeId::of::<Tour>(), "tours").with_extractor(extractor);
    let descriptor = SolutionDescriptor::new("TspSolution", TypeId::of::<TspSolution>())
        .with_entity(entity_desc);
    ScoreDirector::simple(solution, descriptor, |s, _| s.tours.len())
}

#[test]
fn binomial_coefficient() {
    assert_eq!(binomial(5, 2), 10);
    assert_eq!(binomial(7, 3), 35);
    assert_eq!(binomial(10, 5), 252);
}

#[test]
fn selector_generates_moves() {
    let tours = vec![Tour {
        cities: vec![1, 2, 3, 4, 5, 6, 7, 8],
    }];
    let director = create_director(tours);

    let config = KOptConfig::new(3);

    let selector = KOptMoveSelector::<TspSolution, i32, _>::new(
        FromSolutionEntitySelector::new(0),
        config,
        list_len,
        list_get,
        sublist_remove,
        sublist_insert,
        "cities",
        0,
    );

    let moves: Vec<_> = selector.iter_moves(&director).collect();

    // 35 cut combinations x 7 patterns = 245 reconnections, less the 110
    // that reverse a one-element segment: those leave the tour unchanged or
    // repeat a reconnection without that reversal.
    assert_eq!(moves.len(), 135);

    // All moves should be doable
    for m in &moves {
        assert!(m.is_doable(&director), "Move not doable: {:?}", m);
    }
}

#[test]
fn selector_size_matches_iteration() {
    let tours = vec![Tour {
        cities: vec![1, 2, 3, 4, 5, 6, 7, 8],
    }];
    let director = create_director(tours);

    let config = KOptConfig::new(3);

    let selector = KOptMoveSelector::<TspSolution, i32, _>::new(
        FromSolutionEntitySelector::new(0),
        config,
        list_len,
        list_get,
        sublist_remove,
        sublist_insert,
        "cities",
        0,
    );

    let size = selector.size(&director);
    let actual_count = selector.iter_moves(&director).count();

    assert_eq!(size, actual_count);
}

/// Every emitted reconnection changes the tour: no reconnection reverses a
/// one-element segment, so none reproduces the tour it starts from.
#[test]
fn emitted_moves_change_the_tour() {
    let original = vec![1, 2, 3, 4, 5, 6, 7, 8];
    let mut director = create_director(vec![Tour {
        cities: original.clone(),
    }]);
    let selector = KOptMoveSelector::<TspSolution, i32, _>::new(
        FromSolutionEntitySelector::new(0),
        KOptConfig::new(3),
        list_len,
        list_get,
        sublist_remove,
        sublist_insert,
        "cities",
        0,
    );
    let moves: Vec<_> = selector.iter_moves(&director).collect();
    for m in &moves {
        let undo = m.do_move(&mut director);
        let tour = director.working_solution().tours[0].cities.clone();
        m.undo_move(&mut director, undo);
        assert_ne!(tour, original, "{m:?} left the tour unchanged");
    }
    assert_eq!(director.working_solution().tours[0].cities, original);
}
