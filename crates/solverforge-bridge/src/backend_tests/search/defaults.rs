use super::*;

mod published;

#[test]
fn first_use_reports_policy_without_candidate_tracing() {
    use solverforge_config::SearchPolicy::{Adaptive, Static};

    for native in [true, false] {
        for (request, mode, reason) in [
            (None, "static", "not_qualified"),
            (Some(Adaptive), "adaptive", "solver_request"),
            (Some(Static), "static", "solver_request"),
        ] {
            let (summary, detail, values) = completed(
                native,
                SearchSetup::LimitOnly,
                request,
                vec![None; 8],
                vec![0, 1],
            );
            assert!(summary.candidate_trace.is_none() && detail.is_none());
            let plan = summary.resolved_phase_plan.unwrap();
            let [runtime] = plan.children.as_slice() else {
                panic!("the policy must not manufacture phases");
            };
            let [construction, search] = runtime.children.as_slice() else {
                panic!("expected implicit construction and local search");
            };
            assert_eq!(
                construction.kind,
                "solverforge.runtime.default_construction"
            );
            assert_eq!(attribute(search, "search_policy"), Some(mode));
            assert_eq!(attribute(search, "search_policy_reason"), Some(reason));
            assert_eq!(
                attribute(search, "selector_eligibility"),
                Some("root=eligible")
            );
            assert_eq!(summary.step_count, 48);
            assert_eq!(values, [Some(0); 8]);
        }
    }
}

#[test]
fn phase_override_exposes_a_consumed_redirect_after_truncation() {
    for native in [true, false] {
        let run = |trace| {
            let mut rows = vec![Some(0); 128];
            rows[..16].fill(Some(3));
            completed(
                native,
                SearchSetup::PhaseOverride { trace },
                Some(solverforge_config::SearchPolicy::Static),
                rows,
                vec![0, 3],
            )
        };
        let (on, detail, best) = run(true);
        let (off, absent, replay) = run(false);
        assert!(on.candidate_trace.is_none() && off.candidate_trace.is_none());
        assert!(absent.is_none());
        assert_eq!(on.resolved_phase_plan, off.resolved_phase_plan);
        let search = &off.resolved_phase_plan.as_ref().unwrap().children[0].children[0];
        for (key, value) in [
            ("search_policy", "adaptive"),
            ("search_policy_reason", "phase_request"),
            ("selector_eligibility", "root=eligible"),
            ("selection_order", "stratified_random"),
            ("weighting", "equal"),
            ("acceptor", "configured:HillClimbing"),
            ("forager", "configured:FirstAccepted"),
        ] {
            assert_eq!(attribute(search, key), Some(value), "{key}");
        }
        let trace = detail.unwrap();
        assert!(trace.truncated);
        let mut lanes = trace.search_choices().filter(|r| r.final_share.is_some());
        let change = lanes.next().unwrap();
        let swap = lanes.next().unwrap();
        assert!(lanes.next().is_none());
        assert_eq!(change.node, swap.node);
        assert_eq!((change.lane, swap.lane), (0, 1));
        // Swaps preserve the worker counts. Only changes can pass strict climbing.
        assert_eq!((change.commits, change.new_bests), (48, 48));
        assert_eq!((swap.commits, swap.new_bests), (0, 0));
        let (change_weight, total) = change.final_share.unwrap();
        let (swap_weight, swap_total) = swap.final_share.unwrap();
        assert_eq!(total, swap_total);
        assert!(change_weight > 0 && swap_weight > 0);
        assert_eq!(u128::from(change_weight) + u128::from(swap_weight), total);
        // This single flat union has one selector per lane. Completion counts
        // include non-doable pulls, which never score or need a trial undo.
        for row in [change, swap] {
            assert!(row.attempts > 0 && row.work.scores > 0);
            for summary in [&on, &off] {
                let selector = summary
                    .selector_telemetry
                    .iter()
                    .find(|s| s.selector_index == row.lane)
                    .unwrap();
                let scored = selector.moves_evaluated - selector.moves_not_doable;
                assert_eq!(row.evaluated, scored);
                assert_eq!(row.work.scores, u128::from(scored));
                assert_eq!(row.work.undos, row.work.scores);
            }
        }
        let (lane, event) = [&change, &swap]
            .into_iter()
            .find_map(|r| r.redirect.map(|event| (r.lane, event)))
            .expect("a learned share must change a consumed turn");
        assert_ne!(lane, event.previous_lane);
        assert!(event.attempt > event.updated_after && event.updated_after > 0);
        assert_ne!(
            u128::from(event.before.0) * event.after.1,
            u128::from(event.after.0) * event.before.1
        );
        assert_eq!(preferred_score(&best), DynamicScore::soft(64));
        assert_eq!(best, replay);
        assert_eq!(on.applied_move_trace, off.applied_move_trace);
        assert_eq!(on.score_calculations, off.score_calculations);
    }
}

