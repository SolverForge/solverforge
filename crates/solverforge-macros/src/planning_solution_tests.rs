use crate::planning_solution::expand_derive;
use syn::parse_quote;

#[test]
fn golden_solution_expansion_emits_model_sources_and_descriptor() {
    let input = parse_quote! {
        #[solverforge_constraints_path = "crate::constraints::create_constraints"]
        struct Plan {
            #[problem_fact_collection]
            workers: Vec<Worker>,
            #[planning_entity_collection]
            tasks: Vec<Task>,
            #[planning_score]
            score: Option<HardSoftScore>,
        }
    };

    let expanded = expand_derive(input)
        .expect("solution expansion should succeed")
        .to_string();

    assert!(expanded.contains("impl :: solverforge :: __internal :: PlanningSolution for Plan"));
    assert!(expanded.contains(
        "pub fn workers () -> :: solverforge :: __internal :: SourceExtract < fn (& Self) -> & [Worker] , :: solverforge :: __internal :: ModelPlanningIds , >"
    ));
    assert!(expanded.contains(
        "pub fn tasks () -> :: solverforge :: __internal :: SourceExtract < fn (& Self) -> & [Task] , :: solverforge :: __internal :: ModelPlanningIds , >"
    ));
    assert!(expanded.contains(":: solverforge :: __internal :: model_source ("));
    assert!(expanded.contains("ChangeSource :: Static"));
    assert!(expanded.contains("ChangeSource :: Descriptor (0)"));
    assert!(expanded
        .contains("pub fn descriptor () -> :: solverforge :: __internal :: SolutionDescriptor"));
    assert!(expanded.contains("pub fn __solverforge_entity_tasks"));
    assert!(expanded.contains("pub fn __solverforge_collection_tasks"));
    assert!(expanded.contains("create_constraints"));
    assert!(expanded.contains("0usize + solution . tasks . len ()"));
    assert!(expanded.contains("__solverforge_scalar_countable_range_by_index"));
    assert!(expanded.contains("__solverforge_scalar_value_range_provider_by_index"));
    assert!(!expanded.contains("let descriptor = Self :: descriptor ()"));
    assert_eq!(
        expanded
            .matches("match config . constraint_provider ()")
            .count(),
        2
    );
    assert!(!expanded.contains("constraint_provider () . map"));
    assert!(expanded.contains("try_publish_solver_with_config_and_search"));
    assert!(!expanded.contains(". map (| _ | ())"));
    assert!(expanded.contains("pub trait PlanConstraintStreams"));
    assert!(expanded.contains(
        "impl < Sc : :: solverforge :: Score + 'static > PlanConstraintStreams < Sc > for :: solverforge :: stream :: ConstraintFactory < Plan , Sc >"
    ));
    assert!(expanded
        .contains("fn workers (self) -> :: solverforge :: __internal :: UniConstraintStream"));
    assert!(expanded.contains(":: solverforge :: stream :: ConstraintFactory :: for_each"));
}

#[test]
fn golden_solution_expansion_without_solver_toml_starts_from_defaults() {
    let input = parse_quote! {
        #[solverforge_constraints_path = "crate::constraints::create_constraints"]
        #[solverforge_config_path = "crate::config::for_solution"]
        struct Plan {
            #[planning_entity_collection]
            tasks: Vec<Task>,
            #[planning_score]
            score: Option<HardSoftScore>,
        }
    };

    let expanded = expand_derive(input)
        .expect("solution expansion should succeed")
        .to_string();

    assert!(expanded.contains("let base_config = :: solverforge :: SolverConfig :: default ()"));
    // Without `solver_toml` nothing reads a file from the working directory.
    assert!(!expanded.contains("load_solver_config"));
    assert!(!expanded.contains("solver.toml"));
    assert!(!expanded.contains("SolverConfig :: load"));
    assert!(
        expanded.contains("let config = crate :: config :: for_solution (& self , base_config)")
    );
    assert!(expanded.contains("try_run_solver_with_config_and_search"));
    assert!(expanded.contains(
        "(| _ : & Self | crate :: constraints :: create_constraints ()) as fn (& Self) -> _"
    ));
    // Without a `#[constraint_weights]` field nothing names the weighted solver.
    assert!(!expanded.contains("try_run_weighted_solver_with_config_and_search"));
    assert!(!expanded.contains("with_descriptor_weighted"));
}

