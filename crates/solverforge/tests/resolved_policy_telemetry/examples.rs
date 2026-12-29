use solverforge::{analyze, HardSoftScore, SearchPolicy, SolverConfig};

#[path = "../../../../examples/scalar-graph-coloring/src/domain/mod.rs"]
mod coloring;
#[path = "../../../../examples/minimal-shift-scheduling/src/domain/mod.rs"]
mod scheduling;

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
