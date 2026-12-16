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

/// Types of the function arguments, without their names.
/// Service methods are free functions, so `self` arguments are rejected.
fn fn_arg_types(
    inputs: &syn::punctuated::Punctuated<syn::FnArg, syn::token::Comma>,
) -> syn::Result<Vec<&syn::Type>> {
    inputs
        .iter()
        .map(|arg| match arg {
            syn::FnArg::Typed(pat_type) => Ok(&*pat_type.ty),
            syn::FnArg::Receiver(receiver) => Err(syn::Error::new(
                receiver.span(),
                "Service methods cannot take `self`.",
            )),
        })
        .collect()
}

/// Names of the function arguments.
/// Only plain identifier patterns are accepted (`name: T`, also `mut name: T`),
/// as the client needs a name to refer to each argument.
fn fn_arg_names(
    inputs: &syn::punctuated::Punctuated<syn::FnArg, syn::token::Comma>,
) -> syn::Result<Vec<syn::Ident>> {
    inputs
        .iter()
        .map(|arg| match arg {
            syn::FnArg::Typed(pat_type) => match &*pat_type.pat {
                syn::Pat::Ident(pat_ident) => Ok(pat_ident.ident.clone()),
                other => Err(syn::Error::new(
                    other.span(),
                    "Service method arguments must be plain identifiers.",
                )),
            },
            syn::FnArg::Receiver(receiver) => Err(syn::Error::new(
                receiver.span(),
                "Service methods cannot take `self`.",
            )),
        })
        .collect()
}

/// How an argument is transferred.
/// Borrowed arguments (`&T`) are sent as `T::Owned` (e.g. `&str` as `String`),
/// as unpacking produces owned values. The server borrows them back for the call.
struct WireArg<'t> {
    /// Type that is packed and unpacked
    wire_type: proc_macro2::TokenStream,
    /// Argument type, borrowed if `Some`
    borrowed: Option<&'t syn::Type>,
}

fn wire_arg(ty: &syn::Type) -> syn::Result<WireArg<'_>> {
    match ty {
        syn::Type::Reference(r) => {
            if r.mutability.is_some() {
                return Err(syn::Error::new(
                    r.span(),
                    "Service method arguments cannot be mutable references.",
                ));
            }
            let elem = &*r.elem;
            Ok(WireArg {
                wire_type: quote::quote! { <#elem as ::alloc::borrow::ToOwned>::Owned },
                borrowed: Some(elem),
            })
        },
        other => Ok(WireArg {
            wire_type: other.to_token_stream(),
            borrowed: None,
        }),
    }
}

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

