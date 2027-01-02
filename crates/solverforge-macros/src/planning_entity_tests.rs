use crate::planning_entity::expand_derive;
use syn::parse_quote;

#[test]
fn unassigned_impl_extends_only_the_impl_generics() {
    let input = parse_quote! {
        struct Task<T> where T: Copy {
            marker: T,
            #[planning_variable]
            worker: Option<usize>,
        }
    };
    let expanded = expand_derive(input).unwrap().to_string().replace(' ', "");
    assert!(expanded.contains("impl<T,__SolverForgeSolution>"));
    assert!(expanded.contains("UnassignedEntity<__SolverForgeSolution>forTask<T>whereT:Copy,"));
    assert!(expanded.contains("PlanningEntityforTask<T>whereT:Copy{"));
}

#[test]
fn golden_entity_expansion_includes_descriptor_and_planning_id() {
    let input = parse_quote! {
        struct Task {
            #[planning_id]
            id: String,
            #[planning_variable(allows_unassigned = true, value_range_provider = "workers")]
            worker_idx: Option<usize>,
            #[planning_list_variable(element_collection = "all_tasks")]
            chain: Vec<usize>,
        }
    };

    let expanded = expand_derive(input)
        .expect("entity expansion should succeed")
        .to_string();

    assert!(expanded.contains("impl :: solverforge :: __internal :: PlanningEntity for Task"));
    assert!(expanded.contains("impl :: solverforge :: __internal :: PlanningId for Task"));
    assert!(expanded.contains("with_allows_unassigned (true)"));
    assert!(expanded.contains("with_value_range (\"workers\")"));
    assert!(expanded.contains("with_id_field (stringify ! (id))"));
    assert!(expanded.contains("pub fn entity_descriptor"));
    assert!(expanded.contains("pub const __SOLVERFORGE_LIST_VARIABLE_COUNT : usize = 1"));
    assert!(expanded
        .contains("const __SOLVERFORGE_LIST_ELEMENT_COLLECTION : & 'static str = \"all_tasks\""));
    assert!(expanded.contains("pub (crate) fn __solverforge_get_worker_idx_scalar"));
    assert!(expanded.contains("pub (crate) fn __solverforge_set_worker_idx_scalar"));
    assert!(expanded.contains("const HAS_LIST_VARIABLE : bool = true"));
    assert!(expanded.contains("LIST_ELEMENT_SOURCE"));
    assert!(expanded.contains("fn __solverforge_list_metadata < Solution >"));
    assert!(expanded.contains("UnassignedEntity < __SolverForgeSolution > for Task"));
    assert!(expanded.contains("fn is_unassigned"));
}

#[test]
fn entity_descriptor_preserves_mixed_variable_declaration_order() {
    let input = parse_quote! {
        struct Route {
            #[planning_id]
            id: String,
            #[planning_list_variable(element_collection = "all_tasks")]
            chain: Vec<usize>,
            #[planning_variable(allows_unassigned = true, value_range_provider = "workers")]
            worker_idx: Option<usize>,
            #[planning_variable(allows_unassigned = true, value_range_provider = "workers")]
            backup_idx: Option<usize>,
        }
    };

    let expanded = expand_derive(input)
        .expect("entity expansion should succeed")
        .to_string();

    let chain_pos = expanded
        .find("VariableDescriptor :: list (\"chain\")")
        .expect("list variable descriptor should exist");
    let worker_pos = expanded
        .find("VariableDescriptor :: genuine (\"worker_idx\")")
        .expect("worker variable descriptor should exist");
    let backup_pos = expanded
        .find("VariableDescriptor :: genuine (\"backup_idx\")")
        .expect("backup variable descriptor should exist");

    assert!(chain_pos < worker_pos);
    assert!(worker_pos < backup_pos);

    assert!(expanded.contains("fn __solverforge_scalar_variable_count"));
    assert!(expanded.contains("fn __solverforge_scalar_get_by_index"));
    assert!(expanded.contains("fn __solverforge_scalar_set_by_index"));

    let name_helper_pos = expanded
        .find("fn __solverforge_scalar_variable_name_by_index")
        .expect("indexed scalar name helper should exist");
    let name_helper_end = expanded[name_helper_pos..]
        .find("fn __solverforge_scalar_allows_unassigned_by_index")
        .map(|offset| name_helper_pos + offset)
        .expect("next scalar helper should exist");
    let name_helper = &expanded[name_helper_pos..name_helper_end];
    let worker_name_pos = name_helper
        .find("\"worker_idx\"")
        .expect("worker scalar index arm should exist");
    let backup_name_pos = name_helper
        .find("\"backup_idx\"")
        .expect("backup scalar index arm should exist");
    assert!(worker_name_pos < backup_name_pos);
}

