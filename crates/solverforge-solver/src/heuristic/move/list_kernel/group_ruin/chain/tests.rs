use super::{GroupRuinPlan, RuinUndo, Trail, Winner};
use crate::heuristic::r#move::list_kernel::StaticListRuinAccess;
use crate::list_groups::JointBounds;
use smallvec::smallvec;
use solverforge_core::domain::{PlanningSolution, SolutionDescriptor};
use solverforge_core::score::SoftScore;
use solverforge_scoring::ScoreDirector;
use std::any::TypeId;

mod cycle;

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
    let (access, plan) = fixture();
    let mut values = (0..10).map(Some).collect();
    let mut trail = Trail {
        values: &mut values,
        placed: RuinUndo::new(),
        winner: Winner::default(),
    };
    assert!(trail.push(&access, &mut d, 1, 0, 1..9, &mut ()));
    for start in [1, 0] {
        assert!(trail.push(&access, &mut d, 2, 8, start..start + 2, &mut ()));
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
    assert!(trail.push(&access, &mut d, 1, 0, 0..8, &mut ()));
    assert!(trail.push(&access, &mut d, 0, 8, 0..2, &mut ()));
    assert!(!trail.winner.prefers(&trail.placed, 0));
    trail.rewind(&access, &mut d, 8);
    assert!(trail.push(&access, &mut d, 2, 8, 1..3, &mut ()));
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

thread_local! {
    static WRITES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn fixture() -> (StaticListRuinAccess<Plan, usize>, GroupRuinPlan) {
    let access = StaticListRuinAccess {
        entity_count: |_: &Plan| 3,
        list_len: |s, i| s.routes[i].len(),
        list_get: |s, i, p| s.routes[i].get(p).copied(),
        list_remove: |s, i, p| {
            WRITES.set(WRITES.get() + 1);
            s.routes[i].remove(p)
        },
        list_insert: |s, i, p, v| {
            WRITES.set(WRITES.get() + 1);
            s.routes[i].insert(p, v)
        },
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
    (access, plan)
}

#[test]
fn terminal_skips_both_sources_when_the_first_unit_spans_multiple_members() {
    use crate::heuristic::r#move::list_kernel::{
        group_ruin_trial, group_ruin_undo_move, RepairBudget,
    };
    let (access, plan) = fixture();
    let original = [(0..8).collect::<Vec<_>>(), vec![8, 9], vec![]];
    let mut d = ScoreDirector::simple(
        Plan {
            routes: original.clone(),
            score: None,
        },
        SolutionDescriptor::new("Plan", TypeId::of::<Plan>()),
        |_, _| 3,
    );
    let baseline = d.calculate_score();
    let mut budget = RepairBudget::new(&|| false, None);
    let undo = group_ruin_trial(&access, &plan, &[0, 1], &mut d, &mut budget);
    // One removal, one pivot, one open closure and two replay edits.
    assert_eq!((budget.record.edits, budget.record.scores), (5, 1));
    assert_eq!(
        d.working_solution().routes,
        [vec![], (0..8).collect::<Vec<_>>(), vec![8, 9]]
    );
    group_ruin_undo_move(&access, &plan, &undo, &mut d);
    assert_eq!(d.working_solution().routes, original);
    assert_eq!(d.calculate_score(), baseline);
}

#[test]
fn interrupted_member_writes_restore_the_exact_prefix_across_owners() {
    use crate::heuristic::r#move::list_kernel::{
        group_ruin_trial, group_ruin_undo_move, RepairBudget,
    };
    let (access, mut plan) = fixture();
    let original = [(0..8).collect::<Vec<_>>(), vec![8, 9, 20], vec![30]];
    let mut d = ScoreDirector::simple(
        Plan {
            routes: original.clone(),
            score: None,
        },
        SolutionDescriptor::new("Plan", TypeId::of::<Plan>()),
        |_, _| 3,
    );
    let baseline = d.calculate_score();
    for chain in [false, true] {
        plan.chain = chain;
        let mut full = RepairBudget::new(&|| false, None);
        WRITES.set(0);
        let steps = group_ruin_trial(&access, &plan, &[0, 1], &mut d, &mut full);
        assert_eq!(steps.len(), 10);
        let total = WRITES.get();
        group_ruin_undo_move(&access, &plan, &steps, &mut d);
        // Stop once inside removal, first trial and final reconstruction.
        for cut in (1..10).chain(11..18).chain(if chain {
            total - 9..=total
        } else {
            total - 1..=total
        }) {
            WRITES.set(0);
            let stop = || WRITES.get() == cut;
            let mut budget = RepairBudget::new(&stop, None);
            let result = group_ruin_trial(&access, &plan, &[0, 1], &mut d, &mut budget);
            assert!(
                budget.interrupted && result.is_empty(),
                "chain={chain}, cut={cut}"
            );
            if cut < 10 {
                assert_eq!(WRITES.get(), 2 * cut);
                assert_eq!((budget.record.edits, budget.record.scores), (1, 0));
            } else if cut < 18 {
                assert_eq!(budget.record.scores, 0);
            } else {
                assert_eq!(budget.record.scores, full.record.scores);
            }
            assert_eq!(d.working_solution().routes, original);
            assert_eq!(d.calculate_score(), baseline);
        }
    }
}

#[test]
fn rejected_swap_costs_an_edit_but_the_same_pending_stop_can_return_after_a_different_pivot() {
    use super::Control;
    use crate::heuristic::r#move::list_kernel::{
        group_ruin_trial, group_ruin_undo_move, RepairBudget,
    };
    use solverforge_core::{ConstraintRef, ImpactType};
    use solverforge_scoring::stream::collection_extract::{source, ChangeSource};
    use solverforge_scoring::IncrementalUniConstraint;
    let (access, mut plan) = fixture();
    plan.removed = smallvec![(0, 0), (1, 0)];
    plan.unit_ends = smallvec![1, 2];
    plan.widen = true;
    let original = [vec![0], vec![1, 2], vec![]];
    let penalty = IncrementalUniConstraint::new(
        ConstraintRef::new("", "return after second pivot"),
        ImpactType::Penalty,
        source(
            (|p: &Plan| p.routes.as_slice()) as fn(&Plan) -> &[Vec<usize>],
            ChangeSource::Descriptor(0),
        ),
        |p: &Plan, row: &Vec<usize>| {
            if std::ptr::eq(row, &p.routes[0]) {
                row.as_slice() != [1]
            } else if std::ptr::eq(row, &p.routes[1]) {
                row.as_slice() != [2, 0]
            } else {
                !row.is_empty()
            }
        },
        |_: &Vec<usize>| SoftScore::of(1),
        false,
    );
    let mut d = ScoreDirector::new(
        Plan {
            routes: original.clone(),
            score: None,
        },
        (penalty,),
    );
    assert_eq!(d.calculate_score(), SoftScore::of(-2));
    // Removal, two pivots, two returns (one excluded), two open
    // transfers and two replay edits. Only three closures are scored.
    for (limit, scores) in [(3, 0), (8, 3), (9, 3)] {
        let mut budget = RepairBudget::new(&|| false, Some(3));
        let undo = budget.with_edits(limit, |control| {
            group_ruin_trial(&access, &plan, &[0, 1], &mut d, control)
        });
        assert_eq!((budget.record.edits, budget.record.scores), (limit, scores));
        assert_eq!(budget.interrupted, limit < 9);
        if limit < 9 {
            assert!(undo.is_empty());
        } else {
            assert_eq!(d.working_solution().routes, [vec![1], vec![2, 0], vec![]]);
            assert_eq!(d.calculate_score(), SoftScore::of(0));
            group_ruin_undo_move(&access, &plan, &undo, &mut d);
        }
        assert_eq!(d.working_solution().routes, original);
        assert_eq!(d.calculate_score(), SoftScore::of(-2));
    }
}

