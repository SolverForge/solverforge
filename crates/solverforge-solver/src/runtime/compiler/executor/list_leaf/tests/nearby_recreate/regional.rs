use super::super::clone_tracking::{
    meter_clones, reset_meter_clones, reset_solution_clones, solution_clones,
};
use super::super::support::{dynamic_slot_for, static_slot, static_slot_for};
use super::*;
use crate::heuristic::selector::move_selector::SearchBias::{
    self, Broaden, Escape, Focus, Ordinary,
};
use crate::stats::choice::{Ledger, Observe};
use crate::stats::CandidateTraceIdentity;

fn context(seed: u64, bias: SearchBias, adaptive: bool) -> MoveStreamContext {
    let mut context = MoveStreamContext::new(3, seed, None)
        .with_selection_order(solverforge_config::SelectionOrder::Shuffled)
        .with_adaptive_defaults(adaptive);
    context.bias = bias;
    context
}

fn draws(
    selector: &Selector,
    context: MoveStreamContext,
    max: usize,
    regional: bool,
) -> Vec<CandidateTraceIdentity> {
    let d = director(fleet());
    let mut state = selector.selector.new_stream_state();
    reset_meter_clones();
    reset_solution_clones();
    let mut cursor = selector.selector.open_cursor_with_stream_state(
        &mut state,
        &selector.providers,
        &d,
        context,
    );
    let mut trace = Vec::new();
    while let Some(m) = cursor.next_owned_candidate(d.working_solution()) {
        assert!(trace.len() < 60);
        assert!(m.is_doable(&d));
        let identity = m.candidate_trace_identity().unwrap();
        if regional && trace.len().is_multiple_of(2) {
            assert!(
                matches!(&identity, CandidateTraceIdentity::Operation(op) if op.operation == "list_regional_repair")
            );
            let owners = m.entity_indices().to_vec();
            let RuntimeListRecipe::GroupRuin { plan, .. } = m.into_recipe() else {
                panic!("expected a regional draw")
            };
            assert!(plan.regional && plan.widen && !plan.eliminate && !plan.chain);
            assert!(!plan.removed.spilled() && !plan.unit_ends.spilled());
            assert!(plan.removed.len() <= max.min(8));
            assert!(plan
                .unit_ends
                .iter()
                .copied()
                .eq(1..=plan.removed.len() as u16));
            assert_eq!(owners.len(), plan.sorted_owners().as_slice().len());
            assert!((3..=5).contains(&owners.len()));
            assert!(owners.iter().all(|&owner| owner < 12));
            let segments = plan.removed.chunk_by(|a, b| a.0 == b.0);
            assert_eq!(segments.count(), owners.len());
            // Every route has the same length and the meter minimizes position
            // difference. All segments must contain the same pivot position.
            assert!((0..2).any(|pos| owners.iter().all(|&e| plan.removed.contains(&(e, pos)))));
            for run in plan.removed.chunk_by(|a, b| a.0 == b.0) {
                assert!(run.windows(2).all(|pair| pair[0].1 + 1 == pair[1].1));
            }
        } else {
            assert!(matches!(m.into_recipe(), RuntimeListRecipe::Ruin { .. }));
        }
        trace.push(identity);
    }
    assert_eq!(trace.len(), 60);
    assert_eq!((meter_clones(), solution_clones()), (0, 0));
    trace
}

#[test]
fn regional_draws_interleave_with_the_unchanged_ordinary_stream() {
    for slot in [static_slot(), dynamic_slot_for(ListLeafKind::Ruin)] {
        let selector = ruin_selector(1, 5, slot);
        let baseline = draws(&selector, context(9, Ordinary, false), 5, false);
        for (bias, adaptive) in [
            (Broaden, false),
            (Escape, false),
            (Focus(0, 1), true),
            (Ordinary, true),
        ] {
            assert_eq!(
                baseline,
                draws(&selector, context(9, bias, adaptive), 5, false)
            );
        }
        let active = draws(&selector, context(9, Broaden, true), 5, true);
        assert!(active
            .iter()
            .skip(1)
            .step_by(2)
            .eq(baseline.iter().take(30)));
        assert_eq!(active, draws(&selector, context(9, Broaden, true), 5, true));
        let other = draws(&selector, context(10, Broaden, true), 5, true);
        assert!(active.iter().step_by(2).ne(other.iter().step_by(2)));
        assert!(active.iter().step_by(2).any(|id| id != &active[0]));
    }
    for max in [2, 3, 12] {
        draws(
            &ruin_selector(1, max, static_slot()),
            context(3, Escape, true),
            max,
            max >= 3,
        );
    }
    for slot in [
        Slot::from_static(native_slot().with_element_owner_fn(Some(|_, _| None)), 0),
        static_slot_for(ListLeafKind::Precedence),
    ] {
        draws(
            &ruin_selector(1, 5, slot),
            context(3, Broaden, true),
            5,
            false,
        );
    }
}

