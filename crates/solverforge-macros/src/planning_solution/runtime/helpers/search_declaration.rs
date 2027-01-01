struct ListSearchDeclarationInput<'a> {
    solution_name: &'a Ident,
    cross_enum_ident: &'a Ident,
    intra_enum_ident: &'a Ident,
    scalar_setup: &'a TokenStream,
    list_runtime_setup: &'a [TokenStream],
    scalar_groups_expr: &'a TokenStream,
    conflict_repair_expr: &'a TokenStream,
    search_fn: Option<&'a syn::Path>,
}

fn generate_list_search_declaration_fn(input: ListSearchDeclarationInput<'_>) -> TokenStream {
    let ListSearchDeclarationInput {
        solution_name,
        cross_enum_ident,
        intra_enum_ident,
        scalar_setup,
        list_runtime_setup,
        scalar_groups_expr,
        conflict_repair_expr,
        search_fn,
    } = input;

    let search = search_expression(search_fn);
    quote! {
        fn __solverforge_search_declaration(
            config: &::solverforge::__internal::SolverConfig,
            descriptor: ::solverforge::__internal::SolutionDescriptor,
        ) -> ::solverforge::__internal::RuntimeBuildResult<
            impl ::solverforge::__internal::Search<
                #solution_name,
                usize,
                #cross_enum_ident,
                #intra_enum_ident
            >
        > {
            #scalar_setup
            let mut __solverforge_variables = ::std::vec::Vec::new();
            #(#list_runtime_setup)*
            let __solverforge_descriptor_variable_order =
                |descriptor_index: usize, variable_name: &str| {
                    descriptor
                        .entity_descriptors
                        .get(descriptor_index)
                        .and_then(|entity| {
                            entity
                                .variable_descriptors
                                .iter()
                                .position(|descriptor_var| descriptor_var.name == variable_name)
                        })
                        .unwrap_or(::core::usize::MAX)
                };
            __solverforge_scalar_slots.sort_by_key(|slot| (
                slot.descriptor_index,
                __solverforge_descriptor_variable_order(slot.descriptor_index, slot.variable_name),
            ));
            let __solverforge_scalar_groups = #scalar_groups_expr;
            let __solverforge_has_lists = !__solverforge_variables.is_empty();
            __solverforge_variables.splice(..0, __solverforge_scalar_slots.into_iter()
                .map(::solverforge::__internal::VariableSlot::Scalar));
            if __solverforge_has_lists {
                __solverforge_variables.sort_by_key(|variable| {
                    match variable {
                        ::solverforge::__internal::VariableSlot::Scalar(ctx) => {
                            (
                                ctx.descriptor_index,
                                __solverforge_descriptor_variable_order(
                                    ctx.descriptor_index,
                                    ctx.variable_name,
                                ),
                            )
                        }
                        ::solverforge::__internal::VariableSlot::List(ctx) => {
                            (
                                ctx.descriptor_index,
                                __solverforge_descriptor_variable_order(
                                    ctx.descriptor_index,
                                    ctx.variable_name,
                                ),
                            )
                        }
                        ::solverforge::__internal::VariableSlot::DynamicScalar(_)
                        | ::solverforge::__internal::VariableSlot::DynamicList(_) => {
                            (::core::usize::MAX, ::core::usize::MAX)
                        }
                    }
                });
            }
            let model = ::solverforge::__internal::RuntimeModel::<
                #solution_name,
                usize,
                #cross_enum_ident,
                #intra_enum_ident
            >::new(__solverforge_variables)
            .with_scalar_groups(__solverforge_scalar_groups)
            #conflict_repair_expr;
            let context = ::solverforge::__internal::SearchContext::new(
                descriptor,
                model,
                config.resolved_random_seed(),
            )?;
            ::core::result::Result::Ok(#search)
        }
    }
}

fn generate_scalar_search_declaration_fn(
    solution_name: &Ident,
    scalar_setup: &TokenStream,
    scalar_groups_expr: &TokenStream,
    conflict_repair_expr: &TokenStream,
    search_fn: Option<&syn::Path>,
) -> TokenStream {
    let search = search_expression(search_fn);
    quote! {
        fn __solverforge_search_declaration(
            config: &::solverforge::__internal::SolverConfig,
            descriptor: ::solverforge::__internal::SolutionDescriptor,
        ) -> ::solverforge::__internal::RuntimeBuildResult<
            impl ::solverforge::__internal::Search<
                #solution_name,
                usize,
                ::solverforge::__internal::DefaultCrossEntityDistanceMeter,
                ::solverforge::__internal::DefaultCrossEntityDistanceMeter
            >
        > {
            #scalar_setup
            let __solverforge_scalar_groups = #scalar_groups_expr;
            let __solverforge_variables = __solverforge_scalar_slots.into_iter()
                .map(::solverforge::__internal::VariableSlot::Scalar)
                .collect::<::std::vec::Vec<_>>();
            let model = ::solverforge::__internal::RuntimeModel::<
                #solution_name,
                usize,
                ::solverforge::__internal::DefaultCrossEntityDistanceMeter,
                ::solverforge::__internal::DefaultCrossEntityDistanceMeter
            >::new(__solverforge_variables)
            .with_scalar_groups(__solverforge_scalar_groups)
            #conflict_repair_expr;
            let context = ::solverforge::__internal::SearchContext::new(
                descriptor,
                model,
                config.resolved_random_seed(),
            )?;
            ::core::result::Result::Ok(#search)
        }
    }
}

fn search_expression(search_fn: Option<&syn::Path>) -> TokenStream {
    match search_fn {
        Some(path) => quote! { #path(context) },
        None => quote! { context.defaults() },
    }
}