#[proc_macro_attribute]
pub fn service(
    attr: proc_macro::TokenStream, item: proc_macro::TokenStream,
) -> proc_macro::TokenStream {
    if !attr.is_empty() {
        return syn::Error::new(
            proc_macro2::Span::call_site(),
            "The attribute does not take any arguments.",
        )
        .to_compile_error()
        .into();
    }

    let input_trait = syn::parse_macro_input!(item as syn::ItemTrait);

    let ident = input_trait.ident;
    let server_builder_ident = syn::Ident::new(&format!("{ident}ServerBuilder"), ident.span());
    let server_ident = syn::Ident::new(&format!("{ident}Server"), ident.span());
    let client_ident = syn::Ident::new(&format!("{ident}Client"), ident.span());
    let lazy_client_ident = syn::Ident::new(&format!("{ident}LazyClient"), ident.span());

    let mut server_builder_fields: Vec<proc_macro2::TokenStream> = Vec::new();
    let mut method_index_arms: Vec<proc_macro2::TokenStream> = Vec::new();
    let mut server_items: Vec<proc_macro2::TokenStream> = Vec::new();
    let mut client_items: Vec<proc_macro2::TokenStream> = Vec::new();

    if !input_trait
        .items
        .iter()
        .any(|item| matches!(item, syn::TraitItem::Fn(_)))
    {
        return syn::Error::new(
            proc_macro2::Span::call_site(),
            "Services must define at least one endpoint",
        )
        .to_compile_error()
        .into();
    }

    for input_item in input_trait.items {
        match input_item {
            syn::TraitItem::Const(trait_item_const) => {
                server_items.push(trait_item_const.to_token_stream());
                client_items.push(trait_item_const.to_token_stream());
            },
            syn::TraitItem::Type(trait_item_type) => {
                server_items.push(trait_item_type.to_token_stream());
                client_items.push(trait_item_type.to_token_stream());
            },
            syn::TraitItem::Fn(trait_item_fn) => {
                if !trait_item_fn.sig.generics.params.is_empty() {
                    return syn::Error::new(
                        trait_item_fn.sig.generics.span(),
                        "Generics not supported here.",
                    )
                    .to_compile_error()
                    .into();
                }

                let ident = trait_item_fn.sig.ident;
                // Only types, as feature(named_fn_trait_parameters) is not stable yet
                let input_types = match fn_arg_types(&trait_item_fn.sig.inputs) {
                    Ok(types) => types,
                    Err(err) => return err.to_compile_error().into(),
                };
                let output = trait_item_fn.sig.output;

                server_builder_fields.push(quote::quote! {
                    pub #ident: ::alloc::boxed::Box<dyn Fn(#(#input_types),*) #output + 'a>,
                });

                let wire_args = match input_types
                    .iter()
                    .map(|t| wire_arg(t))
                    .collect::<syn::Result<Vec<_>>>()
                {
                    Ok(args) => args,
                    Err(err) => return err.to_compile_error().into(),
                };

                // Invoke method based on index, parsing args and such
                // Trailing comma, so that a single argument is a 1-tuple, not a parenthesized type
                let wire_types = wire_args.iter().map(|a| &a.wire_type);
                let args_type = quote::quote! { (#(#wire_types,)*) };
                // `syn::Index` prints as an unsuffixed literal, so `args.0` instead of `args.0usize`
                let pass_args = wire_args.iter().enumerate().map(|(i, a)| {
                    let index = syn::Index::from(i);
                    match a.borrowed {
                        Some(elem) => quote::quote! {
                            ::core::borrow::Borrow::<#elem>::borrow(&args.#index)
                        },
                        None => quote::quote! { args.#index },
                    }
                });
                let pass_args = quote::quote! { #(#pass_args),* };

                let i: u16 = method_index_arms
                    .len()
                    .try_into()
                    .expect("Too many methods");
                if i == u16::MAX {
                    panic!("Too many methods");
                }
                method_index_arms.push(quote::quote! {
                    #i => {
                        // Parse and convert args
                        let mut data_src: &[u8] = args_data;
                        let mut caps_src = caps.into_iter();
                        let config = ::d7rpc::UnpackConfig::default();
                        let Ok(args) = <#args_type as ::d7rpc::RpcTransferFormat<::libd7::capability::RawCapability>>::unpack(
                            &mut data_src, &mut caps_src, &config,
                        ) else {
                            ::libd7::log::warn!("Incorrect message received (failed to parse args)");
                            return;
                        };
                        // Invoke method
                        let output = (self.impls.#ident)(#pass_args);
                        // Convert return type
                        // Send return message if any
                        todo!("send msg");
                    },
                });

                // Client side method to call this
                let inputs = &trait_item_fn.sig.inputs;
                let input_names = match fn_arg_names(inputs) {
                    Ok(names) => names,
                    Err(err) => return err.to_compile_error().into(),
                };
                let to_wire =
                    input_names
                        .iter()
                        .zip(&wire_args)
                        .map(|(name, a)| match a.borrowed {
                            Some(_) => quote::quote! { ::alloc::borrow::ToOwned::to_owned(#name) },
                            None => quote::quote! { #name },
                        });
                let (output_type, prepare_get_output, get_output) = match output {
                    syn::ReturnType::Default => (
                        quote::quote! { () },
                        quote::quote! {},
                        quote::quote! { Ok(()) },
                    ),
                    syn::ReturnType::Type(_arrow, t) => (
                        quote::quote! { #t },
                        quote::quote! {
                            let output_rx = self._prepare_rx()
                                .map_err(|err| todo!("return original"))?;
                        },
                        quote::quote! {
                            let (data, caps, _badge) = output_rx.receive()?;
                            todo!();
                            <#args_type as ::d7rpc::RpcTransferFormat<RawCapability>>::unpack(args, data, caps)
                                .expect("TODO: Unable to unpack args")
                        },
                    ),
                };
                client_items.push(quote::quote! {
                    pub fn #ident(&self, #inputs) -> Result<#output_type, (::libd7::syscall::SyscallErrorCode, #args_type,)> {
                        use ::libd7::capability::{Capability, RawCapability};

                        #prepare_get_output

                        // Method index, then args
                        let mut data: ::alloc::vec::Vec<u8> = ::alloc::vec::Vec::new();
                        data.extend_from_slice(&#i.to_le_bytes());
                        let mut caps: ::alloc::vec::Vec<RawCapability> =
                            ::alloc::vec::Vec::new();
                        let args: #args_type = (#(#to_wire,)*);
                        <#args_type as ::d7rpc::RpcTransferFormat<RawCapability>>::pack(args, &mut data, &mut caps)
                            .expect("TODO: Unable to pack args");

                        self.tx.send(
                            &data,
                            caps.into_iter().map(::libd7::ipc::SendCap::Move),
                            true,
                        ).map_err(|err| {
                            todo!("Send error reconstruct");
                        });

                        // TODO: restore capabilities from SendError if needed
                        // TODO: read return value if needed
                        #get_output
                    }
                });
            },
            _ => todo!("error here"),
        }
    }

    let vis = input_trait.vis;

    let res = quote::quote! {
        #vis struct #server_builder_ident<'a> {
            #(#server_builder_fields)*
        }
        impl<'a> #server_builder_ident<'a> {
            pub fn start(self) -> #server_ident<'a> {
                let rx = ::libd7::syscall::ipc_make_mailbox().expect("Failed to create IPC channel");
                #server_ident {
                    rx,
                    impls: self
                }
            }
        }

        #vis struct #server_ident<'a> {
            rx: ::libd7::ipc::Receiver,
            impls: #server_builder_ident<'a>,
        }
        impl<'a> #server_ident<'a> {
            pub fn receiver(&self) -> &::libd7::ipc::Receiver {
                &self.rx
            }

            pub fn on_message(
                &self,
                data: ::alloc::vec::Vec<u8>,
                caps: ::alloc::vec::Vec<::libd7::capability::RawCapability>,
                badge: u64
            ) {
                // Parse method index (u16) from data
                let Some((&method_index_data, args_data)) = data.split_first_chunk() else {
                    ::libd7::log::warn!("Incorrect message received (no method index)");
                    return;
                };
                // Invoke the correct method, translating arguments
                let method_index = u16::from_le_bytes(method_index_data);
                match method_index {
                    #(#method_index_arms)*
                    u16::MAX => {
                        // Used for protocol internals.
                        todo!("Protocol internal call");
                    },
                    other => {
                        ::libd7::log::warn!("Incorrect message received (unknown method index)");
                        return;
                    }
                }
            }

            // TODO: This should get &mut self and a badge parameter iff any endpoints take it
            pub fn make_client(&self) -> ::libd7::ipc::Sender {
                self.rx.mint(0).expect("TODO")
            }

            #(#server_items)*
        }

        #vis struct #client_ident {
            tx: ::libd7::ipc::Sender,
            return_rx: ::libd7::ipc::Receiver,
        }

        impl #client_ident {
            pub fn connect(tx: ::libd7::ipc::Sender) -> ::libd7::syscall::SyscallResult<Self> {
                use ::libd7::capability::Capability;

                let return_rx = ::libd7::ipc::Receiver::new();
                tx.send(
                    &u16::MAX.to_be_bytes(),
                    [::libd7::ipc::SendCap::Move(return_rx.mint(0)?.into_raw())].into_iter(),
                    true
                ).map_err(|s| s.code)?;
                Ok(Self { tx, return_rx })
            }

            fn _prepare_rx(&self) -> Result<&::libd7::ipc::Receiver, !> {
                Ok(&self.return_rx)
            }

            #(#client_items)*
        }

        #[doc = "Lazy client doesn't hold return channel and opens a new one on demand"]
        #vis struct #lazy_client_ident {
            tx: ::libd7::ipc::Sender,
        }

        impl #lazy_client_ident {
            pub fn new(tx: ::libd7::ipc::Sender) -> Self {
                Self { tx }
            }

            #[doc = "Upgrade to non-lazy client"]
            pub fn updgrade(self) -> ::libd7::syscall::SyscallResult<#client_ident> {
                #client_ident::connect(self.tx)
            }

            fn _prepare_rx(&self) -> ::libd7::syscall::SyscallResult<&::libd7::ipc::Receiver> {
                use ::libd7::capability::Capability;

                let return_rx = ::libd7::ipc::Receiver::new();
                tx.send(
                    &u16::MAX.to_be_bytes(),
                    [::libd7::ipc::SendCap::Move(return_rx.mint(0)?.into_raw())].into_iter(),
                    true
                ).map_err(|s| s.code)?;
                return_rx
            }

            #(#client_items)*
        }
    };

    // eprintln!("{res}");

    res.into()
}
