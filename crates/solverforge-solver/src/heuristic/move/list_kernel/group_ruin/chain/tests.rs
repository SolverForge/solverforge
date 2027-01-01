use super::{GroupRuinPlan, RuinUndo, Trail, Winner};
use crate::heuristic::r#move::list_kernel::StaticListRuinAccess;
use crate::list_groups::JointBounds;
use smallvec::smallvec;
use solverforge_core::domain::{PlanningSolution, SolutionDescriptor};
use solverforge_core::score::SoftScore;
use solverforge_scoring::ScoreDirector;
use std::any::TypeId;

#[derive(Clone, Debug)]
struct Plan {
    routes: [Vec<usize>; 3],
    score: Option<SoftScore>,
}

impl PlanningSolution for Plan {
    type Score = SoftScore;
    fn score(&self) -> Option<SoftScore> {
        self.score
    }
    fn set_score(&mut self, score: Option<SoftScore>) {
        self.score = score;
    }
}

#[test]
fn sibling_winners_share_the_live_prefix_and_replay_returns_the_spilled_trail() {
    let mut d = ScoreDirector::simple(
        Plan {
            routes: [vec![], vec![20], vec![30]],
            score: None,
        },
        SolutionDescriptor::new("Plan", TypeId::of::<Plan>()),
        |_, _| 3,
    );
    let access = StaticListRuinAccess {
        entity_count: |_: &Plan| 3,
        list_len: |s, i| s.routes[i].len(),
        list_get: |s, i, p| s.routes[i].get(p).copied(),
        list_remove: |s, i, p| s.routes[i].remove(p),
        list_insert: |s, i, p, v| s.routes[i].insert(p, v),
        element_owner_fn: None,
        precedence_element_count: None,
        precedence_index_to_element: None,
        precedence_successors_fn: None,
        variable_name: "routes",
        descriptor_index: 0,
        list_field: None,
    };
    let plan = GroupRuinPlan {
        removed: (0..8).map(|p| (0, p)).chain([(1, 0), (1, 1)]).collect(),
        unit_ends: smallvec![8, 10],
        bounds: JointBounds::from_config(None, None),
        regional: false,
        eliminate: false,
        widen: false,
        chain: true,
        skip_empty_destinations: false,
    };
    let mut values = (0..10).map(Some).collect();
    let mut trail = Trail {
        values: &mut values,
        placed: RuinUndo::new(),
        winner: Winner::default(),
    };
    trail.push(&access, &mut d, 1, 0, 1..9);
    for start in [1, 0] {
        trail.push(&access, &mut d, 2, 8, start..start + 2);
        if start == 0 {
            assert!(trail.winner.prefers(&trail.placed, 0));
        }
        trail.winner.select(trail.placed.len());
        assert!(trail.winner.suffix.is_empty());
        trail.rewind(&access, &mut d, 8);
        assert_eq!(trail.winner.shared, 8);
        assert_eq!(trail.winner.suffix.len(), 2);
    }
    trail.rewind(&access, &mut d, 0);
    assert!(trail.winner.suffix.spilled());
    let backing = trail.winner.suffix.as_ptr();
    trail.push(&access, &mut d, 1, 0, 0..8);
    trail.push(&access, &mut d, 0, 8, 0..2);
    assert!(!trail.winner.prefers(&trail.placed, 0));
    trail.rewind(&access, &mut d, 8);
    trail.push(&access, &mut d, 2, 8, 1..3);
    assert!(trail.winner.prefers(&trail.placed, 0));
    trail.rewind(&access, &mut d, 0);
    let undo = trail.replay(&access, &plan, &mut d, &mut ());
    assert_eq!(undo.as_ptr(), backing);
    assert!(undo
        .iter()
        .copied()
        .eq((0..8).map(|i| (1, i + 1, i)).chain([(2, 0, 8), (2, 1, 9)])));
    assert_eq!(
        d.working_solution().routes,
        [vec![], vec![20, 0, 1, 2, 3, 4, 5, 6, 7], vec![8, 9, 30]]
    );

    super::super::group_ruin_undo_move(&access, &plan, &undo, &mut d);
    assert_eq!(
        d.working_solution().routes,
        [(0..8).collect::<Vec<_>>(), vec![8, 9, 20], vec![30]]
    );
}
