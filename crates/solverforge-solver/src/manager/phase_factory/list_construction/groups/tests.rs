use std::any::TypeId;

use solverforge_core::domain::SolutionDescriptor;
use solverforge_core::score::SoftScore;
use solverforge_scoring::ScoreDirector;

use super::super::cheapest::ListCheapestInsertionPhase;
use super::*;
use crate::list_groups::{search_joint_placement, JointBounds, JointSearch};
use crate::phase::construction::run_construction_phase;
use crate::scope::SolverScope;

#[derive(Clone)]
struct Route {
    items: Vec<String>,
    score: Option<SoftScore>,
}

impl PlanningSolution for Route {
    type Score = SoftScore;

    fn score(&self) -> Option<SoftScore> {
        self.score
    }

    fn set_score(&mut self, score: Option<SoftScore>) {
        self.score = score;
    }
}

#[test]
fn fixed_group_reads_one_length_and_unrestricted_scan_observes_cancellation() {
    use crate::phase::control::GENERATION_POLL_INTERVAL as CHUNK;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    static CANCEL: AtomicBool = AtomicBool::new(false);
    static READS: AtomicUsize = AtomicUsize::new(0);
    const COUNT: usize = CHUNK * 4;
    let plan = Route {
        items: Vec::new(),
        score: None,
    };
    let access = ListCheapestInsertionPhase::<Route, String>::new(
        |_| 1,
        |_| Vec::new(),
        |_| COUNT,
        |_, owner| {
            if READS.fetch_add(1, Ordering::Relaxed) == 1 {
                CANCEL.store(true, Ordering::SeqCst);
            }
            owner + 1
        },
        |_, _, _, _| unreachable!(),
        |_, _, _| unreachable!(),
        |_, _| String::new(),
        |_, _| 0,
        0,
    );
    let source = RuntimeListSourceIndex::bind(&access, &plan).unwrap();
    let descriptor = SolutionDescriptor::new("Route", TypeId::of::<Route>());
    let director = ScoreDirector::simple(plan, descriptor, |_, _| COUNT);
    let mut scope = SolverScope::new(director).with_terminate(Some(&CANCEL));
    scope.start_solving();
    run_construction_phase(&mut scope, 0, "Grouped", |phase| {
        let mut unit = ConstructionUnit {
            members: smallvec::smallvec![0],
            placed_owner: OwnerRestriction::Fixed(COUNT - 1),
        };
        let owners = unit_owners(&access, &unit, &source, phase).unwrap();
        assert_eq!(owners.rows.as_slice(), &[COUNT - 1]);
        assert_eq!(owners.list_len(COUNT - 1), COUNT);
        assert!(!owners.lengths.spilled());
        assert_eq!(READS.load(Ordering::Relaxed), 1);
        unit.placed_owner = OwnerRestriction::Unrestricted;
        assert!(unit_owners(&access, &unit, &source, phase).is_none());
        assert_eq!(READS.load(Ordering::Relaxed), CHUNK + 1);
    });
}

#[test]
fn wide_group_final_carry_preserves_exact_move_allowance_but_observes_cancellation() {
    use super::super::{run_cheapest_grouped, run_regret_grouped};
    use crate::phase::control::GENERATION_POLL_INTERVAL as WIDTH;
    use std::num::NonZeroU8;
    use std::sync::atomic::{AtomicBool, Ordering};

    static FINAL_UNDO: AtomicBool = AtomicBool::new(false);
    let access = ListCheapestInsertionPhase::<Route, String>::new(
        |_| WIDTH + 1,
        |_| vec![WIDTH.to_string()],
        |_| 1,
        |s, _| s.items.len(),
        |s, _, pos, item| s.items.insert(pos, item),
        |s, _, pos| {
            let item = s.items.remove(pos);
            if pos == 1 && s.items.len() == 1 {
                FINAL_UNDO.store(true, Ordering::SeqCst);
            }
            item
        },
        |_, i| i.to_string(),
        |_, item| item.parse().unwrap(),
        0,
    );
    // Only the two contiguous placements around the existing item are legal.
    // Exhausting the second crosses a full polling interval after its undo.
    let bounds = JointBounds::from_config(NonZeroU8::new(1), None);
    let groups =
        ListElementGroups::from_hook(1, |_| Some(0), |i| *i, |_, out| out.extend(0..WIDTH));
    let placement = ListGroupPlacement::locate(&groups, 1, |_| 1, |_, _| Some(WIDTH));
    let indices: Vec<_> = (0..WIDTH).collect();
    for regret in [false, true] {
        for cancel in [false, true] {
            FINAL_UNDO.store(false, Ordering::SeqCst);
            let plan = Route {
                items: vec![WIDTH.to_string()],
                score: None,
            };
            let mut source = RuntimeListSourceIndex::bind(&access, &plan).unwrap();
            let descriptor = SolutionDescriptor::new("Route", TypeId::of::<Route>());
            let director = ScoreDirector::simple(plan, descriptor, |_, _| 1);
            let mut scope =
                SolverScope::new(director).with_terminate(cancel.then_some(&FINAL_UNDO));
            scope.start_solving();
            scope.inphase_move_count_limit = Some(2);
            let run = if regret {
                run_regret_grouped
            } else {
                run_cheapest_grouped
            };
            run(
                &access,
                &mut source,
                &indices,
                &groups,
                &placement,
                bounds,
                StepControlPolicy::ObserveConfigLimits,
                &mut scope,
            );
            assert!(FINAL_UNDO.load(Ordering::SeqCst));
            assert_eq!(scope.stats().moves_evaluated(), 2);
            assert_eq!(scope.stats().moves_applied(), u64::from(!cancel));
            let items = &scope.working_solution().items;
            if cancel {
                assert_eq!(
                    scope.terminal_reason(),
                    crate::SolverTerminalReason::Cancelled
                );
                assert_eq!(items, &[WIDTH.to_string()]);
            } else {
                assert!(items
                    .iter()
                    .map(|s| s.parse::<usize>().unwrap())
                    .eq(0..=WIDTH));
            }
        }
    }
}