#[test]
fn regional_escape_respects_the_configured_minimum() {
    let selector = ruin_selector(5, 5, static_slot());
    let d = director(fleet());
    let mut state = selector.selector.new_stream_state();
    for step in [3, 7, 31, 35] {
        let mut ctx = MoveStreamContext::new(step, step + 19, None)
            .with_selection_order(solverforge_config::SelectionOrder::Shuffled)
            .with_adaptive_defaults(true);
        ctx.bias = Escape;
        let mut cursor = selector.selector.open_cursor_with_stream_state(
            &mut state,
            &selector.providers,
            &d,
            ctx,
        );
        let mut count = 0;
        while let Some(m) = cursor.next_owned_candidate(d.working_solution()) {
            if let RuntimeListRecipe::GroupRuin { plan, .. } = m.into_recipe() {
                assert!(plan.regional);
                assert_eq!(plan.removed.len(), 5);
                count += 1;
            }
        }
        assert!(count > 0);
    }
}

#[test]
fn regional_draws_leave_groups_and_short_pools_on_their_original_paths() {
    let grouped = native_slot().with_element_group_fn(Some(|_, value, members| {
        let first = value & !1;
        members.extend([first, first + 1]);
    }));
    for (slot, plan, grouped) in [
        (static_slot(), initial_plan(), false),
        (Slot::from_static(grouped, 0), fleet(), true),
    ] {
        let selector = ruin_selector(1, 5, slot);
        let d = director(plan);
        let mut state = selector.selector.new_stream_state();
        let mut cursor = selector.selector.open_cursor_with_stream_state(
            &mut state,
            &selector.providers,
            &d,
            context(5, Broaden, true),
        );
        for _ in 0..60 {
            match cursor
                .next_owned_candidate(d.working_solution())
                .unwrap()
                .into_recipe()
            {
                RuntimeListRecipe::GroupRuin { plan, .. } if grouped => assert!(!plan.regional),
                RuntimeListRecipe::Ruin { .. } if !grouped => (),
                _ => panic!("unexpected ruin recipe"),
            }
        }
        assert!(cursor.next_owned_candidate(d.working_solution()).is_none());
    }
}

#[test]
fn all_exhausted_does_not_spin() {
    for slot in [static_slot(), dynamic_slot_for(ListLeafKind::Ruin)] {
        let selector = ruin_selector(1, 5, slot);
        let d = director(fleet());
        let mut state = selector.selector.new_stream_state();
        for bias in [Escape, Ordinary] {
            let mut cursor = selector.selector.open_cursor_with_stream_state(
                &mut state,
                &selector.providers,
                &d,
                context(9, bias, true),
            );
            let mut work = Ledger::new(vec![], 1);
            for _ in 0..60 {
                assert!(cursor.pull_move(d.working_solution(), &mut work).is_some());
            }
            let probes = work.meter.probes;
            for _ in 0..3 {
                assert!(cursor.pull_move(d.working_solution(), &mut work).is_none());
                assert_eq!(work.meter.probes, probes);
            }
        }
    }
}

#[test]
fn regional_stop_preserves_the_draw_and_candidate_limit() {
    struct Cut(Ledger, u128);
    impl Observe for Cut {
        fn stopped(&mut self) -> bool {
            self.0.meter.probes >= self.1
        }
        fn ledger(&mut self) -> Option<&mut Ledger> {
            Some(&mut self.0)
        }
    }
    let selector = ruin_selector(1, 5, static_slot());
    let context = context(5, Escape, true);
    let expected = draws(&selector, context, 5, true);
    let d = director(fleet());
    let mut state = selector.selector.new_stream_state();
    let mut cursor = selector.selector.open_cursor_with_stream_state(
        &mut state,
        &selector.providers,
        &d,
        context,
    );
    let mut work = Cut(Ledger::new(vec![], 1), 3);
    assert!(cursor.pull_move(d.working_solution(), &mut work).is_none());
    assert_eq!(work.0.meter.probes, 3);
    work.1 = u128::MAX;
    for id in expected {
        let m = cursor.pull_move(d.working_solution(), &mut work).unwrap();
        assert_eq!(m.candidate_trace_identity(), Some(id));
    }
    assert!(cursor.pull_move(d.working_solution(), &mut work).is_none());
    assert_eq!(work.0.meter.probes, 3 + 30 * 22);
}
