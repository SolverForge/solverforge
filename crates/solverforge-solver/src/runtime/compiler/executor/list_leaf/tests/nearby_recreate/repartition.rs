use super::super::clone_tracking::{
    meter_clones, reset_meter_clones, reset_solution_clones, solution_clones,
};

use super::*;
use crate::heuristic::selector::move_selector::SearchBias::{Broaden, Escape, Ordinary};
use crate::stats::choice::{Ledger, Observe};

#[test]
fn sustained_escape_repartitions_only_with_strict_routes_and_retries_the_same_order() {
    struct Cut(Ledger, u128);
    impl Observe for Cut {
        fn stopped(&mut self) -> bool {
            self.0.meter.probes >= self.1
        }
        fn ledger(&mut self) -> Option<&mut Ledger> {
            Some(&mut self.0)
        }
    }
    let mut slot = native_slot().with_list_field(|s, i| &s.routes[i]);
    slot.route_get_fn = Some(|_, _| panic!("must borrow the declared field"));
    slot.route_set_fn = Some(|s, i, v| s.routes[i] = v);
    slot.route_depot_fn = Some(|_, i| 100 + i);
    slot.route_distance_fn = Some(|_, i, a, b| {
        assert!(a < 12 || a == 100 + i);
        assert!(b < 12 || b == 100 + i);
        i64::from(b < 12 && b % 6 != i) * 100 + 1
    });
    slot.route_feasible_fn = Some(|_, _, r| r.len() <= 2);
    let selector = ruin_selector(1, 5, Slot::from_static(slot, 0));
    let mut plan = fleet();
    plan.routes.truncate(6);
    plan.elements.truncate(12);
    let d = director(plan);
    for (adaptive, bias, step, expected) in [
        (false, Escape, 15, false),
        (true, Broaden, 15, false),
        (true, Escape, 15, true),
        (true, Ordinary, 16, false),
    ] {
        let mut ctx = MoveStreamContext::new(step, 9, None).with_adaptive_defaults(adaptive);
        ctx.bias = bias;
        let mut state = selector.selector.new_stream_state();
        let mut cursor = selector.selector.open_cursor_with_stream_state(
            &mut state,
            &selector.providers,
            &d,
            ctx,
        );
        let mut work = Cut(Ledger::new(vec![], 1), u128::MAX);
        reset_solution_clones();
        reset_meter_clones();
        if expected {
            work.1 = 500;
            assert!(cursor.pull_move(d.working_solution(), &mut work).is_none());
            assert!(work.0.meter.probes >= 500);
            work.1 = u128::MAX;
        }
        let m = cursor.pull_move(d.working_solution(), &mut work).unwrap();
        let identity = m.candidate_trace_identity();
        assert!(m.is_doable(&d));
        assert_eq!(
            matches!(m.into_recipe(), RuntimeListRecipe::Repartition { .. }),
            expected
        );
        if expected {
            let mut fresh = selector.selector.new_stream_state();
            let mut retry = selector.selector.open_cursor_with_stream_state(
                &mut fresh,
                &selector.providers,
                &d,
                ctx,
            );
            assert_eq!(
                retry
                    .next_owned_candidate(d.working_solution())
                    .unwrap()
                    .candidate_trace_identity(),
                identity
            );
        }
        assert_eq!((meter_clones(), solution_clones()), (0, 0));
    }
}