#[test]
fn golden_solution_expansion_embeds_explicit_solver_toml_source() {
    let input = parse_quote! {
        #[solverforge_constraints_path = "crate::constraints::create_constraints"]
        #[solverforge_solver_toml_path = "fixtures/solver.toml"]
        struct Plan {
            #[planning_entity_collection]
            tasks: Vec<Task>,
            #[planning_score]
            score: Option<HardSoftScore>,
        }
    };

    let expanded = expand_derive(input)
        .expect("solution expansion should succeed")
        .to_string();

    assert!(expanded.contains("include_str ! (\"fixtures/solver.toml\")"));
    assert!(expanded.contains("RuntimeBuildError :: Configuration"));
    assert!(!expanded.contains("embedded solver.toml must be valid"));
    assert!(expanded.contains("try_run_solver_with_config_and_search"));
    assert!(!expanded.contains("load_solver_config ()"));
}

#[test]
fn golden_solution_expansion_binds_typed_custom_search_path() {
    let input = parse_quote! {
        #[solverforge_constraints_path = "crate::constraints::create_constraints"]
        #[solverforge_search_path = "crate::search::search"]
        struct Plan {
            #[planning_entity_collection]
            tasks: Vec<Task>,
            #[planning_score]
            score: Option<HardSoftScore>,
        }
    };

    let expanded = expand_derive(input)
        .expect("solution expansion should succeed")
        .to_string();

    assert!(expanded.contains("crate :: search :: search"));
    assert!(expanded.contains("SearchContext :: new"));
    assert!(expanded.contains("RuntimeBuildResult"));
    assert!(expanded.contains("__solverforge_search_declaration"));
    assert!(!expanded.contains("build_search"));
    assert!(!expanded.contains("Box < dyn"));
    assert!(!expanded.contains("dyn Phase"));
    assert!(!expanded.contains("custom_phase_class"));
}

#[test]
fn golden_solution_expansion_binds_conflict_repairs_path() {
    let input = parse_quote! {
        #[solverforge_constraints_path = "crate::constraints::create_constraints"]
        #[solverforge_conflict_repairs_path = "crate::repairs::define_repairs"]
        struct Plan {
            #[planning_entity_collection]
            tasks: Vec<Task>,
            #[planning_score]
            score: Option<HardSoftScore>,
        }
    };

    let expanded = expand_derive(input)
        .expect("solution expansion should succeed")
        .to_string();

    assert!(expanded.contains("crate :: repairs :: define_repairs"));
    assert!(expanded.contains("with_conflict_repairs"));
}

#[test]
fn golden_solution_expansion_binds_private_list_runtime_helpers() {
    let input = parse_quote! {
        #[solverforge_constraints_path = "crate::constraints::create_constraints"]
        struct Plan {
            #[planning_entity_collection]
            routes: Vec<Route>,
            #[planning_entity_collection]
            shifts: Vec<Shift>,
            #[problem_fact_collection]
            route_tasks: Vec<RouteTask>,
            #[problem_fact_collection]
            shift_tasks: Vec<ShiftTask>,
            #[planning_score]
            score: Option<HardSoftScore>,
        }
    };

    let expanded = expand_derive(input)
        .expect("solution expansion should succeed")
        .to_string();

    assert!(expanded.contains("fn __solverforge_list_insert_routes"));
    assert!(expanded.contains("fn __solverforge_list_insert_shifts"));
    assert!(expanded.contains("fn __solverforge_index_to_element_routes"));
    assert!(expanded.contains("fn __solverforge_index_to_element_shifts"));
    assert!(expanded.contains("fn __solverforge_element_source_key_routes"));
    assert!(expanded.contains("fn __solverforge_element_source_key_shifts"));
    assert!(expanded.contains("Self :: __solverforge_list_insert_routes"));
    assert!(expanded.contains("Self :: __solverforge_list_insert_shifts"));
    assert!(expanded.contains("Self :: __solverforge_index_to_element_routes"));
    assert!(expanded.contains("Self :: __solverforge_index_to_element_shifts"));
    assert!(expanded.contains("Self :: __solverforge_element_source_key_routes"));
    assert!(expanded.contains("Self :: __solverforge_element_source_key_shifts"));
    assert!(expanded.contains("Self :: __solverforge_total_list_entities"));
    assert!(expanded.contains("Self :: __solverforge_total_list_elements"));
}

