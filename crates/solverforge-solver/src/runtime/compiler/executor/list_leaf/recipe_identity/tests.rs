use smallvec::{smallvec, SmallVec};
use solverforge_core::{domain::PlanningSolution, score::SoftScore};
use solverforge_scoring::ScoreDirector;

use super::super::{spec::RuntimeListRecipe, RuntimeListMove};
use crate::builder::{context::ListFixture, ListVariableSlot};
use crate::heuristic::r#move::{list_kernel::GroupRuinPlan, Move};
use crate::heuristic::selector::nearby_list_change::DefaultCrossEntityDistanceMeter as Metric;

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

fn fixture() -> ListFixture<Plan, usize, Metric, Metric> {
    let slot = ListVariableSlot::new(
        "Owner",
        |_: &Plan| 4,
        |s| s.routes.iter().flatten().copied().collect(),
        |s, e| s.routes[e].len(),
        |s, e, i| Some(s.routes[e].remove(i)),
        |s, e, i, v| s.routes[e].insert(i, v),
        |s, e, i| s.routes[e].get(i).copied(),
        |s, e, i, v| s.routes[e][i] = v,
        |s, e, i, j| s.routes[e][i..j].reverse(),
        |s, e, i, j| s.routes[e].drain(i..j).collect(),
        |s, e, i, values| {
            s.routes[e].splice(i..i, values);
        },
        |s, e, i| s.routes[e].remove(i),
        |s, e, i, v| s.routes[e].insert(i, v),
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
    .with_element_owner_fn(Some(|_, &value| Some([1, 2, 0, 0][value])));
    ListFixture::from_static(slot, 0)
}

#[test]
fn group_ruin_distinguishes_joint_units_and_replays_three_owner_cycle() {
    let slot = fixture();
    let candidate = |unit_ends: SmallVec<[u16; 8]>| {
        RuntimeListMove::new(RuntimeListRecipe::GroupRuin {
            access: slot.access().move_access(),
            plan: GroupRuinPlan {
                removed: smallvec![(2, 1), (2, 0), (0, 0), (1, 0)],
                unit_ends,
                bounds: Default::default(),
                regional: false,
                eliminate: false,
                widen: false,
                chain: false,
                skip_empty_destinations: false,
            },
        })
    };
    let joint = candidate(smallvec![2, 3, 4]);
    let separate = candidate(smallvec![1, 2, 3, 4]);
    let original = || [vec![0], vec![1], vec![2, 3]];
    let mut director = ScoreDirector::new(
        Plan {
            routes: original(),
            score: None,
        },
        (),
    );
    assert!(joint.is_doable(&director));
    assert!(separate.is_doable(&director));
    assert_ne!(
        joint.candidate_trace_identity(),
        separate.candidate_trace_identity()
    );
    let undo = joint.do_move(&mut director);
    assert!(!joint.left_solution_unchanged(&undo));
    assert!(!joint.left_lists_reversed(&undo, &director));
    let expected = [vec![3, 2], vec![0], vec![1]];
    assert_eq!(director.working_solution().routes, expected);
    let mut retained = None;
    joint.undo_trial(&mut director, undo, &mut retained);
    assert_eq!(director.working_solution().routes, original());
    let other = separate.do_move(&mut director);
    separate.undo_move(&mut director, other);
    assert_eq!(director.working_solution().routes, original());
    joint.replay(&retained.expect("joint trial placements"), &mut director);
    assert_eq!(director.working_solution().routes, expected);
}
