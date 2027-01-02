use super::{build_plan, completed_with_detail, Plan, SolverEvent, SolverManager};

#[path = "choices/published.rs"]
mod published;

fn sibling_config(cap: usize) -> &'static str {
    union_config(
        "adaptive",
        r#""none""#,
        &format!("[candidate_trace]\nmax_entries = {cap}"),
        20,
        "type = \"tabu_search\"\nentity_tabu_size = 1",
        "list_change_move_selector",
    )
}

fn union_config(
    mode: &str,
    workers: &str,
    trace: &str,
    steps: usize,
    acceptance: &str,
    first: &str,
) -> &'static str {
    Box::leak(
        format!(
            r#"
random_seed = 7
move_thread_count = {workers}
search_policy = "{mode}"
{trace}
[[phases]]
type = "construction_heuristic"
construction_heuristic_type = "list_cheapest_insertion"
[[phases]]
type = "local_search"
[phases.termination]
step_count_limit = {steps}
[phases.acceptor]
{acceptance}
[phases.move_selector]
type = "union_move_selector"
[[phases.move_selector.selectors]]
type = "{first}"
[[phases.move_selector.selectors]]
type = "list_change_move_selector"
"#
        )
        .into_boxed_str(),
    )
}

#[test]
fn changed_share_redirects_a_consumed_pull_after_trace_truncation() {
    let mut baseline = None;
    for workers in [r#""none""#, "{ count = 2 }", "{ count = 4 }"] {
        let config = union_config(
            "adaptive",
            workers,
            "[candidate_trace]\nmax_entries = 1",
            256,
            r#"type = "simulated_annealing"
level_temperatures = [1.0, 1000.0]
[phases.forager]
type = "first_accepted""#,
            "list_swap_move_selector",
        );
        let (_, detail, _) = completed_with_detail(config);
        let trace = detail.unwrap();
        assert!(trace.truncated);
        let event = trace
            .search_choices()
            .find_map(|row| row.redirect.map(|event| (row.node, row.lane, event)))
            .expect("an updated share must change a consumed turn");
        let (_, lane, change) = event;
        assert_ne!(lane, change.previous_lane);
        assert!(change.attempt > change.updated_after);
        assert_eq!((change.updated_after, change.attempt), (16, 17));
        assert_eq!((lane, change.previous_lane), (0, 1));
        assert_eq!((change.before, change.after), ((1, 2), (3, 4)));
        assert_ne!(
            u128::from(change.before.0) * change.after.1,
            u128::from(change.after.0) * change.before.1
        );
        assert_eq!(*baseline.get_or_insert(event), event);
    }
}

#[test]
fn truncated_trace_still_reports_search_outcomes() {
    let (telemetry, detail, _) = completed_with_detail(sibling_config(1));
    let trace = detail.unwrap();
    assert!(trace.truncated);
    let rows: Vec<solverforge::SearchChoiceOutcome> = trace.search_choices().collect();
    assert!(rows
        .iter()
        .any(|row| row.commits > 0 && row.work.scores > 1));
    let siblings: Vec<_> = rows
        .iter()
        .filter(|row| row.final_share.is_some())
        .collect();
    assert_eq!(siblings.len(), 2);
    assert_eq!(siblings[0].node, siblings[1].node);
    assert_ne!(siblings[0].commits, siblings[1].commits);
    assert_eq!((siblings[0].lane, siblings[1].lane), (0, 1));
    let selectors = &telemetry.selector_telemetry;
    assert_eq!(selectors.len(), 2, "{selectors:?}");
    assert_eq!(selectors[0].selector_label, selectors[1].selector_label);
    for row in &siblings {
        let selector = selectors
            .iter()
            .find(|s| s.selector_index == row.lane)
            .unwrap();
        assert_eq!(row.evaluated, selector.moves_evaluated);
        assert_eq!(row.commits, selector.moves_applied);
    }
    assert!(siblings.iter().all(|row| row.attempts > 0));
}

#[test]
fn repeated_search_starts_with_fresh_shares_after_a_learned_redirect() {
    const CONFIG: &str = r#"
random_seed = 7
search_policy = "adaptive"
[candidate_trace]
max_entries = 1
[[phases]]
type = "construction_heuristic"
construction_heuristic_type = "list_cheapest_insertion"
[[phases]]
type = "local_search"
[phases.termination]
step_count_limit = 20
[phases.acceptor]
type = "simulated_annealing"
level_temperatures = [1.0, 1000.0]
[phases.forager]
type = "first_accepted"
[phases.move_selector]
type = "union_move_selector"
[[phases.move_selector.selectors]]
type = "list_swap_move_selector"
[[phases.move_selector.selectors]]
type = "list_change_move_selector"
[[phases]]
type = "local_search"
[phases.termination]
step_count_limit = 1
[phases.acceptor]
type = "simulated_annealing"
level_temperatures = [1.0, 1000.0]
[phases.forager]
type = "first_accepted"
[phases.move_selector]
type = "union_move_selector"
[[phases.move_selector.selectors]]
type = "list_swap_move_selector"
[[phases.move_selector.selectors]]
type = "list_change_move_selector"
"#;
    let (_, detail, _) = completed_with_detail(CONFIG);
    let trace = detail.unwrap();
    let lanes = |search| {
        trace
            .search_choices()
            .filter(move |r| r.search == search && r.final_share.is_some())
    };
    assert!(lanes(0).any(|r| r.redirect.is_some()));
    assert!(lanes(0).any(|r| {
        let (weight, total) = r.final_share.unwrap();
        u128::from(weight) * 2 != total
    }));
    assert_eq!(lanes(1).count(), 2);
    assert_eq!(lanes(1).map(|r| r.commits).sum::<u64>(), 1);
    for row in lanes(1) {
        assert!(row.redirect.is_none());
        let (weight, total) = row.final_share.unwrap();
        assert_eq!(u128::from(weight) * 2, total);
    }
}