#[test]
fn configured_phase_preserves_backend_draws_when_selector_is_omitted() {
    use solverforge_config::SearchPolicy;
    use solverforge_solver::CandidateTraceDisposition::Applied;
    for native in [true, false] {
        let first = |policy| {
            let (trace, _) = run_rows(
                native,
                SearchSetup::DefaultSelector,
                Some(policy),
                vec![Some(0); 2],
                vec![0, 1],
            );
            trace
                .pulls
                .into_iter()
                .find(|p| p.dispositions.contains(&Applied))
                .unwrap()
                .identity
                .unwrap()
        };
        assert_eq!(first(SearchPolicy::Adaptive), first(SearchPolicy::Static));
    }
}

#[test]
fn automatic_native_and_dynamic_agree() {
    use solverforge_config::SearchPolicy;
    use solverforge_solver::{
        CandidateTraceCoordinate::Unsigned, CandidateTraceDisposition::Applied,
        CandidateTraceIdentity::Operation,
    };

    let run = |native, rows, policy| {
        let (trace, values) = run_rows(
            native,
            SearchSetup::Automatic,
            policy,
            vec![None; rows],
            vec![0, 1],
        );
        assert!(!trace.truncated);
        let [runtime] = trace.header.resolved_phase_plan.children.as_slice() else {
            panic!("expected one implicit runtime");
        };
        let [construction, search] = runtime.children.as_slice() else {
            panic!("expected default construction and search");
        };
        assert_eq!(
            construction.kind,
            "solverforge.runtime.default_construction"
        );
        assert_eq!(search.kind, "solverforge.runtime.default_local_search");
        let reason = if policy.is_none() {
            "not_qualified"
        } else {
            "solver_request"
        };
        let adaptive = policy == Some(SearchPolicy::Adaptive);
        assert_eq!(
            attribute(search, "search_policy"),
            Some(if adaptive { "adaptive" } else { "static" })
        );
        if adaptive {
            let lanes = trace
                .search_choices()
                .filter(|r| r.final_share.is_some())
                .collect::<Vec<_>>();
            assert_eq!(lanes.len(), 2);
            assert!(lanes.iter().all(|r| r.commits > 0));
        }
        assert_eq!(attribute(search, "search_policy_reason"), Some(reason));
        let families = ["scalar_change", "scalar_swap"];
        assert_eq!(search.children.len(), families.len());
        for (selector, family) in search.children.iter().zip(families) {
            assert_eq!(attribute(selector, "family"), Some(family));
            assert_eq!(attribute(selector, "slots"), Some("0:0:Task:worker"));
        }
        let mut applied = trace
            .pulls
            .into_iter()
            .filter(|p| p.dispositions.contains(&Applied));
        for row in 0..rows {
            let placement = applied.next().unwrap();
            assert_eq!(placement.construction_target.unwrap().entity_index, row);
            assert_eq!(placement.candidate_index, 0);
        }
        let mut reached = [false; 2];
        let edits = applied
            .enumerate()
            .map(|(step, pull)| {
                let lane = pull.selector_index.unwrap();
                reached[lane] = true;
                let Some(Operation(op)) = pull.identity else {
                    panic!("missing scalar edit")
                };
                assert_eq!(op.operation, families[lane]);
                assert_eq!(op.variable_name.as_deref(), Some("worker"));
                if rows == 1 {
                    assert_eq!(op.components, [Unsigned(0), Unsigned(1 - step as u64 % 2)]);
                }
                (lane, op)
            })
            .collect::<Vec<_>>();
        assert_eq!(edits.len(), 48 - rows);
        assert_eq!(reached, [true, rows > 1]);
        assert_eq!(values, vec![Some(0); rows]);
        (edits, values)
    };
    // One binary row has a unique doable edit regardless of leaf salt.
    assert_eq!(run(true, 1, None), run(false, 1, None));
    for rows in [2, 8] {
        let adaptive = Some(SearchPolicy::Adaptive);
        assert_eq!(run(true, rows, adaptive), run(false, rows, adaptive));
    }
    // With both operators live, preserve each backend's seeded static trajectory.
    for native in [true, false] {
        let baseline = run(native, 2, None);
        assert_eq!(
            baseline.0[0].1.components,
            [Unsigned(u64::from(native)), Unsigned(1)]
        );
        assert_eq!(baseline, run(native, 2, Some(SearchPolicy::Static)));
    }
}