#[test]
fn blocked_pair_rewinds_each_pivot_before_ordinary_repair_can_keep_it_home() {
    use super::Control;
    use crate::heuristic::r#move::list_kernel::{
        group_ruin_is_doable, group_ruin_trial, group_ruin_undo_move, RepairBudget,
    };
    use solverforge_core::{ConstraintRef, ImpactType};
    use solverforge_scoring::stream::collection_extract::{source, ChangeSource};
    use solverforge_scoring::IncrementalUniConstraint;

    let (mut access, mut plan) = fixture();
    plan.removed = smallvec![(0, 0), (1, 0), (1, 2)];
    plan.unit_ends = smallvec![1, 3];
    access.element_owner_fn = Some(|_, &stop| (stop == 2).then_some(1));
    let original = [vec![0], vec![1, 3, 2], vec![4]];
    let penalty = IncrementalUniConstraint::new(
        ConstraintRef::new("", "keep pair around anchor"),
        ImpactType::Penalty,
        source(
            (|p: &Plan| p.routes.as_slice()) as fn(&Plan) -> &[Vec<usize>],
            ChangeSource::Descriptor(0),
        ),
        |_: &Plan, row: &Vec<usize>| !matches!(row.as_slice(), [] | [3] | [4] | [4, 0] | [1, 3, 2]),
        |_: &Vec<usize>| SoftScore::of(1),
        false,
    );
    let mut d = ScoreDirector::new(
        Plan {
            routes: original.clone(),
            score: None,
        },
        (penalty,),
    );
    assert_eq!(d.calculate_score(), SoftScore::of(-1));
    thread_local! {
        static PIVOTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }
    let ordinary_insert = access.list_insert;
    for chain in [true, false] {
        plan.chain = chain;
        // Preflight rejects the fixed terminal. Exercise the kernel directly
        // too: neither attempted handoff may leak into the next insertion.
        assert_eq!(
            group_ruin_is_doable(&access, &plan, &[0, 1], &d, &mut ()),
            !chain
        );
        access.list_insert = if chain {
            |s, owner, pos, value| {
                if owner == 1 && value == 0 {
                    assert_eq!(s.routes, [vec![], vec![3], vec![4]]);
                    assert_eq!(pos, PIVOTS.get());
                    PIVOTS.set(pos + 1);
                }
                s.routes[owner].insert(pos, value);
            }
        } else {
            ordinary_insert
        };
        for limit in [2, 11] {
            PIVOTS.set(0);
            let mut budget = RepairBudget::new(&|| false, Some(8));
            let undo = budget.with_edits(limit, |control| {
                group_ruin_trial(&access, &plan, &[0, 1], &mut d, control)
            });
            assert_eq!(budget.interrupted, limit == 2);
            if chain {
                assert_eq!(PIVOTS.get(), if limit == 2 { 1 } else { 2 });
                assert_eq!(budget.record.edits, limit.min(3));
                assert_eq!(budget.record.scores, 0);
                assert!(undo.is_empty());
            } else if limit == 2 {
                assert_eq!((budget.record.edits, budget.record.scores), (2, 1));
                assert!(undo.is_empty());
            } else {
                // Five singleton gaps and three ordered pair placements.
                assert_eq!((budget.record.edits, budget.record.scores), (11, 8));
                assert_eq!(
                    d.working_solution().routes,
                    [vec![], vec![1, 3, 2], vec![4, 0]]
                );
                assert_eq!(d.calculate_score(), SoftScore::of(0));
                group_ruin_undo_move(&access, &plan, &undo, &mut d);
            }
            assert_eq!(d.working_solution().routes, original);
            assert_eq!(d.calculate_score(), SoftScore::of(-1));
        }
    }
}

