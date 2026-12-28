//! Exercise the documented command, including the embedded solver configuration.

#[test]
fn tour_reports_the_requested_policy_and_a_shortest_round_trip() {
    let run = std::process::Command::new(env!("CARGO_BIN_EXE_list-tsp"))
        .output()
        .expect("run list-tsp");
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    let output = String::from_utf8(run.stdout).unwrap();
    for expected in [
        "search_policy = adaptive",
        "search_policy_reason = solver_request",
        "acceptor = configured:LateAcceptance",
        "forager = default:",
        "selection_order = stratified_random",
        "weighting = equal",
        "score: 0hard/-24soft",
    ] {
        assert!(output.contains(expected), "missing {expected} in {output}");
    }
    // The two directions of the same tour attain the grid's bounding-box lower bound.
    assert!(
        output
            .lines()
            .any(|line| matches!(line, "route 0 -> [2, 4, 1, 3]" | "route 0 -> [3, 1, 4, 2]")),
        "{output}"
    );
}
