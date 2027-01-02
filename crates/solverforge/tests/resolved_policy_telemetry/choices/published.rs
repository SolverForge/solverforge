use solverforge::CandidateTraceCoordinate::Unsigned;
use solverforge::CandidateTraceDisposition::{Applied, DiscardedSpeculative, Evaluated, Selected};
use solverforge::CandidateTraceIdentity::{Composite, Operation};
use solverforge::{
    CandidatePullTelemetry, CandidateTraceTelemetry, SolverEvent, SolverManager, SolverTelemetry,
};

#[path = "domain/mod.rs"]
mod domain;
use domain::{Roster, Shift, Worker};

fn solve(
    policy: &str,
    threads: &str,
    trace_config: &str,
) -> (SolverTelemetry, Option<CandidateTraceTelemetry>, Roster) {
    static MANAGER: SolverManager<Roster> = SolverManager::new();
    let roster = Roster {
        workers: (0..3).map(|id| Worker { id }).collect(),
        shifts: (0..42)
            .map(|id| Shift {
                id,
                worker: Some(usize::from(id >= 40)),
            })
            .collect(),
        score: None,
        solver_toml: format!(
            r#"
random_seed = 7
move_thread_count = {threads}
search_policy = "{policy}"
{trace_config}
[[phases]]
type = "local_search"
[phases.termination]
step_count_limit = 7
[phases.acceptor]
type = "hill_climbing"
[phases.forager]
type = "first_accepted"
[phases.move_selector]
type = "union_move_selector"
selection_order = "stratified_random"
weighting = "fixed"
weights = [2, 1]
[[phases.move_selector.selectors]]
type = "conflict_repair_move_selector"
selection_order = "original"
constraints = ["advance"]
[[phases.move_selector.selectors]]
type = "conflict_repair_move_selector"
selection_order = "original"
constraints = ["alternative"]
"#
        ),
    };
    let (job, mut events) = MANAGER.solve(roster).unwrap();
    let (best, telemetry) = loop {
        match events.blocking_recv().unwrap() {
            SolverEvent::Completed { solution, metadata } => break (solution, metadata.telemetry),
            SolverEvent::Failed { error, .. } => panic!("{error}"),
            SolverEvent::Cancelled { .. } => panic!("cancelled"),
            _ => {}
        }
    };
    let trace = MANAGER.get_telemetry_detail(job).unwrap().candidate_trace;
    MANAGER.delete(job).unwrap();
    assert_eq!(best.score, Some(solverforge::analyze(&best).score));
    (telemetry, trace, best)
}

fn run(policy: &str, threads: &str) -> (CandidateTraceTelemetry, SolverTelemetry, Roster) {
    let (on, detail, traced) = solve(policy, threads, "[candidate_trace]\nmax_entries = 64");
    let (off, absent, best) = solve(policy, threads, "");
    assert!(absent.is_none());
    let trace = detail.unwrap();
    assert!(!trace.truncated);
    assert_eq!(on.applied_move_trace, off.applied_move_trace);
    assert_eq!(off.applied_move_trace.len(), 7);
    assert_eq!(traced.score, best.score);
    assert!(traced
        .shifts
        .iter()
        .map(|s| (s.id, s.worker))
        .eq(best.shifts.iter().map(|s| (s.id, s.worker))));
    let mut winners = trace
        .pulls
        .iter()
        .filter(|p| p.dispositions.contains(&Applied));
    for step in &off.applied_move_trace {
        let pull = winners.next().unwrap();
        assert_eq!(pull.step_index, step.step_index);
        assert_eq!(pull.candidate_index, step.selected_candidate_index);
    }
    assert!(winners.next().is_none());
    // Check the traced redirect against decisions and assignments from the untraced job.
    (trace, off, best)
}

fn consumed(trace: &CandidateTraceTelemetry) -> Vec<&CandidatePullTelemetry> {
    // Speculative pulls have global ordinals but do not consume a scheduler turn.
    trace
        .pulls
        .iter()
        .filter(|p| !p.dispositions.contains(&DiscardedSpeculative))
        .inspect(|p| assert!(p.dispositions.contains(&Evaluated)))
        .collect()
}

#[test]
fn native_redirect_changes_the_evaluated_winner_and_returned_assignment() {
    for threads in [r#""none""#, "{ count = 2 }"] {
        let (live, adaptive_off, learned) = run("adaptive", threads);
        let (control, static_off, fixed) = run("static", threads);
        let root = |r: &solverforge::SearchChoiceOutcome| r.search == 0 && r.node == 2;
        let edge = live
            .search_choices()
            .filter(root)
            .find(|r| r.redirect.is_some())
            .unwrap();
        let event = edge.redirect.unwrap();
        assert_eq!((event.updated_after, event.attempt), (18, 20));
        assert_eq!((edge.lane, event.previous_lane), (0, 1));
        assert_eq!(event.before, (2, 3));
        assert_eq!(edge.final_share, Some(event.after));
        assert!(u128::from(event.after.0) * 4 > event.after.1 * 3);
        assert!(control
            .search_choices()
            .filter(root)
            .all(|r| r.redirect.is_none() && r.final_share.is_none()));

        let actual = consumed(&live);
        let baseline = consumed(&control);
        let at = event.attempt as usize - 1;
        assert_eq!((actual.len(), baseline.len()), (at + 1, at + 1));
        for (a, b) in actual[..at].iter().zip(&baseline) {
            assert_eq!(a.step_index, b.step_index);
            assert_eq!(a.selector_index, b.selector_index);
            assert_eq!(a.identity, b.identity);
            assert_eq!(a.dispositions, b.dispositions);
        }
        for (trace, pulls, lane, row, value, off, best) in [
            (&live, actual, edge.lane, 6, 1, adaptive_off, learned),
            (
                &control,
                baseline,
                event.previous_lane,
                7,
                2,
                static_off,
                fixed,
            ),
        ] {
            let winner = pulls[at];
            assert_eq!(winner.step_index, 6);
            assert_eq!(winner.selector_index, Some(lane));
            assert_eq!(winner.dispositions, [Evaluated, Selected, Applied]);
            let Some(Composite(repair)) = &winner.identity else {
                panic!("expected a provider repair")
            };
            let [Operation(change)] = repair.children.as_slice() else {
                panic!("expected one scalar edit")
            };
            assert_eq!(change.components, [Unsigned(row), Unsigned(value)]);
            let mut expected = [Some(0); 42];
            expected[..6].fill(Some(1));
            expected[40..].fill(Some(1));
            expected[row as usize] = Some(value as usize);
            assert_eq!(
                best.shifts.iter().map(|s| s.worker).collect::<Vec<_>>(),
                expected
            );

            let rows: Vec<_> = trace.search_choices().filter(root).collect();
            assert_eq!(rows.len(), 2);
            for choice in rows {
                let mut evaluated = 0;
                let mut applied = 0;
                for pull in pulls
                    .iter()
                    .filter(|p| p.selector_index == Some(choice.lane))
                {
                    evaluated += 1;
                    applied += u64::from(pull.dispositions.contains(&Applied));
                }
                assert_eq!(choice.attempts, evaluated);
                assert_eq!(choice.evaluated, evaluated);
                assert_eq!(choice.commits, applied);
                assert_eq!(choice.new_bests, applied);
                let selector = off
                    .selector_telemetry
                    .iter()
                    .find(|s| s.selector_index == choice.lane)
                    .unwrap();
                assert_eq!(selector.moves_evaluated, evaluated);
                assert_eq!(selector.moves_applied, applied);
            }
        }
    }
}