#[test]
fn cancellation_inside_wide_terminal_cursor_discards_scored_siblings_and_rewinds_pivot() {
    use crate::heuristic::r#move::list_kernel::{
        group_ruin_trial, group_ruin_undo_move, RepairBudget,
    };
    use solverforge_core::{ConstraintRef, ImpactType};
    use solverforge_scoring::stream::collection_extract::{source, ChangeSource};
    use solverforge_scoring::IncrementalUniConstraint;
    use std::cell::Cell;

    const WIDTH: usize = 32;
    let (access, mut plan) = fixture();
    plan.removed = std::iter::once((0, 0))
        .chain((0..WIDTH).map(|pos| (1, pos)))
        .collect();
    plan.unit_ends = smallvec![1, (WIDTH + 1) as u16];
    plan.bounds = JointBounds::from_config(std::num::NonZeroU8::new(1), None);
    let original = [vec![0], (1..=WIDTH).collect(), vec![WIDTH + 1, WIDTH + 2]];
    let penalty = IncrementalUniConstraint::new(
        ConstraintRef::new("", "separate anchors"),
        ImpactType::Penalty,
        source(
            (|p: &Plan| p.routes.as_slice()) as fn(&Plan) -> &[Vec<usize>],
            ChangeSource::Descriptor(0),
        ),
        |_: &Plan, row: &Vec<usize>| row.windows(2).any(|w| w == [WIDTH + 1, WIDTH + 2]),
        |_: &Vec<usize>| SoftScore::of(1),
        false,
    );
    let mut d = ScoreDirector::new(
        Plan {
            routes: original.clone(),
            score: None,
        },
        (penalty,),
    );
    assert_eq!(d.calculate_score(), SoftScore::of(-1));

    // Removal, one live pivot, then both endpoint closures inserted and rewound.
    // With no gaps, setup, the reverse scan and the refill each poll WIDTH times.
    let after_endpoints = WIDTH + 1 + 1 + 4 * WIDTH;
    for cut in [WIDTH / 2, WIDTH + WIDTH / 2, 2 * WIDTH + WIDTH / 2] {
        WRITES.set(0);
        let polls = Cell::new(0);
        let stop = || {
            if WRITES.get() != after_endpoints {
                return false;
            }
            polls.set(polls.get() + 1);
            polls.get() == cut
        };
        let mut budget = RepairBudget::new(&stop, None);
        let undo = group_ruin_trial(&access, &plan, &[0, 1], &mut d, &mut budget);
        assert!(budget.interrupted && undo.is_empty(), "cut={cut}");
        assert_eq!(polls.get(), cut);
        assert_eq!((budget.record.edits, budget.record.scores), (4, 2));
        assert_eq!(WRITES.get(), after_endpoints + 1 + WIDTH + 1);
        assert_eq!(d.working_solution().routes, original);
        assert_eq!(d.calculate_score(), SoftScore::of(-1));
    }

    let mut retry = RepairBudget::new(&|| false, None);
    let undo = group_ruin_trial(&access, &plan, &[0, 1], &mut d, &mut retry);
    assert!(!retry.interrupted);
    assert_eq!((retry.record.edits, retry.record.scores), (7, 3));
    assert_eq!(undo.len(), WIDTH + 1);
    let interior = std::iter::once(WIDTH + 1)
        .chain(1..=WIDTH)
        .chain([WIDTH + 2])
        .collect();
    assert_eq!(d.working_solution().routes, [vec![], vec![0], interior]);
    assert_eq!(d.calculate_score(), SoftScore::of(0));
    group_ruin_undo_move(&access, &plan, &undo, &mut d);
    assert_eq!(d.working_solution().routes, original);
    assert_eq!(d.calculate_score(), SoftScore::of(-1));
}