#[test]
fn grouped_insertion_stops_before_scoring_and_restores_every_source() {
    use super::super::{run_cheapest_grouped, run_regret_grouped};
    use crate::phase::control::GENERATION_POLL_INTERVAL as N;
    use std::num::NonZeroU8;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    const WIDTH: usize = 2 * N + 5;
    static CANCEL: AtomicBool = AtomicBool::new(false);
    static STOP_AT: AtomicUsize = AtomicUsize::new(0);
    static INSERTS: AtomicUsize = AtomicUsize::new(0);
    static REMOVALS: AtomicUsize = AtomicUsize::new(0);
    let access = ListCheapestInsertionPhase::<Route, String>::new(
        |_| WIDTH + 1,
        |_| vec![WIDTH.to_string()],
        |_| 1,
        |s, _| s.items.len(),
        |s, _, pos, item| {
            let index = INSERTS.fetch_add(1, Ordering::Relaxed);
            assert_eq!(item.parse::<usize>().unwrap(), index % WIDTH);
            s.items.insert(pos, item);
            if index + 1 == STOP_AT.load(Ordering::Relaxed) {
                CANCEL.store(true, Ordering::SeqCst);
            }
        },
        |s, _, pos| {
            REMOVALS.fetch_add(1, Ordering::Relaxed);
            s.items.remove(pos)
        },
        |_, i| i.to_string(),
        |_, item| item.parse().unwrap(),
        0,
    );
    let bounds = JointBounds::from_config(NonZeroU8::new(1), None);
    let groups =
        ListElementGroups::from_hook(1, |_| Some(0), |i| *i, |_, out| out.extend(0..WIDTH));
    let placement = ListGroupPlacement::locate(&groups, 1, |_| 1, |_, _| Some(WIDTH));
    let indices: Vec<_> = (0..WIDTH).collect();
    for regret in [false, true] {
        // Stop on either side of the midpoint, in the final short chunk,
        // and after the first placement has already supplied a winner.
        for (stop, expected) in [
            (1, N),
            (N + 1, 2 * N),
            (WIDTH, WIDTH),
            (WIDTH + 1, WIDTH + N),
        ] {
            CANCEL.store(false, Ordering::SeqCst);
            STOP_AT.store(stop, Ordering::Relaxed);
            INSERTS.store(0, Ordering::Relaxed);
            REMOVALS.store(0, Ordering::Relaxed);
            let plan = Route {
                items: vec![WIDTH.to_string()],
                score: None,
            };
            let original_item = plan.items[0].as_ptr();
            let mut source = RuntimeListSourceIndex::bind(&access, &plan).unwrap();
            let original: Vec<_> = indices
                .iter()
                .map(|&i| source.element(i).as_ptr())
                .collect();
            let descriptor = SolutionDescriptor::new("Route", TypeId::of::<Route>());
            let director = ScoreDirector::simple(plan, descriptor, |_, _| 1);
            let mut scope = SolverScope::new(director).with_terminate(Some(&CANCEL));
            scope.start_solving();
            let before = scope.stats().score_calculations();
            let run = if regret {
                run_regret_grouped
            } else {
                run_cheapest_grouped
            };
            run(
                &access,
                &mut source,
                &indices,
                &groups,
                &placement,
                bounds,
                StepControlPolicy::ObserveConfigLimits,
                &mut scope,
            );
            assert_eq!(INSERTS.load(Ordering::Relaxed), expected);
            assert_eq!(REMOVALS.load(Ordering::Relaxed), expected);
            assert_eq!(
                scope.terminal_reason(),
                crate::SolverTerminalReason::Cancelled
            );
            let scored = u64::from(stop > WIDTH);
            assert_eq!(scope.stats().score_calculations() - before, scored);
            assert_eq!(scope.stats().moves_evaluated(), scored);
            assert_eq!(scope.stats().moves_applied(), 0);
            let items = &scope.working_solution().items;
            assert_eq!(items, &[WIDTH.to_string()]);
            assert_eq!(items[0].as_ptr(), original_item);
            for (index, ptr) in original.into_iter().enumerate() {
                assert_eq!(source.element(index).as_ptr(), ptr);
            }
        }
    }
}

