//! Ordinary ruin can reach a legal destination beyond pinned neighbours.
use super::super::super::super::super::{
    RuntimeListNeighborhoodPlan, RuntimeListNeighborhoodSelector, RuntimeListNeighborhoodSpec,
};
use super::super::RuntimeListRecipe;
use crate::builder::{context::ListFixture, ListVariableSlot};
use crate::heuristic::r#move::Move;
use crate::heuristic::selector::move_selector::{MoveStreamContext, SearchBias::*};
use crate::heuristic::selector::nearby_list_change::CrossEntityDistanceMeter;
use crate::runtime::compiler::graph::ListLeafKind;
use crate::stats::choice::Ledger;
use solverforge_config::{ListRuinMoveSelectorConfig, MoveSelectorConfig};
use solverforge_core::{domain::PlanningSolution, score::SoftScore};
use solverforge_scoring::ScoreDirector;

#[derive(Clone, Debug)]
struct Plan {
    routes: [Vec<usize>; 11],
    score: Option<SoftScore>,
}

impl PlanningSolution for Plan {
    type Score = SoftScore;
    const HAS_PINNED_ENTITIES: bool = true;

    fn is_entity_pinned(&self, descriptor: usize, owner: usize) -> bool {
        descriptor == 0 && (1..10).contains(&owner)
    }

    fn score(&self) -> Option<SoftScore> {
        self.score
    }

    fn set_score(&mut self, score: Option<SoftScore>) {
        self.score = score;
    }
}

impl Plan {
    fn route_mut(&mut self, owner: usize) -> &mut Vec<usize> {
        assert!(
            !self.is_entity_pinned(0, owner),
            "even trial edits must respect pins"
        );
        &mut self.routes[owner]
    }
}

#[derive(Clone, Debug)]
struct Metric;

impl CrossEntityDistanceMeter<Plan> for Metric {
    fn distance(&self, _: &Plan, a: usize, i: usize, b: usize, j: usize) -> f64 {
        (a.abs_diff(b) * 100 + i.abs_diff(j)) as f64
    }
}

fn slot(fixed: bool) -> ListFixture<Plan, usize, Metric, Metric> {
    let slot = ListVariableSlot::new(
        "Vehicle",
        |_: &Plan| 21,
        |s| s.routes.iter().flatten().copied().collect(),
        |s, e| s.routes[e].len(),
        |s, e, i| Some(s.route_mut(e).remove(i)),
        |s, e, i, v| s.route_mut(e).insert(i, v),
        |s, e, i| s.routes[e].get(i).copied(),
        |s, e, i, v| s.route_mut(e)[i] = v,
        |s, e, i, j| s.route_mut(e)[i..j].reverse(),
        |s, e, i, j| s.route_mut(e).drain(i..j).collect(),
        |s, e, i, values| {
            s.route_mut(e).splice(i..i, values);
        },
        |s, e, i| s.route_mut(e).remove(i),
        |s, e, i, v| s.route_mut(e).insert(i, v),
        |_, i| i,
        |_, &v| v,
        |s| s.routes.len(),
        Metric,
        Metric,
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
    let slot = if fixed {
        slot.with_element_owner_fn(Some(|_, &value| (value == 0).then_some(0)))
    } else {
        slot
    };
    ListFixture::from_static(slot, 0)
}

#[test]
fn sustained_ordinary_ruin_reaches_the_only_unpinned_destination_and_recovers() {
    let initial = || {
        std::array::from_fn::<_, 11, _>(|owner| {
            if owner == 0 {
                vec![0]
            } else {
                vec![2 * owner - 1, 2 * owner]
            }
        })
    };
    let config = MoveSelectorConfig::ListRuinMoveSelector(ListRuinMoveSelectorConfig {
        min_ruin_count: 1,
        max_ruin_count: 1,
        max_source_list_len: Some(1),
        moves_per_step: Some(1),
        skip_empty_destinations: true,
        ..Default::default()
    });
    for fixed in [false, true] {
        let kind = ListLeafKind::Ruin;
        let spec = RuntimeListNeighborhoodSpec::from_config(kind, &config).unwrap();
        let (providers, handles) = ListFixture::collect(vec![slot(fixed)]);
        let plan =
            RuntimeListNeighborhoodPlan::from_compiled(kind, spec, handles, Some(11)).unwrap();
        let selector = RuntimeListNeighborhoodSelector::new(plan);
        let mut state = selector.new_stream_state();
        let mut d = ScoreDirector::simple_zero(Plan {
            routes: initial(),
            score: None,
        });
        let score = d.calculate_score();
        // The source is empty after removal; owners 1..=9 are pinned. The
        // three ranks outside the shortlist are 8, 9 and 10 respectively.
        for (step, adaptive, bias, sustained, hit) in [
            (11, false, Ordinary, false, false),
            (11, false, Escape, true, false),
            (11, true, Broaden, true, false),
            (11, true, Escape, false, false),
            (3, true, Escape, true, false),
            (7, true, Escape, true, false),
            (11, true, Escape, true, true),
            (11, true, Focus(0, 10), true, false),
            (11, true, Ordinary, false, false),
        ] {
            let mut context =
                MoveStreamContext::new(step, 7, None).with_adaptive_defaults(adaptive);
            context.bias = bias;
            let mut work = Ledger::new(vec![], 1);
            work.extended_escape = sustained;
            let mut cursor =
                selector.open_cursor_with_stream_state(&mut state, &providers, &d, context);
            let m = cursor.pull_move(d.working_solution(), &mut work).unwrap();
            assert!(cursor.pull_move(d.working_solution(), &mut work).is_none());
            let RuntimeListRecipe::Ruin { destinations, .. } = m.recipe() else {
                panic!("expected ordinary ruin")
            };
            if fixed {
                assert!(destinations.owners().is_none());
            } else {
                let owners: Vec<_> = destinations.owners().unwrap().collect();
                assert_eq!(owners.len(), 8);
                assert_eq!(owners[0], 0);
                assert_eq!(owners.contains(&10), hit);
                if !hit {
                    assert_eq!(owners, (0..8).collect::<Vec<_>>());
                }
            }
            assert!(m.is_doable(&d));
            let undo = m.do_move(&mut d);
            let mut expected = initial();
            if hit && !fixed {
                expected[0].clear();
                expected[10].insert(0, 0);
            }
            assert_eq!(d.working_solution().routes, expected);
            m.undo_move(&mut d, undo);
            assert_eq!(d.working_solution().routes, initial());
            assert_eq!(d.calculate_score(), score);
        }
    }
}
