#[test]
fn alias_chains_borrow_the_terminal_name_and_report_cycles_in_order() {
    let mut aliases = BTreeMap::from([
        (String::from("A"), String::from("B")),
        (String::from("B"), String::from("Task")),
    ]);
    validate_aliases(&aliases).unwrap();
    let name = canonical_type_name(&aliases, "A");
    assert_eq!(name, "Task");
    assert_eq!(name.as_ptr(), aliases["B"].as_ptr());
    aliases.insert("Task".into(), "B".into());
    assert_eq!(
        validate_aliases(&aliases).unwrap_err().to_string(),
        "planning_model! alias cycle detected: A -> B -> Task -> B"
    );
}

#[test]
fn expansion_tracks_every_manifest_module_as_include_dependency() {
    let expanded = expand(quote! {
        root = "tests/ui/pass/scalar_multi_module/domain";

        mod plan;
        mod task;
        mod worker;

        pub use plan::Plan;
        pub use task::Task;
        pub use worker::Worker;
    })
    .expect("planning_model! should expand")
    .to_string();

    assert!(expanded.contains("include_str !"));
    assert!(expanded.contains("plan.rs"));
    assert!(expanded.contains("task.rs"));
    assert!(expanded.contains("worker.rs"));
}

#[test]
fn expansion_attaches_list_order_and_precedence_hooks_to_existing_slots() {
    let expanded = expand(quote! {
        root = "tests/ui/pass/list_hooks/domain";

        mod operation;
        mod route;
        mod plan;

        pub use operation::Operation;
        pub use route::Route;
        pub use plan::Plan;
    })
    .expect("planning_model! should expand")
    .to_string();

    assert!(expanded.contains("__solverforge_runtime_list_construction_element_order_routes"));
    assert!(expanded.contains("__solverforge_runtime_list_precedence_duration_routes"));
    assert!(expanded.contains("__solverforge_runtime_list_precedence_successors_routes"));
    assert!(expanded.contains("slot = slot . with_construction_element_order_key"));
    assert!(expanded.contains("slot = slot . with_precedence_hooks"));
    assert!(expanded.contains("route :: operation_construction_order"));
    assert!(expanded.contains("route :: operation_duration"));
    assert!(expanded.contains("route :: operation_successors"));
}