#[test]
fn interrupted_unit_setup_retries_without_taking_members() {
    use crate::phase::control::GENERATION_POLL_INTERVAL as N;
    let plan = Route {
        items: Vec::new(),
        score: None,
    };
    let access = ListCheapestInsertionPhase::<Route, String>::new(
        |_| N * 2,
        |_| unreachable!(),
        |_| 1,
        |_, _| unreachable!(),
        |_, _, _, _| unreachable!(),
        |_, _, _| unreachable!(),
        |_, i| i.to_string(),
        |_, item| item.parse().unwrap(),
        0,
    );
    let source = RuntimeListSourceIndex::bind(&access, &plan).unwrap();
    let groups =
        ListElementGroups::from_hook(1, |_| Some(0), |i| *i, |_, out| out.extend(0..2 * N));
    let placement = ListGroupPlacement::locate(&groups, 1, |_| 1, |_, _| Some(N));
    let ordered: Vec<_> = (0..2 * N).rev().filter(|&i| i != N).collect();
    let original = source.element(0).as_ptr();
    let mut polls = 0;
    let units = construction_units(&source, &ordered, &groups, &placement, || {
        polls += 1;
        false
    })
    .unwrap();
    assert_eq!(polls, 10);
    assert_eq!(units.len(), 1);
    assert!(matches!(units[0].placed_owner, OwnerRestriction::Fixed(0)));
    assert!(units[0].members.iter().eq(ordered.iter().rev()));
    for interrupt in 1..=polls {
        let mut calls = 0;
        assert!(
            construction_units(&source, &ordered, &groups, &placement, || {
                calls += 1;
                calls == interrupt
            })
            .is_none()
        );
        assert_eq!(calls, interrupt);
        assert_eq!(source.element(0).as_ptr(), original);
        let retry = construction_units(&source, &ordered, &groups, &placement, || false).unwrap();
        assert_eq!(retry.len(), 1);
        assert_eq!(retry[0].members, units[0].members);
        assert!(matches!(retry[0].placed_owner, OwnerRestriction::Fixed(0)));
    }
}

#[test]
fn interrupted_joint_search_returns_original_payloads_in_source_order() {
    let plan = Route {
        items: vec!["12".into()],
        score: None,
    };
    let access = ListCheapestInsertionPhase::<Route, String>::new(
        |_| 7,
        |_| unreachable!(),
        |_| 1,
        |s, _| s.items.len(),
        |s, _, pos, item| s.items.insert(pos, item),
        |s, _, pos| s.items.remove(pos),
        |_, index| (index + 10).to_string(),
        |_, item| item.parse().unwrap(),
        0,
    );
    let mut source = RuntimeListSourceIndex::bind(&access, &plan).unwrap();
    let original = std::array::from_fn::<_, 7, _>(|i| source.element(i).as_ptr());
    let groups = ListElementGroups::from_hook(
        7,
        |i| Some(i + 10),
        |key| *key,
        |key, out| {
            if *key != 11 {
                out.extend([14, 12, 16, 10, 15, 13]);
            }
        },
    );
    let placement = ListGroupPlacement::locate(&groups, 1, |_| 1, |_, _| Some(12));
    let units =
        construction_units(&source, &[3, 1, 0, 4, 6, 5], &groups, &placement, || false).unwrap();
    assert_eq!(units.len(), 2);
    assert_eq!(units[1].members.as_slice(), &[1]);
    let unit = &units[0];
    assert_eq!(unit.members.as_slice(), &[4, 6, 0, 5, 3]);
    assert!(matches!(unit.placed_owner, OwnerRestriction::Fixed(0)));

    let descriptor = SolutionDescriptor::new("Route", TypeId::of::<Route>());
    let director = ScoreDirector::simple(plan, descriptor, |_, _| 1);
    let mut scope = SolverScope::new(director);
    scope.start_solving();
    run_construction_phase(&mut scope, 0, "Grouped", |phase| {
        let mut members = unit.take(&mut source);
        let storage = members.as_ptr();
        let mut polls = 0;
        let search = search_joint_placement(
            &[0],
            members.len(),
            |_| 1,
            JointBounds::default(),
            |entity, positions| {
                polls += 1;
                if polls == 2 {
                    return None;
                }
                evaluate_group_trial(
                    &access,
                    &mut members,
                    unit.members[0],
                    entity,
                    positions,
                    CandidateTraceSource::ListCheapestInsertionTrial,
                    0,
                    phase,
                )
                .map(|(score, _)| score)
            },
        );
        assert!(matches!(search, JointSearch::Interrupted));
        assert_eq!(polls, 2);
        assert_eq!(phase.score_director().working_solution().items, ["12"]);
        assert_eq!(members.as_ptr(), storage);
        assert_eq!(members.as_slice(), ["14", "16", "10", "15", "13"]);
        unit.put(&mut source, members);
    });
    for (index, ptr) in original.into_iter().enumerate() {
        assert_eq!(source.element(index).as_ptr(), ptr);
    }
}
