use solverforge::{analyze, HardSoftScore, SearchPolicy, SolverConfig};

#[path = "../../../../examples/scalar-graph-coloring/src/domain/mod.rs"]
mod coloring;
#[path = "../../../../examples/minimal-shift-scheduling/src/domain/mod.rs"]
mod scheduling;
#[path = "../../../../examples/list-tsp/src/domain/mod.rs"]
mod tour;

fn adaptive() -> SolverConfig {
    let config = SolverConfig::from_toml_str(
        r#"
search_policy = "adaptive"
random_seed = 7
move_thread_count = "none"
[termination]
step_count_limit = 40
"#,
    )
    .unwrap();
    let parsed = SolverConfig::from_toml_str(&config.canonical_toml()).unwrap();
    assert_eq!(parsed.search_policy, Some(SearchPolicy::Adaptive));
    parsed
}

#[test]
fn adaptive_scalar_graph_coloring() {
    use coloring::{Color, GraphColoring, Node};
    let graph = GraphColoring {
        colors: ["red", "blue", "green"]
            .into_iter()
            .enumerate()
            .map(|(id, name)| Color {
                id,
                name: name.into(),
            })
            .collect(),
        nodes: (0..3)
            .map(|id| Node {
                id,
                neighbors: (0..3).filter(|&other| other != id).collect(),
                color_idx: Some(0),
            })
            .collect(),
        score: None,
    };
    let best = graph.solve_with_config(adaptive()).unwrap();
    assert_eq!(best.score, Some(HardSoftScore::of(0, 0)));
    assert_eq!(best.score, Some(analyze(&best).score));
}

#[test]
fn adaptive_grouped_shift_assignments() {
    use scheduling::{Nurse, Schedule, Shift};
    let schedule = Schedule {
        nurses: (0..3)
            .map(|id| Nurse {
                id,
                name: format!("Nurse {id}"),
            })
            .collect(),
        shifts: (0..12)
            .map(|id| Shift {
                id,
                day: (id / 2) as i64,
                slot: id % 2,
                required: true,
                pinned: false,
                nurse_idx: None,
            })
            .collect(),
        score: None,
    };
    let best = schedule.solve_with_config(adaptive()).unwrap();
    assert_eq!(best.score, Some(analyze(&best).score));
    let (days, remainder) = best.shifts.as_chunks::<2>();
    assert!(remainder.is_empty());
    for day in days {
        assert_ne!(day[0].nurse_idx.unwrap(), day[1].nurse_idx.unwrap());
    }
}

#[test]
fn adaptive_tour_reports_preserved_settings() {
    use super::{attribute, find, SolverEvent, SolverManager};
    use tour::{Route, TourPlan, Visit};

    static MANAGER: SolverManager<TourPlan> = SolverManager::new();
    let text = include_str!("../../../../examples/list-tsp/solver.toml");
    let canonical = SolverConfig::from_toml_str(text).unwrap().canonical_toml();
    assert_eq!(
        SolverConfig::from_toml_str(&canonical)
            .unwrap()
            .canonical_toml(),
        canonical
    );
    let plan = TourPlan {
        visits: (1..=4).map(|id| Visit { id }).collect(),
        visit_values: (1..=4).collect(),
        routes: vec![Route {
            id: 0,
            visits: Vec::new(),
        }],
        score: None,
    };
    let (job, mut events) = MANAGER.solve(plan).unwrap();
    let (resolved, best) = loop {
        match events.blocking_recv().unwrap() {
            SolverEvent::Completed { metadata, solution } => {
                break (metadata.telemetry.resolved_phase_plan.unwrap(), solution);
            }
            SolverEvent::Failed { error, .. } => panic!("{error}"),
            SolverEvent::Cancelled { .. } => panic!("tour cancelled"),
            _ => {}
        }
    };
    MANAGER.delete(job).unwrap();
    assert_eq!(best.score, Some(analyze(&best).score));
    let search = find(
        &resolved,
        "solverforge.runtime.local_search.acceptor_forager",
    )
    .unwrap();
    assert_eq!(attribute(search, "search_policy"), "adaptive");
    assert_eq!(attribute(search, "search_policy_reason"), "solver_request");
    assert!(attribute(search, "acceptor").starts_with("configured:LateAcceptance("));
    assert!(attribute(search, "forager").starts_with("default:"));
    assert_eq!(attribute(search, "selection_order"), "stratified_random");
    assert_eq!(attribute(search, "weighting"), "equal");
}
