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
    routes: [Vec<usize>; 2],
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

fn access() -> StaticListRuinAccess<Plan, usize> {
    StaticListRuinAccess {
        entity_count: |s: &Plan| s.routes.len(),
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
    }
}

#[test]
fn large_owner_switch_stops_before_touching_the_next_route_and_unwinds_the_prefix() {
    let mut d = ScoreDirector::simple(
        Plan {
            routes: [vec![500], vec![501]],
            score: None,
        },
        SolutionDescriptor::new("Plan", TypeId::of::<Plan>()),
        |_, _| 2,
    );
    let access = access();
    let positions: Vec<_> = (0..256).collect();
    let mut members: Vec<_> = positions.iter().copied().map(Some).collect();
    let mut trial = JointTrial {
        members: &mut members,
        entity: None,
        positions: SmallVec::new(),
    };
    assert!(trial
        .score(&access, 0, &positions, &mut d, &mut ())
        .is_some());
    assert_eq!(
        trial.score(&access, 1, &positions, &mut d, &mut StopAfter(64)),
        None
    );
    assert_eq!(trial.entity, Some(0));
    assert_eq!(trial.positions.as_slice(), &positions[..192]);
    assert_eq!(&d.working_solution().routes[0][..192], &positions[..192]);
    assert_eq!(d.working_solution().routes[1], [501]);
    assert!(trial.take_out(&access, &mut d, &mut ()));
    assert!(members.into_iter().eq(positions.into_iter().map(Some)));
    assert_eq!(d.working_solution().routes, [vec![500], vec![501]]);
}

#[test]
fn interrupted_prefix_removal_and_insertion_leave_exact_live_members() {
    let mut d = ScoreDirector::simple(
        Plan {
            routes: [vec![20], vec![21]],
            score: None,
        },
        SolutionDescriptor::new("Plan", TypeId::of::<Plan>()),
        |_, _| 1,
    );
    let access = access();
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
        assert!(trial.take_out(&access, &mut d, &mut ()));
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

#[test]
fn one_shot_stop_during_elimination_scan_cannot_publish_a_partial_owner_set() {
    struct Once(usize);
    impl Control for Once {
        fn poll(&mut self) -> bool {
            self.0 += 1;
            // Remove one member, admit owner zero, stop before owner one.
            self.0 != 3
        }
        fn edit(&mut self) -> bool {
            true
        }
        fn score(&mut self) -> bool {
            panic!("a partial scan reached scoring")
        }
    }
    let mut d = ScoreDirector::simple(
        Plan {
            routes: [vec![5], vec![6]],
            score: None,
        },
        SolutionDescriptor::new("Plan", TypeId::of::<Plan>()),
        |_, _| 2,
    );
    let plan = super::GroupRuinPlan {
        removed: smallvec::smallvec![(1, 0)],
        unit_ends: smallvec::smallvec![1],
        bounds: Default::default(),
        regional: false,
        eliminate: true,
        widen: false,
        chain: false,
        skip_empty_destinations: false,
    };
    let mut stop = Once(0);
    let trail = super::super::group_ruin_trial(&access(), &plan, &[], &mut d, &mut stop);
    assert!(trail.is_empty());
    assert_eq!(stop.0, 3);
    assert_eq!(d.working_solution().routes, [vec![5], vec![6]]);
}

#[test]
fn large_joint_probe_charges_attempts_but_not_member_checks_or_rollback() {
    struct Charges {
        edits: usize,
        scores: usize,
        remaining: usize,
    }
    impl Control for Charges {
        fn edit(&mut self) -> bool {
            self.edits += 1;
            true
        }
        fn score(&mut self) -> bool {
            self.scores += 1;
            true
        }
        fn poll(&mut self) -> bool {
            if self.edits != 2 {
                return true;
            }
            if self.remaining == 0 {
                return false;
            }
            self.remaining -= 1;
            true
        }
    }
    let mut d = ScoreDirector::simple(
        Plan {
            routes: [vec![], vec![]],
            score: None,
        },
        SolutionDescriptor::new("Plan", TypeId::of::<Plan>()),
        |_, _| 2,
    );
    let plan = super::GroupRuinPlan {
        removed: (0..256).map(|p| (0, p)).collect(),
        unit_ends: smallvec::smallvec![256],
        bounds: Default::default(),
        regional: false,
        eliminate: false,
        widen: false,
        chain: false,
        skip_empty_destinations: false,
    };
    let mut members: Vec<_> = (0..256).map(Some).collect();
    for (remaining, interrupted, scores) in [(256, true, 1), (usize::MAX, false, 2)] {
        let mut charges = Charges {
            edits: 0,
            scores: 0,
            remaining,
        };
        let result = super::probe(
            &access(),
            &plan,
            &mut d,
            &mut charges,
            &mut members,
            &PlacedGaps::default(),
            &[0, 1],
            None,
            |_| 0,
        );
        assert_eq!(
            matches!(result, super::JointSearch::Interrupted),
            interrupted
        );
        assert_eq!((charges.edits, charges.scores), (2, scores));
        assert!(members.iter().copied().eq((0..256).map(Some)));
        assert!(d.working_solution().routes.iter().all(Vec::is_empty));
    }
}
