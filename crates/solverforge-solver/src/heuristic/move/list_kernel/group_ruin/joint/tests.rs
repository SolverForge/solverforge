use super::{JointTrial, PlacedGaps};
use crate::heuristic::r#move::list_kernel::{Control, StaticListRuinAccess};
use smallvec::SmallVec;
use solverforge_core::domain::{PlanningSolution, SolutionDescriptor};
use solverforge_core::score::SoftScore;
use solverforge_scoring::ScoreDirector;
use std::any::TypeId;

struct StopAfter(usize);

impl Control for StopAfter {
    fn poll(&mut self) -> bool {
        if self.0 == 0 {
            return false;
        }
        self.0 -= 1;
        true
    }

    fn edit(&mut self) -> bool {
        panic!("member and gap scans must not charge edits")
    }

    fn score(&mut self) -> bool {
        panic!("interrupted trials must not charge scores")
    }
}

#[derive(Clone, Debug)]
struct Plan {
    routes: [Vec<usize>; 1],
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
fn interrupted_prefix_removal_and_insertion_leave_exact_live_members() {
    let mut d = ScoreDirector::simple(
        Plan {
            routes: [vec![20]],
            score: None,
        },
        SolutionDescriptor::new("Plan", TypeId::of::<Plan>()),
        |_, _| 1,
    );
    let access = StaticListRuinAccess {
        entity_count: |_: &Plan| 1,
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
    let first = [0, 1, 2, 3, 4, 5];
    let next = [1, 2, 3, 4, 5, 6];
    for (seeded, wanted, polls, live) in [
        (false, first, 2, &first[..2]),
        (true, first, 2, &first[..]),
        (true, next, 1 + 2, &first[..4]),
        (true, next, 1 + first.len() + 2, &next[..2]),
    ] {
        let mut members = first.map(Some);
        let mut trial = JointTrial {
            members: &mut members,
            entity: None,
            positions: SmallVec::new(),
        };
        if seeded {
            assert!(trial.score(&access, 0, &first, &mut d, &mut ()).is_some());
        }
        assert_eq!(
            trial.score(&access, 0, &wanted, &mut d, &mut StopAfter(polls)),
            None
        );
        assert_eq!(trial.positions.as_slice(), live);
        trial.take_out(&access, &mut d);
        assert_eq!(members, first.map(Some));
        assert_eq!(d.working_solution().routes[0], [20]);
    }
}

#[test]
fn gap_scans_distinguish_interruption_from_exclusion() {
    let mut gaps = PlacedGaps::default();
    let positions = [0, 1, 2, 3, 4, 5];
    assert!(gaps.insert(0, &[0, 1], &mut ()));
    assert_eq!(gaps.allows(0, &[1], 0, &mut ()), Some(false));
    assert_eq!(gaps.allows(0, &positions, 0, &mut ()), Some(true));
    assert_eq!(gaps.allows(0, &positions, 0, &mut StopAfter(3)), None);
    assert!(!gaps.insert(0, &positions, &mut StopAfter(3)));
    assert_eq!(gaps.0.as_slice(), &[(0, 0, 1)]);

    let mut gaps = PlacedGaps::default();
    assert!(!gaps.insert(0, &positions, &mut StopAfter(3)));
    assert_eq!(gaps.0.len(), 3);
    assert_eq!(gaps.allows(1, &[0], 0, &mut StopAfter(2)), None);
    assert!(!gaps.insert(1, &[0], &mut StopAfter(2)));
}
