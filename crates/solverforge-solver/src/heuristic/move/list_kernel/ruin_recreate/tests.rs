use crate::heuristic::r#move::list_kernel::{
    ruin_trial, ruin_undo_move, single_ruin_source, RecreateDestinations, RepairBudget,
    StaticListRuinAccess,
};
use smallvec::smallvec;
use solverforge_core::domain::{PlanningSolution, SolutionDescriptor};
use solverforge_core::score::SoftScore;
use solverforge_scoring::ScoreDirector;
use std::any::TypeId;
use std::cell::Cell;

#[derive(Clone, Debug)]
struct Plan {
    route: Vec<usize>,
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

thread_local! {
    static GRAPHS: Cell<usize> = const { Cell::new(0) };
    static READS: Cell<Option<usize>> = const { Cell::new(None) };
    static REMOVED: Cell<bool> = const { Cell::new(false) };
}

fn director(count: usize) -> ScoreDirector<Plan, ()> {
    ScoreDirector::simple(
        Plan {
            route: (0..count).collect(),
            score: None,
        },
        SolutionDescriptor::new("Plan", TypeId::of::<Plan>()),
        |_, _| 1,
    )
}

fn chain() -> StaticListRuinAccess<Plan, usize> {
    StaticListRuinAccess {
        entity_count: |_| 1,
        list_len: |s, _| s.route.len(),
        list_get: |s, _, position| {
            READS.set(READS.get().map(|n| n + 1));
            s.route.get(position).copied()
        },
        list_remove: |s, _, position| {
            let value = s.route.remove(position);
            REMOVED.set(s.route.len() == 4);
            value
        },
        list_insert: |s, _, position, value| s.route.insert(position, value),
        element_owner_fn: Some(|s, _| {
            READS.set((s.route.len() == 5).then_some(0));
            Some(0)
        }),
        precedence_element_count: Some(|_| {
            GRAPHS.set(GRAPHS.get() + 1);
            6
        }),
        precedence_index_to_element: Some(|_, i| i),
        precedence_successors_fn: Some(|_, &i, out| {
            if i < 5 {
                out.push(i + 1);
            }
        }),
        variable_name: "route",
        descriptor_index: 0,
        list_field: None,
    }
}

#[test]
fn cancel_during_rejected_insertions_restores_prior_winner() {
    let mut director = director(6);
    let access = chain();
    let sources = single_ruin_source(0, smallvec![4, 5]);
    let original = director.calculate_score();
    for before_graph in [true, false] {
        GRAPHS.set(0);
        READS.set(None);
        REMOVED.set(false);
        let stop = || {
            if before_graph {
                REMOVED.get()
            } else {
                // The chain forces 5 after 4. Positions 0, 1 and 2 read
                // one, two and two neighbors, all rejected without scoring.
                READS.get().is_some_and(|reads| reads >= 5)
            }
        };
        let mut budget = RepairBudget::new(&stop, None);
        let steps = ruin_trial(
            &access,
            &sources,
            false,
            &RecreateDestinations::ALL,
            &mut director,
            &mut budget,
        );
        assert!(budget.interrupted && steps.is_empty());
        let work = (budget.record.edits, budget.record.scores);
        if before_graph {
            assert_eq!(GRAPHS.get(), 0);
            assert_eq!(work, (2, 0));
        } else {
            assert_eq!(GRAPHS.get(), 2);
            assert_eq!(READS.get(), Some(5));
            // Both removed values must follow 3, even while 4 is absent.
            assert_eq!(work, (5, 2));
        }
        assert_eq!(director.working_solution().route, [0, 1, 2, 3, 4, 5]);
        assert_eq!(director.calculate_score(), original);
    }
    let mut retry = RepairBudget::new(&|| false, Some(3));
    let steps = ruin_trial(
        &access,
        &sources,
        false,
        &RecreateDestinations::ALL,
        &mut director,
        &mut retry,
    );
    assert_eq!(&steps[..], &[(0, 4, 0), (0, 5, 1)]);
    assert_eq!((retry.record.edits, retry.record.scores), (7, 3));
    ruin_undo_move(&access, &sources, &steps, &mut director);
    assert_eq!(director.working_solution().route, [0, 1, 2, 3, 4, 5]);
}

#[test]
fn interrupt_each_graph_and_cycle_poll_then_retry_in_order() {
    let mut director = director(6);
    let access = chain();
    let sources = single_ruin_source(0, smallvec![4, 5]);
    let mut run = |cut| {
        GRAPHS.set(0);
        READS.set(None);
        let polls = Cell::new(0);
        let build = Cell::new(0);
        let walk = Cell::new(0);
        let stop = || {
            polls.set(polls.get() + 1);
            if GRAPHS.get() == 2 {
                match READS.get() {
                    None => build.set(build.get() + 1),
                    Some(1) => walk.set(walk.get() + 1),
                    _ => {}
                }
            }
            polls.get() == cut
        };
        let mut budget = RepairBudget::new(&stop, None);
        let steps = ruin_trial(
            &access,
            &sources,
            false,
            &RecreateDestinations::ALL,
            &mut director,
            &mut budget,
        );
        if cut == 0 {
            assert!(!budget.interrupted);
            assert_eq!(&steps[..], &[(0, 4, 0), (0, 5, 1)]);
            assert_eq!((budget.record.edits, budget.record.scores), (7, 3));
            // Exceed the six source reads on rebuild, and both six-element
            // lookups between neighbor reads, to prove internal polling.
            assert!(build.get() > 12 && walk.get() > 12);
            let before_undo = polls.get();
            ruin_undo_move(&access, &sources, &steps, &mut director);
            assert_eq!(polls.get(), before_undo);
        } else {
            assert!(budget.interrupted && steps.is_empty(), "poll {cut}");
        }
        assert_eq!(director.working_solution().route, [0, 1, 2, 3, 4, 5]);
        polls.get()
    };
    let polls = run(0);
    for cut in 1..=polls {
        run(cut);
        assert_eq!(run(0), polls);
    }
}

#[test]
fn ordinary_edit_limit_unwinds_even_with_scores_left() {
    use crate::heuristic::r#move::list_kernel::Control;

    let mut director = director(4);
    let original = director.calculate_score();
    let access = StaticListRuinAccess {
        precedence_element_count: None,
        element_owner_fn: None,
        ..chain()
    };
    let sources = single_ruin_source(0, smallvec![2, 3]);
    // Two removals, two three-gap sweeps, a winner, four gaps, a winner.
    for (limit, scores) in [(0, 0), (1, 0), (5, 3), (9, 6), (11, 8), (13, 10), (14, 10)] {
        let mut budget = RepairBudget::new(&|| false, Some(11));
        let steps = budget.with_edits(limit, |control| {
            ruin_trial(
                &access,
                &sources,
                false,
                &RecreateDestinations::ALL,
                &mut director,
                control,
            )
        });
        assert_eq!((budget.record.edits, budget.record.scores), (limit, scores));
        assert_eq!(budget.interrupted, limit < 14);
        if limit < 14 {
            assert!(steps.is_empty());
        } else {
            assert_eq!(&steps[..], &[(0, 0, 0), (0, 0, 1)]);
            ruin_undo_move(&access, &sources, &steps, &mut director);
        }
        assert_eq!(director.working_solution().route, [0, 1, 2, 3]);
        assert_eq!(director.calculate_score(), original);
    }
}

#[test]
fn ordinary_scan_reaches_every_position_up_to_parent_score_limit() {
    let mut director = director(700);
    let access = StaticListRuinAccess {
        precedence_element_count: None,
        element_owner_fn: None,
        ..chain()
    };
    let sources = single_ruin_source(0, smallvec![699]);
    for limit in [699, 700] {
        let mut budget = RepairBudget::new(&|| false, Some(limit));
        let steps = ruin_trial(
            &access,
            &sources,
            false,
            &RecreateDestinations::ALL,
            &mut director,
            &mut budget,
        );
        assert_eq!(budget.record.scores, limit);
        if limit == 699 {
            // The final insertion is undone when its score is denied.
            assert!(budget.interrupted && steps.is_empty());
            assert_eq!(budget.record.edits, 701);
        } else {
            assert!(!budget.interrupted);
            assert_eq!(budget.record.edits, 702);
            assert_eq!(&steps[..], &[(0, 0, 0)]);
            ruin_undo_move(&access, &sources, &steps, &mut director);
        }
        assert!(director.working_solution().route.iter().copied().eq(0..700));
    }
}