#[test]
fn adaptive_scalar_defaults_publish_the_best_selected_edits() {
    use solverforge_config::SearchPolicy;
    use solverforge_solver::{
        CandidateTraceCoordinate::Unsigned, CandidateTraceDisposition::Applied,
        CandidateTraceIdentity::Operation,
    };

    let run = |native| {
        let (trace, values) = run_rows(
            native,
            SearchSetup::Automatic,
            Some(SearchPolicy::Adaptive),
            vec![None; 8],
            vec![0, 3],
        );
        assert!(!trace.truncated);
        let work = trace
            .search_choices()
            .filter(|r| r.final_share.is_some())
            .map(|r| (r.lane, r.commits, r.new_bests, r.work, r.final_share))
            .collect::<Vec<_>>();
        let edits = trace
            .pulls
            .into_iter()
            .filter(|p| p.dispositions.contains(&Applied) && p.construction_target.is_none())
            .map(|p| (p.selector_index.unwrap(), p.identity.unwrap()))
            .collect::<Vec<_>>();
        assert_eq!(work.len(), 2);
        let mut commits = [0_u64; 2];
        let mut new_bests = [0_u64; 2];
        // Replay the selected changes and swaps from first fit. Later accepted
        // losses must not replace the incumbent returned to the caller.
        let mut current = [Some(0); 8];
        let mut best = current;
        for (lane, identity) in &edits {
            let Operation(op) = identity else {
                panic!("expected a scalar edit")
            };
            let [Unsigned(row), Unsigned(target)] = op.components.as_slice() else {
                panic!("expected a row and a target")
            };
            let (row, target) = (*row as usize, *target as usize);
            match (*lane, op.operation.as_str()) {
                (0, "scalar_change") => {
                    assert_ne!(current[row], Some(target));
                    current[row] = Some(target);
                }
                (1, "scalar_swap") => {
                    assert_ne!(current[row], current[target]);
                    current.swap(row, target);
                }
                _ => panic!("unexpected lane or operation"),
            }
            commits[*lane] += 1;
            if preferred_score(&current) > preferred_score(&best) {
                new_bests[*lane] += 1;
                best = current;
            }
        }
        for (lane, &(reported_lane, applied, gains, _, _)) in work.iter().enumerate() {
            assert_eq!(reported_lane, lane);
            assert!(commits[lane] > 0);
            assert_eq!((applied, gains), (commits[lane], new_bests[lane]));
        }
        assert_eq!(best, [Some(3); 8]);
        assert_eq!(values, best);
        (edits, values, work)
    };
    assert_eq!(run(true), run(false));
}