#[test]
fn golden_solution_expansion_sorts_runtime_variables_by_descriptor_order() {
    let input = parse_quote! {
        #[solverforge_constraints_path = "crate::constraints::create_constraints"]
        struct Plan {
            #[problem_fact_collection]
            workers: Vec<Worker>,
            #[planning_entity_collection]
            routes: Vec<Route>,
            #[problem_fact_collection]
            visits: Vec<Visit>,
            #[planning_score]
            score: Option<HardSoftScore>,
        }
    };

    let expanded = expand_derive(input)
        .expect("solution expansion should succeed")
        .to_string();

    assert!(expanded.contains("__solverforge_variables . sort_by_key"));
    assert!(expanded.contains("__solverforge_descriptor_variable_order"));
    assert!(expanded.contains("descriptor . entity_descriptors"));
    assert!(expanded.contains("variable_descriptors"));
    assert!(expanded.contains("__solverforge_scalar_variable_count"));
    assert!(expanded.contains("variable . name == __solverforge_variable_name"));
    assert!(expanded.contains("variable . usize_getter . is_some ()"));
    assert!(expanded.contains("PlanningModelSupport"));
    assert!(expanded.contains("ctx . variable_name"));
    assert!(expanded.contains("__solverforge_search_declaration"));
    assert!(expanded.contains("SearchContext :: new"));
}

#[test]
fn solution_scalar_runtime_does_not_require_registered_hook_metadata() {
    let input = parse_quote! {
        #[solverforge_constraints_path = "crate::constraints::create_constraints"]
        struct Plan {
            #[problem_fact_collection]
            workers: Vec<Worker>,
            #[planning_entity_collection]
            tasks: Vec<Task>,
            #[planning_score]
            score: Option<HardSoftScore>,
        }
    };

    let expanded = expand_derive(input)
        .expect("solution expansion should succeed without prior entity macro expansion")
        .to_string();

    assert!(expanded.contains("__solverforge_scalar_variable_count"));
    assert!(expanded.contains("__solverforge_scalar_get_by_index"));
    assert!(expanded.contains("__solverforge_scalar_set_by_index"));
}

#[test]
fn solution_descriptor_delegates_scalar_hook_attachment_to_model_manifest() {
    let input = parse_quote! {
        #[solverforge_constraints_path = "crate::constraints::create_constraints"]
        struct Plan {
            #[problem_fact_collection]
            workers: Vec<Worker>,
            #[planning_entity_collection]
            tasks: Vec<Task>,
            #[planning_score]
            score: Option<HardSoftScore>,
        }
    };

    let expanded = expand_derive(input)
        .expect("solution expansion should succeed")
        .to_string();

    assert!(expanded.contains("PlanningModelSupport"));
    assert!(expanded.contains("attach_descriptor_hooks"));
    assert!(expanded.contains("validate_model"));
}

#[test]
fn constraint_weights_field_generates_accessor_and_validator() {
    let input = parse_quote! {
        #[solverforge_constraints_path = "crate::constraints::create_constraints"]
        struct Plan {
            #[planning_entity_collection]
            tasks: Vec<Task>,
            #[constraint_weights]
            weights: ConstraintWeights,
            #[planning_score]
            score: Option<HardSoftScore>,
        }
    };

    let expanded = expand_derive(input)
        .expect("solution expansion should succeed")
        .to_string();

    assert!(expanded.contains("const HAS_CONSTRAINT_WEIGHTS : bool = true ;"));
    assert!(expanded.contains(
        "fn constraint_weights (& self) -> :: core :: option :: Option < & :: solverforge :: ConstraintWeights > { :: core :: option :: Option :: Some (& self . weights) }"
    ));
    assert!(expanded.contains("pub fn validate_constraint_weights"));
    assert!(expanded.contains("try_run_weighted_solver_with_config_and_search"));
    assert!(expanded.contains("ScoreDirector :: with_descriptor_weighted"));
}

#[test]
fn solution_without_constraint_weights_keeps_default_accessor() {
    let input = parse_quote! {
        struct Plan {
            #[planning_entity_collection]
            tasks: Vec<Task>,
            #[planning_score]
            score: Option<HardSoftScore>,
        }
    };

    let expanded = expand_derive(input)
        .expect("solution expansion should succeed")
        .to_string();

    assert!(!expanded.contains("HAS_CONSTRAINT_WEIGHTS"));
    assert!(!expanded.contains("fn constraint_weights"));
}