#[test]
fn repartition_cancellation_during_validation_skips_depot_and_retries() {
    thread_local! { static STOP: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }
    struct Cut(Ledger);
    impl Observe for Cut {
        fn stopped(&mut self) -> bool {
            STOP.get()
        }
        fn ledger(&mut self) -> Option<&mut Ledger> {
            Some(&mut self.0)
        }
    }
    let mut slot = native_slot().with_list_field(|s, i| &s.routes[i]);
    slot.route_get_fn = Some(|_, _| unreachable!());
    slot.route_set_fn = Some(|s, i, v| s.routes[i] = v);
    slot.route_depot_fn = Some(|_, i| {
        assert!(!STOP.get(), "depot called after cancellation");
        100 + i
    });
    slot.route_distance_fn = Some(|_, _, _, _| 1);
    slot.route_feasible_fn = Some(|_, _, _| {
        STOP.set(true);
        true
    });
    let selector = ruin_selector(1, 5, Slot::from_static(slot, 0));
    let d = director(fleet());
    let mut state = selector.selector.new_stream_state();
    let mut ctx = MoveStreamContext::new(15, 9, None).with_adaptive_defaults(true);
    ctx.bias = Escape;
    let mut cursor =
        selector
            .selector
            .open_cursor_with_stream_state(&mut state, &selector.providers, &d, ctx);
    for _ in 0..2 {
        STOP.set(false);
        let mut work = Cut(Ledger::new(vec![], 1));
        assert!(cursor.pull_move(d.working_solution(), &mut work).is_none());
        assert!(STOP.get());
        assert_eq!(work.0.meter.index_rows, 2);
    }
}

#[test]
fn repartition_wider_escape_can_rebuild_beyond_the_six_simultaneous_donors() {
    let mut slot = native_slot().with_list_field(|s, i| &s.routes[i]);
    slot.route_get_fn = Some(|_, _| panic!("must borrow the declared field"));
    slot.route_set_fn = Some(|s, i, v| s.routes[i] = v);
    slot.route_depot_fn = Some(|_, i| 100 + i);
    slot.route_distance_fn = Some(|_, i, _, b| i64::from(b < 24 && b % 12 != i) * 100 + 1);
    slot.route_feasible_fn = Some(|_, _, r| r.len() <= 2);
    let selector = ruin_selector(1, 5, Slot::from_static(slot, 0));
    let d = director(fleet());
    let mut state = selector.selector.new_stream_state();
    for step in (15..2048).step_by(16) {
        let mut ctx = MoveStreamContext::new(step, 9, None).with_adaptive_defaults(true);
        ctx.bias = Escape;
        let mut cursor = selector.selector.open_cursor_with_stream_state(
            &mut state,
            &selector.providers,
            &d,
            ctx,
        );
        let m = cursor.next_owned_candidate(d.working_solution()).unwrap();
        assert!(m.is_doable(&d));
        if let RuntimeListRecipe::Repartition { plan, .. } = m.into_recipe() {
            if plan.owners.len() > 6 {
                assert!(plan.order.len() <= 24);
                return;
            }
        }
    }
    panic!("no wide repair");
}

#[test]
fn repartition_oversize_neighborhood_keeps_the_six_nearest_routes() {
    let mut slot = native_slot().with_list_field(|s, i| &s.routes[i]);
    slot.route_get_fn = Some(|_, _| unreachable!());
    slot.route_set_fn = Some(|s, i, v| s.routes[i] = v);
    slot.route_depot_fn = Some(|_, i| 100 + i);
    slot.route_distance_fn = Some(|_, i, _, b| i64::from(b < 72 && b % 12 != i) * 100 + 1);
    slot.route_feasible_fn = Some(|_, _, r| r.len() <= 6);
    let selector = ruin_selector(1, 5, Slot::from_static(slot, 0));
    let mut input = fleet();
    input.elements = (0..72).collect();
    input.routes = (0..12).map(|i| (6 * i..6 * i + 6).collect()).collect();
    let d = director(input);
    let mut state = selector.selector.new_stream_state();
    for step in (15..512).step_by(16) {
        let mut ctx = MoveStreamContext::new(step, 9, None).with_adaptive_defaults(true);
        ctx.bias = Escape;
        let mut cursor = selector.selector.open_cursor_with_stream_state(
            &mut state,
            &selector.providers,
            &d,
            ctx,
        );
        let mut work = Ledger::new(vec![], 1);
        let m = cursor.pull_move(d.working_solution(), &mut work).unwrap();
        assert_eq!(work.meter.index_rows, 36, "step {step}");
        assert!(m.is_doable(&d));
    }
}

