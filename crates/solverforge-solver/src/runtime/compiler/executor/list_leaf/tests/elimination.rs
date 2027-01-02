//! Whole-owner score decisions and matched repair under owner restrictions.

mod scoring;

use std::num::NonZeroU8;

use solverforge_config::{ListRuinMoveSelectorConfig, ListRuinSourceStrategy, MoveSelectorConfig};
use solverforge_core::{domain::PlanningSolution, score::SoftScore};
use solverforge_scoring::ScoreDirector;

use super::super::spec::RuntimeListRecipe;
use super::super::{
    RuntimeListNeighborhoodPlan, RuntimeListNeighborhoodSelector, RuntimeListNeighborhoodSpec,
};
use crate::builder::{context::ListFixture, ListVariableSlot};
use crate::heuristic::r#move::Move;
use crate::heuristic::selector::move_selector::{MoveCursor, MoveStreamContext};
use crate::heuristic::selector::nearby_list_change::CrossEntityDistanceMeter;
use crate::runtime::compiler::graph::ListLeafKind;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Protection {
    Free,
    FixedMember,
    InvalidMember,
    Pinned,
}

#[derive(Clone, Debug)]
struct Plan {
    routes: [Vec<usize>; 3],
    protection: Protection,
    score: Option<SoftScore>,
}

impl PlanningSolution for Plan {
    type Score = SoftScore;
    const HAS_PINNED_ENTITIES: bool = true;

    fn is_entity_pinned(&self, descriptor: usize, owner: usize) -> bool {
        descriptor == 0 && owner == 0 && self.protection == Protection::Pinned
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
        super::support::distance(a, i, b, j) as f64
    }
}

fn slot(protection: Protection) -> ListFixture<Plan, usize, Metric, Metric> {
    let slot = ListVariableSlot::new(
        "Vehicle",
        |_: &Plan| 8,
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
    )
    .with_element_group_fn(Some(|_, &v, members| {
        if v < 4 {
            let first = v - v % 2;
            members.extend([first, first + 1]);
        }
    }));
    let slot = match protection {
        Protection::FixedMember => slot.with_element_owner_fn(Some(|_, &v| (v == 1).then_some(0))),
        Protection::InvalidMember => {
            slot.with_element_owner_fn(Some(|_, &v| (v == 1).then_some(usize::MAX)))
        }
        Protection::Free | Protection::Pinned => slot,
    };
    ListFixture::from_static(slot, 0)
}

#[test]
fn elimination_rotates_past_partial_fixes_and_empty_routes_to_mixed_units() {
    use super::support::{director, initial_plan, native_slot, SelectorFixture, Slot};

    let mut initial = initial_plan();
    initial.routes = vec![vec![0, 1], vec![], vec![3, 4, 2], vec![5, 6, 7]];
    let slot = native_slot()
        .with_element_owner_fn(Some(|_, &v| (v == 1).then_some(0)))
        .with_element_group_fn(Some(|_, &v, members| {
            if v < 4 {
                let first = v - v % 2;
                members.extend([first, first + 1]);
            }
        }));
    let fixture = SelectorFixture::new(
        ListLeafKind::Ruin,
        &MoveSelectorConfig::ListRuinMoveSelector(ListRuinMoveSelectorConfig::default()),
        vec![Slot::from_static(slot, 0)],
        Some(11),
    );
    let mut d = director(initial.clone());
    let score = d.calculate_score();
    let mut state = fixture.selector.new_stream_state();
    for (step, owner) in [(0, 2), (2, 2), (4, 2), (6, 3), (8, 2), (14, 3)] {
        let mut cursor = fixture.selector.open_cursor_with_stream_state(
            &mut state,
            &fixture.providers,
            &d,
            MoveStreamContext::new(step, 3, None).with_adaptive_defaults(true),
        );
        let m = cursor.next_owned_candidate(d.working_solution()).unwrap();
        let RuntimeListRecipe::GroupRuin { plan, .. } = m.recipe() else {
            panic!("expected grouped ruin at step {step}");
        };
        assert!(plan.eliminate);
        if owner == 2 {
            assert_eq!(plan.removed.as_slice(), &[(2, 2), (2, 0), (2, 1)]);
            assert_eq!(plan.unit_ends.as_slice(), &[2, 3]);
        } else {
            assert_eq!(plan.removed.as_slice(), &[(3, 0), (3, 1), (3, 2)]);
            assert_eq!(plan.unit_ends.as_slice(), &[1, 2, 3]);
        }
        assert!(m.is_doable(&d));
        let undo = m.do_move(&mut d);
        let routes = &d.working_solution().routes;
        assert!(routes[owner].is_empty() && routes[1].is_empty());
        assert!(routes[0].contains(&0) && routes[0].contains(&1));
        assert!(routes.iter().any(|r| r.contains(&2) && r.contains(&3)));
        let mut values: Vec<_> = routes.iter().flatten().copied().collect();
        values.sort_unstable();
        assert_eq!(values, initial.elements);
        m.undo_move(&mut d, undo);
        assert_eq!(d.working_solution().routes, initial.routes);
        assert_eq!(d.calculate_score(), score);
    }
}

