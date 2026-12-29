use super::*;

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
            .map(|r| (r.lane, r.commits, r.work, r.final_share))
            .collect::<Vec<_>>();
        let edits = trace
            .pulls
            .into_iter()
            .filter(|p| p.dispositions.contains(&Applied) && p.construction_target.is_none())
            .map(|p| (p.selector_index.unwrap(), p.identity.unwrap()))
            .collect::<Vec<_>>();
        assert_eq!(work.len(), 2);
        assert!(work.iter().all(|(_, commits, _, _)| *commits > 0));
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
            if preferred_score(&current) > preferred_score(&best) {
                best = current;
            }
        }
        assert_eq!(best, [Some(3); 8]);
        assert_eq!(values, best);
        (edits, values, work)
    };
    assert_eq!(run(true), run(false));
}