#[test]
fn dense_repartition_probes_empty_donors_only_during_escape() {
    thread_local! {static SINGLETON: std::cell::Cell<bool> = const {std::cell::Cell::new(false)};}
    let mut slot = native_slot().with_list_field(|s, i| &s.routes[i]);
    slot.route_get_fn = Some(|_, _| unreachable!());
    slot.route_set_fn = Some(|s, i, v| s.routes[i] = v);
    slot.route_depot_fn = Some(|_, i| 100 + i);
    slot.route_distance_fn = Some(|_, _, _, _| 1);
    slot.route_feasible_fn = Some(|_, _, r| {
        // Ordinary draws remove at most five of six nodes. Only rebuilding
        // a whole donor can check an insertion into a vacant route here.
        if r.len() == 1 {
            SINGLETON.set(true);
        }
        r.len() <= 6
    });
    let selector = ruin_selector(1, 5, Slot::from_static(slot, 0));
    let mut input = fleet();
    input.elements = (0..72).collect();
    input.routes = (0..12).map(|i| (6 * i..6 * i + 6).collect()).collect();
    let d = director(input);
    for (adaptive, bias, expected) in [
        (false, Escape, false),
        (true, Broaden, false),
        (true, Escape, true),
    ] {
        SINGLETON.set(false);
        let mut state = selector.selector.new_stream_state();
        for step in (15..1024).step_by(16) {
            let mut ctx = MoveStreamContext::new(step, 9, None).with_adaptive_defaults(adaptive);
            ctx.bias = bias;
            let mut cursor = selector.selector.open_cursor_with_stream_state(
                &mut state,
                &selector.providers,
                &d,
                ctx,
            );
            let m = cursor.next_owned_candidate(d.working_solution()).unwrap();
            assert!(m.is_doable(&d));
            assert!(!matches!(
                m.into_recipe(),
                RuntimeListRecipe::Repartition { .. }
            ));
            if SINGLETON.get() {
                break;
            }
        }
        assert_eq!(SINGLETON.get(), expected);
    }
    let mut state = selector.selector.new_stream_state();
    let mut ctx = MoveStreamContext::new(15, 9, None).with_adaptive_defaults(true);
    ctx.bias = Escape;
    let mut cursor =
        selector
            .selector
            .open_cursor_with_stream_state(&mut state, &selector.providers, &d, ctx);
    let mut work = Ledger::new(vec![], 1);
    work.extended_escape = true;
    let m = cursor.pull_move(d.working_solution(), &mut work).unwrap();
    assert!(m.is_doable(&d));
    // Six original routes plus four compact draws of three to five routes.
    assert!((108..=156).contains(&work.meter.index_rows));
}

#[test]
fn extended_repartition_can_retire_a_route_larger_than_a_string() {
    let mut slot = native_slot().with_list_field(|s, i| &s.routes[i]);
    slot.route_get_fn = Some(|_, _| unreachable!());
    slot.route_set_fn = Some(|s, i, v| s.routes[i] = v);
    slot.route_depot_fn = Some(|_, i| 100 + i);
    slot.route_distance_fn = Some(|_, i, a, _| if a == 100 + i { 100 } else { 1 });
    slot.route_feasible_fn = Some(|_, i, r| {
        if i == 0 {
            r.is_empty() || r.len() == 6
        } else {
            !r.is_empty()
        }
    });
    let selector = ruin_selector(1, 5, Slot::from_static(slot, 0));
    let mut input = fleet();
    input.elements = (0..17).collect();
    input.routes = std::iter::once((0..6).collect())
        .chain((6..17).map(|i| vec![i]))
        .collect();
    let d = director(input);
    let mut state = selector.selector.new_stream_state();
    let mut ctx = MoveStreamContext::new(15, 9, None).with_adaptive_defaults(true);
    ctx.bias = Escape;
    let mut cursor =
        selector
            .selector
            .open_cursor_with_stream_state(&mut state, &selector.providers, &d, ctx);
    let mut work = Ledger::new(vec![], 1);
    work.extended_escape = true;
    let m = cursor.pull_move(d.working_solution(), &mut work).unwrap();
    assert!(m.is_doable(&d));
    let RuntimeListRecipe::Repartition { plan, .. } = m.into_recipe() else {
        panic!("expected a whole-route repair")
    };
    assert_eq!((plan.owners[0], plan.before[0], plan.after[0]), (0, 6, 0));
}
