//! Derive macro for `d7rpc::RpcTransferFormat`. Use through `d7rpc`.

#![deny(unused_must_use, unsafe_code)]
#![deny(
    clippy::arithmetic_side_effects,
    clippy::cast_sign_loss,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::string_slice
)]

use quote::ToTokens;
use syn::spanned::Spanned;

extern crate proc_macro;

/// Generated code for the fields of a struct or an enum variant
struct FieldsCode {
    /// Destructuring pattern that binds each field to `__field_{i}`, to follow the type path
    pattern: proc_macro2::TokenStream,
    /// Packs the bound fields in declaration order, restoring the value on failure
    pack: proc_macro2::TokenStream,
    /// Constructor body, unpacking the fields in declaration order, to follow the type path
    unpack: proc_macro2::TokenStream,
}

/// `path` constructs the value (`Self` or `Self::Variant`).
/// `index` is the enum variant index, packed before the fields.
fn fields_code(
    fields: &syn::Fields, path: proc_macro2::TokenStream, index: Option<u32>,
) -> FieldsCode {
    let bindings: Vec<syn::Ident> = (0..fields.len())
        .map(|i| quote::format_ident!("__field_{}", i))
        .collect();
    let types: Vec<&syn::Type> = fields.iter().map(|f| &f.ty).collect();

    // Struct expressions evaluate fields in the written order, so this matches `pack`
    let unpack_fields: Vec<proc_macro2::TokenStream> = types
        .iter()
        .map(|ty| {
            quote::quote! {
                <#ty as ::d7rpc::RpcTransferFormat<__A>>::unpack(data, auxiliary, config)?
            }
        })
        .collect();

    // The pattern doubles as the constructor from the bindings
    let (pattern, unpack) = match fields {
        syn::Fields::Named(named) => {
            let names: Vec<&syn::Ident> = named
                .named
                .iter()
                .filter_map(|f| f.ident.as_ref())
                .collect();
            (
                quote::quote! { { #(#names: #bindings),* } },
                quote::quote! { { #(#names: #unpack_fields),* } },
            )
        },
        syn::Fields::Unnamed(_) => (
            quote::quote! { ( #(#bindings),* ) },
            quote::quote! { ( #(#unpack_fields),* ) },
        ),
        syn::Fields::Unit => (quote::quote! {}, quote::quote! {}),
    };

    // On failure at a field, the fields before it are restored from the sinks
    // (see `d7rpc::restore`), the failed field is given back in the error,
    // and the fields after it are still in their bindings.
    let skip_index = index.map(|_| {
        quote::quote! {
            let _ = <u32 as ::d7rpc::RpcTransferFormat<__A>>::unpack(d, x, c)?;
        }
    });
    let pack_index = index.map(|index| {
        quote::quote! {
            if let Err(__err) = ::d7rpc::RpcTransferFormat::<__A>::pack(#index, data, auxiliary) {
                return Err(__err.map(|_| #path #pattern));
            }
        }
    });
    let pack_fields = (0..bindings.len()).map(|k| {
        let binding = &bindings[k];
        let prev = &bindings[..k];
        let prev_types = &types[..k];
        quote::quote! {
            if let Err(__err) = ::d7rpc::RpcTransferFormat::<__A>::pack(#binding, data, auxiliary) {
                let (#(#prev,)*) = ::d7rpc::restore::restore(__start, data, auxiliary, |d, x, c| {
                    #skip_index
                    Ok((#(<#prev_types as ::d7rpc::RpcTransferFormat<__A>>::unpack(d, x, c)?,)*))
                });
                return Err(__err.map(|#binding| #path #pattern));
            }
        }
    });
    let pack = quote::quote! {
        let __start = ::d7rpc::restore::Mark::new(data, auxiliary);
        #pack_index
        #(#pack_fields)*
    };

    FieldsCode {
        pattern,
        pack,
        unpack,
    }
}

/// Whether `tokens` contain `ident` or `Self`, also inside groups
fn mentions_ident(tokens: proc_macro2::TokenStream, ident: &syn::Ident) -> bool {
    tokens.into_iter().any(|tt| match tt {
        proc_macro2::TokenTree::Ident(i) => i == *ident || i == "Self",
        proc_macro2::TokenTree::Group(g) => mentions_ident(g.stream(), ident),
        _ => false,
    })
}

/// Derive `::d7rpc::RpcTransferFormat<__A>` for a struct or enum.
///
/// Wire format:
/// * Structs: fields in declaration order.
/// * Enums: variant index as `u32` (position in declaration order, not the discriminant),
///   then the fields of the variant in declaration order.
///
/// The impl is generic over the auxiliary item type `__A`, with a
/// `FieldType: RpcTransferFormat<__A>` bound for every field type.
/// So a type is usable with every auxiliary type that all its fields support:
/// plain data with any, a type containing `RawCapability` only with `RawCapability`.
/// Type parameters get no bounds of their own.
///
/// Field types mentioning the type itself (e.g. `Vec<Self>`) are not bounded,
/// as this impl covers them. Mutually recursive types are not supported:
/// proving their bounds overflows (E0275).
///
/// Packing moves the fields out, so this can't be derived for types implementing `Drop`.
/// On failure the value is rebuilt, unpacking the fields already packed back
/// from the sinks (see `d7rpc::restore`).
#[proc_macro_derive(RpcTransferFormat)]
pub fn derive_rpc_transfer_format(item: proc_macro::TokenStream) -> proc_macro::TokenStream {
    let input = syn::parse_macro_input!(item as syn::DeriveInput);

    // Generated method bodies, per shape of the type
    let (pack_body, unpack_body) = match &input.data {
        syn::Data::Struct(data) => {
            let FieldsCode {
                pattern,
                pack,
                unpack,
            } = fields_code(&data.fields, quote::quote! { Self }, None);
            (
                quote::quote! {
                    // Moving fields out: not possible for types implementing `Drop`
                    let Self #pattern = self;
                    #pack
                    Ok(())
                },
                quote::quote! { Ok(Self #unpack) },
            )
        },
        syn::Data::Enum(data) => {
            let mut pack_arms = Vec::new();
            let mut unpack_arms = Vec::new();
            for (i, variant) in data.variants.iter().enumerate() {
                let Ok(index) = u32::try_from(i) else {
                    return syn::Error::new(variant.span(), "Too many variants.")
                        .to_compile_error()
                        .into();
                };
                let name = &variant.ident;
                let FieldsCode {
                    pattern,
                    pack,
                    unpack,
                } = fields_code(&variant.fields, quote::quote! { Self::#name }, Some(index));
                pack_arms.push(quote::quote! {
                    Self::#name #pattern => {
                        #pack
                    },
                });
                unpack_arms.push(quote::quote! {
                    #index => Self::#name #unpack,
                });
            }
            if data.variants.is_empty() {
                (quote::quote! { match self {} }, quote::quote! {
                    let _index = <u32 as ::d7rpc::RpcTransferFormat<__A>>::unpack(data, auxiliary, config)?;
                    Err(::d7rpc::error::UnpackError::InvalidVariant)
                })
            } else {
                (
                    quote::quote! {
                        match self {
                            #(#pack_arms)*
                        }
                        Ok(())
                    },
                    quote::quote! {
                        let index = <u32 as ::d7rpc::RpcTransferFormat<__A>>::unpack(data, auxiliary, config)?;
                        Ok(match index {
                            #(#unpack_arms)*
                            _ => return Err(::d7rpc::error::UnpackError::InvalidVariant),
                        })
                    },
                )
            }
        },
        syn::Data::Union(data) => {
            return syn::Error::new(
                data.union_token.span(),
                "RpcTransferFormat cannot be derived for unions.",
            )
            .to_compile_error()
            .into();
        },
    };

    // Bound every field type, deduplicated
    let field_types: Vec<&syn::Type> = match &input.data {
        syn::Data::Struct(data) => data.fields.iter().map(|f| &f.ty).collect(),
        syn::Data::Enum(data) => data
            .variants
            .iter()
            .flat_map(|v| v.fields.iter().map(|f| &f.ty))
            .collect(),
        syn::Data::Union(_) => unreachable!("rejected above"),
    };
    let mut seen = std::collections::HashSet::new();
    let self_ident = &input.ident;
    let mut impl_generics_with_aux = input.generics.clone();
    impl_generics_with_aux.params.push(syn::parse_quote!(__A));
    let where_clause = impl_generics_with_aux.make_where_clause();
    for ty in field_types {
        // Recursive field types (e.g. `Vec<Self>`) are covered by this impl itself,
        // and bounding them would make proving the bound recurse forever
        let tokens = ty.to_token_stream();
        if mentions_ident(tokens.clone(), self_ident) {
            continue;
        }
        if seen.insert(tokens.to_string()) {
            where_clause
                .predicates
                .push(syn::parse_quote!(#ty: ::d7rpc::RpcTransferFormat<__A>));
        }
    }

    let ident = &input.ident;
    let (impl_generics, _, where_clause) = impl_generics_with_aux.split_for_impl();
    let (_, ty_generics, _) = input.generics.split_for_impl();

    quote::quote! {
        impl #impl_generics ::d7rpc::RpcTransferFormat<__A> for #ident #ty_generics #where_clause {
            // Unused for types without fields
            #[allow(unused_variables)]
            fn pack<D: ::d7rpc::io::PushData, X: ::d7rpc::io::PushAuxiliary<__A>>(
                self, data: &mut D, auxiliary: &mut X,
            ) -> ::core::result::Result<(), ::d7rpc::error::PackError<Self>> {
                #pack_body
            }

            #[allow(unused_variables)]
            fn unpack<D: ::d7rpc::io::PullData, X: ::d7rpc::io::PullAuxiliary<__A>>(
                data: &mut D, auxiliary: &mut X, config: &::d7rpc::UnpackConfig,
            ) -> ::core::result::Result<Self, ::d7rpc::error::UnpackError> {
                #unpack_body
            }
        }
    }
    .into()
}
