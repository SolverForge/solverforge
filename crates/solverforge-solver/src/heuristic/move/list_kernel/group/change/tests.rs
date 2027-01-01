//! Group change with out-of-order sources and a noncontiguous destination.

use std::any::TypeId;

use solverforge_core::domain::{EntityCollectionExtractor, EntityDescriptor, SolutionDescriptor};
use solverforge_core::score::SoftScore;
use solverforge_scoring::ScoreDirector;

use super::super::StaticListChangeAccess;
use super::*;

#[derive(Clone, Debug)]
struct Plan {
    routes: Vec<Vec<usize>>,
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
fn group_change_borrows_spilled_positions_and_restores_mixed_sources() {
    let extractor = EntityCollectionExtractor::new(
        "Route",
        "routes",
        |plan: &Plan| &plan.routes,
        |plan: &mut Plan| &mut plan.routes,
    );
    let entity = EntityDescriptor::new("Route", TypeId::of::<Vec<usize>>(), "routes")
        .with_extractor(Box::new(extractor));
    let descriptor = SolutionDescriptor::new("Plan", TypeId::of::<Plan>()).with_entity(entity);
    let plan = Plan {
        routes: vec![vec![0, 1, 2, 3], vec![4, 5, 6, 7]],
        score: None,
    };
    let mut director = ScoreDirector::simple(plan, descriptor, |s, _| s.routes.len());
    let access = StaticListChangeAccess {
        list_len: |s: &Plan, e| s.routes[e].len(),
        list_get: |s, e, p| s.routes[e].get(p).copied(),
        list_remove: |s, e, p| Some(s.routes[e].remove(p)),
        list_insert: |s, e, p, v| s.routes[e].insert(p, v),
        variable_name: "visits",
        descriptor_index: 0,
    };
    let positions: JointPositions = smallvec![0, 1, 3, 4, 5];
    assert!(positions.spilled());
    let origin = positions.as_ptr();
    let sources: MemberCoordinates = smallvec![(1, 3), (0, 1), (1, 0), (0, 3), (1, 2)];
    assert!(sources.spilled());
    let source_origin = sources.as_ptr();
    let groups = vec![GroupSnapshot {
        members: sources,
        restriction: OwnerRestriction::Unrestricted,
    }];
    let coordinates = GroupChangeCoordinates {
        sources: GroupChangeSource::new(&groups, 0),
        destination_entity: 1,
        destination_positions: positions,
    };
    let view = coordinates.view();
    assert_eq!(view.sources.as_ptr(), source_origin);
    assert!(group_change_is_doable(&access, view, &[0, 1], &director));
    for (index, (owner, position)) in destination_targets(view).enumerate() {
        assert_eq!(owner, 1);
        assert!(std::ptr::eq(position, origin.wrapping_add(index)));
    }
    for _ in 0..2 {
        group_change_do_move(&access, view, &[0, 1], &mut director);
        assert_eq!(
            director.working_solution().routes,
            [vec![0, 2], vec![7, 1, 5, 4, 3, 6]]
        );
        group_change_undo_move(&access, view, &[0, 1], &mut director);
        assert_eq!(
            director.working_solution().routes,
            [vec![0, 1, 2, 3], vec![4, 5, 6, 7]]
        );
    }
}
