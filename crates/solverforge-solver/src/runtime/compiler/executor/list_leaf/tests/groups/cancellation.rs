use super::*;
use crate::heuristic::r#move::list_kernel::RepairBudget;
use crate::heuristic::selector::move_selector::ResourceMoveCursor;
use crate::runtime::compiler::executor::local_search::{
    RuntimeNeighborhoodCursor, RuntimeNeighborhoodMove,
};
use crate::stats::choice::Observe;
use solverforge_config::ListRuinSourceStrategy;
use std::cell::Cell;

thread_local! {
    static READS: Cell<usize> = const { Cell::new(0) };
}

fn counted_pairs(plan: &ListPlan, element: &usize, members: &mut Vec<usize>) {
    READS.set(READS.get() + 1);
    pairs(plan, element, members);
}

#[test]
fn grouped_draw_resumes_after_one_failed_pair_or_destination_probe() {
    use crate::stats::choice::Cost;
    struct OneProbe(Cost);
    impl Observe for OneProbe {
        fn stopped(&mut self) -> bool {
            self.0.probes >= 1
        }
        fn meter(&mut self) -> Option<&mut Cost> {
            Some(&mut self.0)
        }
    }
    let d = director(initial_plan());
    let solution = d.working_solution();
    for fixture in [
        selector(
            ListLeafKind::GroupChange,
            group_change(None),
            grouped_slot(pairs),
        ),
        selector(
            ListLeafKind::GroupSwap,
            MoveSelectorConfig::ListGroupSwapMoveSelector(Default::default()),
            grouped_slot(pairs),
        ),
    ] {
        let mut stores = GroupStores::default();
        let mut writers = stores.writer();
        let open = || fixture.selector.open_cursor(&fixture.providers, &d);
        let mut baseline = open();
        let mut interrupted = open();
        let mut work = OneProbe(Cost::default());
        assert!(interrupted
            .pull_with_timing(solution, &mut work, |_| None, &mut writers)
            .is_none());
        assert_eq!(work.0.probes, 1);
        for _ in 0..3 {
            let expected = baseline
                .pull_with_timing(solution, &mut (), |_| None, &mut writers)
                .unwrap();
            let actual = interrupted
                .pull_with_timing(solution, &mut (), |_| None, &mut writers)
                .unwrap();
            assert_eq!(
                actual.candidate_trace_identity(),
                expected.candidate_trace_identity()
            );
        }
    }
}

struct StopAfterThree;
impl Observe for StopAfterThree {
    fn stopped(&mut self) -> bool {
        READS.get() == 3
    }
}

#[test]
fn grouped_open_interrupts_inside_hook_scan_and_retries_same_seed() {
    let d = director(initial_plan());
    let solution = d.working_solution();
    for fixture in [
        selector(
            ListLeafKind::GroupChange,
            group_change(None),
            grouped_slot(counted_pairs),
        ),
        selector(
            ListLeafKind::GroupSwap,
            MoveSelectorConfig::ListGroupSwapMoveSelector(Default::default()),
            grouped_slot(counted_pairs),
        ),
        whole(grouped_slot(counted_pairs)),
        selector(
            ListLeafKind::Ruin,
            MoveSelectorConfig::ListRuinMoveSelector(ListRuinMoveSelectorConfig {
                min_ruin_count: 8,
                max_ruin_count: 8,
                moves_per_step: Some(4),
                source_strategy: ListRuinSourceStrategy::Contiguous,
                max_source_routes: NonZeroU8::new(2),
                ..Default::default()
            }),
            grouped_slot(counted_pairs),
        ),
    ] {
        let mut stores = GroupStores::default();
        let mut writers = stores.writer();
        let open = || {
            fixture.selector.open_cursor_with_stream_state(
                &mut fixture.selector.new_stream_state(),
                &fixture.providers,
                &d,
                MoveStreamContext::default(),
            )
        };
        READS.set(0);
        let mut interrupted = open();
        assert_eq!(READS.get(), 0);
        assert!(interrupted
            .pull_with_timing(solution, &mut StopAfterThree, |_| None, &mut writers)
            .is_none());
        assert_eq!(READS.get(), 3);
        let mut baseline = open();
        for draw in 0..3 {
            let expected = baseline
                .pull_with_timing(solution, &mut (), |_| None, &mut writers)
                .map(|m| m.candidate_trace_identity());
            let actual = interrupted
                .pull_with_timing(solution, &mut (), |_| None, &mut writers)
                .map(|m| m.candidate_trace_identity());
            assert!(draw > 0 || expected.is_some());
            assert_eq!(actual, expected);
        }
        assert_eq!(solution.routes, initial_plan().routes);
    }
}