#[test]
fn list_metadata_forwards_element_owner_fn() {
    let input = parse_quote! {
        struct Route {
            #[planning_id]
            id: String,
            #[planning_list_variable(
                element_collection = "visits",
                element_owner_fn = "route_visit_owner"
            )]
            visits: Vec<usize>,
        }
    };

    let expanded = expand_derive(input)
        .expect("entity expansion should succeed")
        .to_string();

    assert!(expanded.contains("PlanningModelSupport"));
    assert!(expanded.contains("list_element_owner"));
    assert!(expanded.contains("\"Route\""));
    assert!(expanded.contains("\"visits\""));
    assert!(expanded.contains("__solverforge_list_element_owner :: < Solution >"));
}

#[test]
fn list_metadata_declares_shared_savings_feasibility_only_for_the_cvrp_profile() {
    let expand = |input| {
        expand_derive(input)
            .expect("entity expansion should succeed")
            .to_string()
            .replace(' ', "")
    };
    let cvrp = expand(parse_quote! {
        struct Route {
            #[planning_id]
            id: String,
            #[planning_list_variable(element_collection = "visits", domain = "cvrp")]
            visits: Vec<usize>,
        }
    });
    let custom = expand(parse_quote! {
        struct Route {
            #[planning_id]
            id: String,
            #[planning_list_variable(
                element_collection = "visits",
                savings_hooks = "crate::hooks",
                savings_metric_class_fn = "crate::hooks::metric_class"
            )]
            visits: Vec<usize>,
        }
    });

    assert!(cvrp.contains(".with_savings_feasible_shared_by_metric_class(true)"));
    assert!(custom.contains(".with_savings_feasible_shared_by_metric_class(false)"));
    let declared = expand(parse_quote! {
        struct Route {
            #[planning_id]
            id: String,
            #[planning_list_variable(
                element_collection = "visits",
                savings_hooks = "crate::hooks",
                savings_metric_class_fn = "crate::hooks::metric_class",
                savings_feasible_shared_by_metric_class = true
            )]
            visits: Vec<usize>,
        }
    });
    assert!(declared.contains(".with_savings_feasible_shared_by_metric_class(true)"));
    let contradicts_profile = expand_derive(parse_quote! {
        struct Route {
            #[planning_id]
            id: String,
            #[planning_list_variable(
                element_collection = "visits",
                domain = "cvrp",
                savings_feasible_shared_by_metric_class = false
            )]
            visits: Vec<usize>,
        }
    });
    assert!(contradicts_profile.is_err());
}

#[test]
fn list_metadata_takes_the_savings_neighbour_hook_from_the_profile_or_the_attribute() {
    let expand = |input| {
        expand_derive(input)
            .expect("entity expansion should succeed")
            .to_string()
            .replace(' ', "")
    };
    let cvrp = expand(parse_quote! {
        struct Route {
            #[planning_id]
            id: String,
            #[planning_list_variable(element_collection = "visits", domain = "cvrp")]
            visits: Vec<usize>,
        }
    });
    let custom = expand(parse_quote! {
        struct Route {
            #[planning_id]
            id: String,
            #[planning_list_variable(
                element_collection = "visits",
                savings_hooks = "crate::hooks",
                savings_neighbors_fn = "crate::hooks::neighbors"
            )]
            visits: Vec<usize>,
        }
    });
    let absent = expand(parse_quote! {
        struct Route {
            #[planning_id]
            id: String,
            #[planning_list_variable(element_collection = "visits", savings_hooks = "crate::hooks")]
            visits: Vec<usize>,
        }
    });

    assert!(cvrp.contains(
        ".with_savings_neighbors_fn(::core::option::Option::Some(::solverforge::cvrp::savings_neighbors))"
    ));
    assert!(custom.contains(
        ".with_savings_neighbors_fn(::core::option::Option::Some(crate::hooks::neighbors))"
    ));
    assert!(absent.contains(".with_savings_neighbors_fn(::core::option::Option::None)"));
}