#[test]
fn manager_jobs_do_not_share_history() {
    static MANAGER: SolverManager<Plan> = SolverManager::new();
    let start = || {
        let mut plan = build_plan();
        plan.routes[0].visits.clear();
        plan.solver_toml = sibling_config(8192);
        MANAGER.solve(plan).unwrap()
    };
    let first = start();
    let second = start();
    let mut witnesses = Vec::new();
    for (job, mut events) in [first, second] {
        loop {
            match events.blocking_recv().unwrap() {
                SolverEvent::Completed { .. } => break,
                SolverEvent::Failed { error, .. } => panic!("{error}"),
                SolverEvent::Cancelled { .. } => panic!("cancelled"),
                _ => {}
            }
        }
        let trace = MANAGER
            .get_telemetry_detail(job)
            .unwrap()
            .candidate_trace
            .unwrap();
        MANAGER.delete(job).unwrap();
        assert!(!trace.truncated);
        let choices: Vec<_> = trace.search_choices().collect();
        assert!(choices
            .iter()
            .any(|r| r.final_share.is_some() && r.commits > 0));
        witnesses.push((choices, trace.pulls));
    }
    assert_eq!(witnesses[0], witnesses[1]);
}

#[test]
fn trace_toggle_preserves_chosen_moves_and_solution() {
    // Eight steps fit the complete applied-move prefix, including a learned redirect.
    let run = |mode: &str, trace: &str| {
        completed_with_detail(union_config(
            mode,
            r#""none""#,
            trace,
            8,
            r#"type = "simulated_annealing"
level_temperatures = [1.0, 1000.0]
[phases.forager]
type = "accepted_count"
limit = 4"#,
            "list_swap_move_selector",
        ))
    };
    let compare = |mode| {
        let (on, detail, best) = run(mode, "[candidate_trace]\nmax_entries = 4096");
        let (off, absent, replay) = run(mode, "");
        let trace = detail.unwrap();
        assert!(!trace.truncated);
        assert!(absent.is_none());
        assert_eq!(on.applied_move_trace.len(), 8);
        assert_eq!(on.applied_move_trace, off.applied_move_trace);
        let winners: Vec<_> = trace
            .pulls
            .iter()
            .filter(|pull| {
                pull.phase_type == "Local Search"
                    && pull
                        .dispositions
                        .contains(&solverforge::CandidateTraceDisposition::Applied)
            })
            .collect();
        assert_eq!(winners.len(), off.applied_move_trace.len());
        for (pull, step) in winners.iter().zip(&off.applied_move_trace) {
            assert_eq!(pull.step_index, step.step_index);
            assert_eq!(pull.candidate_index, step.selected_candidate_index);
        }
        assert_eq!(on.move_telemetry, off.move_telemetry);
        assert_eq!(on.score_calculations, off.score_calculations);
        assert_eq!(best.score, Some(solverforge::analyze(&best).score));
        assert_eq!(best.score, replay.score);
        assert_eq!(best.routes[0].visits, replay.routes[0].visits);
        let rows: Vec<_> = trace.search_choices().collect();
        assert!(rows.iter().any(|row| row.commits > 0));
        if mode == "adaptive" {
            let rows: Vec<_> = rows
                .iter()
                .filter(|row| row.final_share.is_some())
                .collect();
            assert_eq!(rows.len(), 2);
            for row in &rows {
                let applied = winners
                    .iter()
                    .filter(|pull| pull.selector_index == Some(row.lane))
                    .count();
                assert_eq!(row.commits, applied as u64);
            }
            assert_eq!(rows.iter().map(|row| row.commits).sum::<u64>(), 8);
            assert!(rows.iter().any(|row| row.redirect.is_some()), "{rows:?}");
        } else {
            assert!(rows
                .iter()
                .all(|row| row.final_share.is_none() && row.redirect.is_none()));
        }
        off.applied_move_trace
            .into_iter()
            .map(|step| {
                (
                    step.move_label,
                    step.selected_candidate_index,
                    step.score_after,
                )
            })
            .collect::<Vec<_>>()
    };
    assert_ne!(compare("adaptive"), compare("static"));
}