#[test]
fn grouped_ruin_legality_stops_in_empty_destination_run_before_any_edit() {
    use super::super::support::PositionMetric;
    type Cursor<'a> =
        RuntimeNeighborhoodCursor<'a, ListPlan, usize, PositionMetric, PositionMetric>;
    let mut plan = initial_plan();
    let last = plan.routes.pop().unwrap();
    plan.routes.resize_with(1024, Vec::new);
    plan.routes.push(last);
    let mut d = director(plan);
    let fixture = whole(grouped_slot(pairs));
    let mut cursor = fixture.selector.open_cursor_with_stream_state(
        &mut fixture.selector.new_stream_state(),
        &fixture.providers,
        &d,
        MoveStreamContext::default().with_adaptive_defaults(true),
    );
    let mov =
        RuntimeNeighborhoodMove::List(cursor.next_owned_candidate(d.working_solution()).unwrap());
    assert_eq!(mov.telemetry_label(), "runtime_list_eliminate");
    let polls = Cell::new(0);
    let stop = || {
        polls.set(polls.get() + 1);
        polls.get() == 128
    };
    let mut budget = RepairBudget::new(&stop, None);
    assert!(!Cursor::trial_doable(&mov, &mut d, &mut budget));
    assert!(budget.interrupted);
    assert_eq!(polls.get(), 128);
    assert_eq!((budget.record.edits, budget.record.scores), (0, 0));
    assert!(Cursor::trial_doable(
        &mov,
        &mut d,
        &mut RepairBudget::new(&|| false, None)
    ));
    assert_eq!(d.working_solution().routes[0], [0, 1, 2, 3]);
    assert_eq!(d.working_solution().routes[1024], [4, 5, 6, 7]);
}

#[test]
fn grouped_adaptive_sources_abort_in_owner_hook_and_retry_without_fallback() {
    let mut plan = initial_plan();
    plan.routes = vec![vec![0, 1], vec![2, 3], vec![4, 5], vec![6, 7]];
    let d = director(plan);
    let slot = native_slot()
        .with_element_group_fn(Some(pairs))
        .with_element_owner_fn(Some(|_, _| {
            READS.set(READS.get() + 1);
            None
        }));
    let fixture = whole(Slot::from_static(slot, 0));
    struct Cut;
    impl Observe for Cut {
        fn stopped(&mut self) -> bool {
            READS.get() > GROUPED
        }
    }
    for (step, label) in [(0, "runtime_list_eliminate"), (1, "runtime_list_chain")] {
        READS.set(0);
        let mut cursor = fixture.selector.open_cursor_with_stream_state(
            &mut fixture.selector.new_stream_state(),
            &fixture.providers,
            &d,
            MoveStreamContext::new(step, 3, None).with_adaptive_defaults(true),
        );
        assert!(cursor.pull_move(d.working_solution(), &mut Cut).is_none());
        // Source pool reads each member once. A chain may check one whole pair.
        assert!((GROUPED + 1..=GROUPED + 2).contains(&READS.get()));
        let next = cursor.pull_move(d.working_solution(), &mut ()).unwrap();
        assert_eq!(next.telemetry_label(), label);
    }
}