#[test]
fn elimination_and_contiguous_repair_respect_the_same_owner_restrictions() {
    use Protection::{FixedMember, Free, InvalidMember, Pinned};

    for protection in [Free, FixedMember, InvalidMember, Pinned] {
        let initial = || [vec![0, 1], vec![2, 3], vec![4, 5, 6, 7]];
        let mut d = ScoreDirector::simple_zero(Plan {
            routes: initial(),
            protection,
            score: None,
        });
        let score = d.calculate_score();
        let source = usize::from(protection != Free);
        let destination = match protection {
            Free => 1,
            Pinned => 2,
            FixedMember | InvalidMember => 0,
        };
        for eliminate in [false, true] {
            // On ties the first legal owner wins. Exclude empty destinations
            // when the source itself would otherwise win the contiguous draw.
            let config = MoveSelectorConfig::ListRuinMoveSelector(ListRuinMoveSelectorConfig {
                min_ruin_count: 1,
                max_ruin_count: 2,
                max_source_list_len: Some(2),
                moves_per_step: Some(32),
                skip_empty_destinations: matches!(protection, Free | Pinned),
                source_strategy: if eliminate {
                    ListRuinSourceStrategy::Random
                } else {
                    ListRuinSourceStrategy::Contiguous
                },
                max_source_routes: if eliminate { None } else { NonZeroU8::new(1) },
                ..Default::default()
            });
            let kind = ListLeafKind::Ruin;
            let spec = RuntimeListNeighborhoodSpec::from_config(kind, &config).unwrap();
            let (providers, handles) = ListFixture::collect(vec![slot(protection)]);
            let plan =
                RuntimeListNeighborhoodPlan::from_compiled(kind, spec, handles, Some(11)).unwrap();
            let selector = RuntimeListNeighborhoodSelector::new(plan);
            let mut state = selector.new_stream_state();
            let mut cursor = selector.open_cursor_with_stream_state(
                &mut state,
                &providers,
                &d,
                MoveStreamContext::default().with_adaptive_defaults(eliminate),
            );
            let mut seen = [false; 2];
            while let Some(m) = cursor.next_owned_candidate(d.working_solution()) {
                let RuntimeListRecipe::GroupRuin { plan, .. } = m.recipe() else {
                    panic!("expected joint repair for {protection:?}");
                };
                assert_eq!(plan.eliminate, eliminate);
                assert!(!plan.chain && !plan.regional && !plan.widen);
                let owner = plan.removed[0].0;
                assert_eq!(plan.removed.as_slice(), &[(owner, 0), (owner, 1)]);
                assert_eq!(plan.unit_ends.as_slice(), &[2]);
                seen[owner] = true;
                if eliminate {
                    assert_eq!(owner, source, "{protection:?}");
                }
                if owner != source && protection == Free {
                    continue;
                }
                let target = if owner == source {
                    destination
                } else {
                    // Only the partially fixed pair may leave and return.
                    assert_eq!(protection, FixedMember);
                    0
                };
                assert!(m.is_doable(&d));
                let undo = m.do_move(&mut d);
                let first = 2 * owner;
                assert_eq!(
                    &m.placements(&undo).unwrap()[..],
                    &[(target, 0, 0), (target, 1, 1)]
                );
                let mut expected = initial();
                expected[owner].clear();
                expected[target].splice(..0, [first, first + 1]);
                assert_eq!(d.working_solution().routes, expected);
                assert_eq!(d.calculate_score(), score);
                m.undo_move(&mut d, undo);
                assert_eq!(d.working_solution().routes, initial());
                assert_eq!(d.calculate_score(), score);
                if eliminate {
                    break;
                }
            }
            assert!(
                seen[source],
                "missing matched draw: {protection:?}, {eliminate}"
            );
            if !eliminate {
                assert_eq!(seen[0], matches!(protection, Free | FixedMember));
            }
        }
    }
}
