#[path = "basic_macros/domain/mod.rs"]
mod domain;

use domain::*;

fn main() {
    let plan = Plan {
        tasks: vec![Task {
            id: "pinned".into(),
            pinned: true,
            worker_idx: Some(0),
        }],
        workers: Vec::new(),
        score: None,
    };
    const { assert!(<Plan as solverforge::__internal::PlanningSolution>::HAS_PINNED_ENTITIES) };
    assert!(solverforge::__internal::PlanningSolution::is_entity_pinned(&plan, 0, 0));
    assert_eq!(
        Plan::descriptor().entity_descriptors[0].pin_field,
        Some("pinned")
    );
}
