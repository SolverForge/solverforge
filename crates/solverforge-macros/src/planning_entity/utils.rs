pub(super) fn field_is_option_usize(ty: &syn::Type) -> bool {
    field_option_inner_type(ty)
        .and_then(|inner| {
            let syn::Type::Path(inner_path) = inner else {
                return None;
            };
            inner_path.path.segments.last()
        })
        .map(|segment| segment.ident == "usize")
        .unwrap_or(false)
}

pub(super) fn field_option_inner_type(ty: &syn::Type) -> Option<&syn::Type> {
    let syn::Type::Path(type_path) = ty else {
        return None;
    };
    let segment = type_path.path.segments.last()?;
    if segment.ident != "Option" {
        return None;
    }
    let syn::PathArguments::AngleBracketed(args) = &segment.arguments else {
        return None;
    };
    let Some(syn::GenericArgument::Type(inner)) = args.args.first() else {
        return None;
    };
    Some(inner)
}

/// Generate the typed first-fit limit only for owners that declare one.
pub(super) fn capacity_method(attr: &syn::Attribute) -> syn::Result<proc_macro2::TokenStream> {
    let Some(name) = crate::attr_parse::parse_attribute_string(attr, "first_fit_capacity") else {
        return Ok(proc_macro2::TokenStream::new());
    };
    let field = syn::parse_str::<syn::Ident>(&name).map_err(|_| {
        syn::Error::new_spanned(attr, "first_fit_capacity must name an owner field")
    })?;
    Ok(quote::quote! {
        #[inline]
        fn first_fit_capacity(&self) -> ::core::option::Option<usize> {
            Some(usize::try_from(self.#field).expect("first_fit_capacity must fit usize"))
        }
    })
}