#[test]
fn ordinary_joint_windows_charge_excluded_gaps_without_scoring_them() {
    use super::Control;
    use crate::heuristic::r#move::list_kernel::{
        group_ruin_trial, group_ruin_undo_move, RepairBudget,
    };
    let (access, mut plan) = fixture();
    plan.chain = false;
    plan.bounds = JointBounds::from_config(std::num::NonZeroU8::new(1), None);
    let original = [(0..8).collect::<Vec<_>>(), vec![8, 9, 20], vec![30]];
    let mut d = ScoreDirector::simple(
        Plan {
            routes: original.clone(),
            score: None,
        },
        SolutionDescriptor::new("Plan", TypeId::of::<Plan>()),
        |_, _| 3,
    );
    // Five starts, then thirteen starts of which seven split the first unit.
    // Add one source removal and two final insertions.
    for limit in [0, 1, 19, 20, 21] {
        let mut budget = RepairBudget::new(&|| false, Some(11));
        let undo = budget.with_edits(limit, |control| {
            group_ruin_trial(&access, &plan, &[0, 1], &mut d, control)
        });
        assert_eq!(budget.record.edits, limit);
        assert_eq!(budget.interrupted, limit < 21);
        if limit < 21 {
            assert!(undo.is_empty());
        } else {
            assert_eq!(budget.record.scores, 11);
            assert_eq!(undo.len(), 10);
            group_ruin_undo_move(&access, &plan, &undo, &mut d);
        }
        assert_eq!(d.working_solution().routes, original);
    }
}
