//! `#[service]` attribute for RPC services over libd7 IPC.
//! Use through `libd7::ipc::service`. The generated code refers to libd7
//!
//! Method attributes, which only change the server side:
//! - `#[deferred]`: the method doesn't reply when its handler returns.
//!   The handler gets a `libd7::ipc::DeferredReply` as an extra last argument,
//!   and replies through it later. For the client, such a call is like any other.
//! - `#[with_badge]`: the handler gets the caller's badge as an extra first argument.
//!
//! Each client has a badge of its own, as replies are routed by badge.
//! A server's public sender (`make_public_client`) can be shared instead:
//! it can't be used for calls, only to get a client sender (`connect_public`).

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

/// Method attributes of the macro
#[derive(Default)]
struct MethodAttrs {
    deferred: bool,
    with_badge: bool,
}

fn method_attrs(attrs: &[syn::Attribute]) -> syn::Result<MethodAttrs> {
    let mut result = MethodAttrs::default();
    for attr in attrs {
        let flag = if attr.path().is_ident("deferred") {
            &mut result.deferred
        } else if attr.path().is_ident("with_badge") {
            &mut result.with_badge
        } else {
            // E.g. doc comments
            continue;
        };
        if !matches!(attr.meta, syn::Meta::Path(_)) {
            return Err(syn::Error::new(
                attr.span(),
                "The attribute does not take any arguments.",
            ));
        }
        if *flag {
            return Err(syn::Error::new(attr.span(), "Duplicate attribute."));
        }
        *flag = true;
    }
    Ok(result)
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
    // For log messages
    let service_name = ident.to_string();
    let server_builder_ident = syn::Ident::new(&format!("{ident}ServerBuilder"), ident.span());
    let server_state_ident = syn::Ident::new(&format!("{ident}ServerState"), ident.span());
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

                let MethodAttrs {
                    deferred,
                    with_badge,
                } = match method_attrs(&trait_item_fn.attrs) {
                    Ok(attrs) => attrs,
                    Err(err) => return err.to_compile_error().into(),
                };
                let badge_type = with_badge.then(|| quote::quote! { u64, });
                let ident = trait_item_fn.sig.ident;
                // Only types, as feature(named_fn_trait_parameters) is not stable yet
                let input_types = match fn_arg_types(&trait_item_fn.sig.inputs) {
                    Ok(types) => types,
                    Err(err) => return err.to_compile_error().into(),
                };
                let output = trait_item_fn.sig.output;

                // Deferred handlers get the reply as the last argument, and return nothing
                let deferred_output_type = match (&output, deferred) {
                    (_, false) => None,
                    (syn::ReturnType::Type(_, t), true) => Some(t.clone()),
                    (syn::ReturnType::Default, true) => {
                        return syn::Error::new(
                            ident.span(),
                            "`#[deferred]` methods must return a value: without one, there is no reply to defer.",
                        )
                        .to_compile_error()
                        .into();
                    },
                };

                server_builder_fields.push(match &deferred_output_type {
                    None => quote::quote! {
                        pub #ident: ::alloc::boxed::Box<dyn Fn(#badge_type #(#input_types),*) #output + 'a>,
                    },
                    Some(t) => quote::quote! {
                        pub #ident: ::alloc::boxed::Box<dyn Fn(#badge_type #(#input_types,)* ::libd7::ipc::DeferredReply<#t>) + 'a>,
                    },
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
                let pass_args: Vec<proc_macro2::TokenStream> = with_badge
                    .then(|| quote::quote! { badge })
                    .into_iter()
                    .chain(pass_args)
                    .collect();

                let i: u16 = method_index_arms
                    .len()
                    .try_into()
                    .expect("Too many methods");
                if i == u16::MAX {
                    panic!("Too many methods");
                }

                let invoke = match &deferred_output_type {
                    None => {
                        let send_return = match &output {
                            syn::ReturnType::Default => quote::quote! {},
                            syn::ReturnType::Type(_, t) => quote::quote! {
                                // The handler has returned, so borrowing the clients is fine here
                                let clients = self.state.clients.borrow();
                                let Some(return_tx) = clients.get(&badge) else {
                                    ::libd7::log::warn!("No return channel registered");
                                    return;
                                };
                                let output: #t = output; // sanity typecheck
                                ::libd7::ipc::send_reply(return_tx, output);
                            },
                        };
                        quote::quote! {
                            let output = (self.impls.#ident)(#(#pass_args),*);
                            // Send return message if any
                            #send_return
                        }
                    },
                    Some(t) => quote::quote! {
                        // The reply holds its own copy of the return channel,
                        // and the borrow ends before the handler is called
                        let reply = {
                            let clients = self.state.clients.borrow();
                            let Some(return_tx) = clients.get(&badge) else {
                                ::libd7::log::warn!("No return channel registered");
                                return;
                            };
                            match ::libd7::ipc::DeferredReply::<#t>::new(return_tx, badge) {
                                Ok(reply) => reply,
                                Err(code) => {
                                    ::libd7::log::warn!("Failed to copy return channel: {:?}", code);
                                    return;
                                }
                            }
                        };
                        (self.impls.#ident)(#(#pass_args,)* reply);
                    },
                };

                method_index_arms.push(quote::quote! {
                    #i => {
                        // Parse and convert args
                        let mut data_src: &[u8] = args_data;
                        let mut caps_src = caps.into_iter();
                        let config = ::libd7::d7rpc::UnpackConfig::default();
                        let Ok(args) = <#args_type as ::libd7::d7rpc::RpcTransferFormat<::libd7::capability::RawCapability>>::unpack(
                            &mut data_src, &mut caps_src, &config,
                        ) else {
                            ::libd7::log::warn!("Incorrect message received (failed to parse args)");
                            return;
                        };
                        // Invoke method
                        #invoke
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

                // On failure, only the owned arguments are given back:
                // the caller still has the borrowed ones.
                let owned: Vec<usize> = (0..wire_args.len())
                    .filter(|&i| wire_args[i].borrowed.is_none())
                    .collect();
                let owned_types = owned.iter().map(|&i| input_types[i]);
                let owned_names = owned.iter().map(|&i| &input_names[i]);
                let owned_indices = owned.iter().map(|&i| syn::Index::from(i));
                let returned_type = quote::quote! { (#(#owned_types,)*) };
                let call_error = quote::quote! { ::libd7::ipc::CallError<#returned_type> };
                let borrowed_checks = wire_args
                    .iter()
                    .filter_map(|a| a.borrowed)
                    .map(|elem| {
                        quote::quote! { ::libd7::d7rpc::__private::assert_borrowed_argument::<#elem>(); }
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
                            // Nothing consumed yet, so the arguments can be given back as-is
                            let output_rx = match self._prepare_rx() {
                                Ok(rx) => rx,
                                // Unreachable for clients that can't fail here (error type `!`)
                                #[allow(unreachable_code)]
                                Err(code) => return Err(::libd7::ipc::CallError::NotSent {
                                    kind: ::libd7::ipc::NotSentKind::Prepare(code),
                                    returned: (#(#owned_names,)*),
                                }),
                            };
                        },
                        quote::quote! {
                            let (data, caps, _badge) = output_rx
                                .receive()
                                .map_err(|code| ::libd7::ipc::CallError::Reply(::libd7::ipc::ReplyError::Receive(code)))?;
                            let reply: #t = ::libd7::d7rpc::ipc_unpack(&data, caps)
                                .map_err(|err| ::libd7::ipc::CallError::Reply(::libd7::ipc::ReplyError::Unpack(err)))?;
                            Ok(reply)
                        },
                    ),
                };
                client_items.push(quote::quote! {
                    pub fn #ident(&self, #inputs) -> Result<#output_type, #call_error> {
                        use ::libd7::capability::RawCapability;

                        #(#borrowed_checks)*

                        #prepare_get_output

                        // Drops the borrowed arguments' owned copies
                        #[allow(unused_variables, clippy::unused_unit)]
                        let to_returned = |args: #args_type| -> #returned_type { (#(args.#owned_indices,)*) };

                        // Method id and args
                        let args: #args_type = (#(#to_wire,)*);
                        let (mut data, caps) = match ::libd7::d7rpc::ipc_pack::<_, RawCapability>((#i, args)) {
                            Ok((data, caps)) => (data, caps),
                            Err(err) => {
                                // The value is the (method id, args) pair
                                return Err(::libd7::ipc::CallError::NotSent {
                                    kind: ::libd7::ipc::NotSentKind::Pack(err.kind),
                                    returned: to_returned(err.value.1),
                                });
                            }
                        };

                        if let Err(err) = self.tx.send(
                            &data,
                            caps.into_iter().map(::libd7::ipc::SendCap::Move),
                            true,
                        ) {
                            // All capabilities were moved, so all are returned, in order:
                            // the arguments can be unpacked back from the message,
                            // after the method id (`u16`, 2 bytes)
                            let mut returned_caps = err.returned;
                            let args = ::libd7::d7rpc::restore::restore_value::<RawCapability, #args_type, _, _>(
                                ::libd7::d7rpc::restore::Mark { data: ::core::mem::size_of::<u16>(), auxiliary: 0 },
                                &mut data,
                                &mut returned_caps,
                            );
                            return Err(::libd7::ipc::CallError::NotSent {
                                kind: ::libd7::ipc::NotSentKind::Send(err.code),
                                returned: to_returned(args),
                            });
                        }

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
                #server_ident {
                    rx: ::libd7::ipc::Receiver::new(),
                    impls: self,
                    state: #server_state_ident {
                        clients: ::core::cell::RefCell::new(::libd7::collections::HashMap::new()),
                        next_client_id: ::core::cell::Cell::new(1), // Zero reserved for new connections
                    }
                }
            }
        }

        /// Shared through `Rc`, so mutated through `Cell`/`RefCell`.
        /// Borrows of `clients` must not be held while calling handlers,
        /// as they may call back into the server.
        #vis struct #server_state_ident {
            clients: ::core::cell::RefCell<::libd7::collections::HashMap<u64, ::libd7::ipc::Sender>>,
            next_client_id: ::core::cell::Cell<u64>,
        }

        #vis struct #server_ident<'a> {
            rx: ::libd7::ipc::Receiver,
            impls: #server_builder_ident<'a>,
            state: #server_state_ident,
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
                use ::libd7::{ipc::ProtocolInternalCall, capability::Capability};

                // Parse method index (u16) from data
                let Some((&method_index_data, args_data)) = data.split_first_chunk() else {
                    ::libd7::log::warn!("Incorrect message received (no method index)");
                    return;
                };
                // Invoke the correct method, translating arguments
                let method_index = u16::from_le_bytes(method_index_data);
                // The public sender is shared, so it has no return channel of its own
                if badge == ::libd7::ipc::PUBLIC_BADGE && method_index != u16::MAX {
                    ::libd7::log::warn!(
                        "{}: call {} on the public sender: connect first (connect_public)",
                        #service_name, method_index
                    );
                    return;
                }
                match method_index {
                    #(#method_index_arms)*
                    u16::MAX => {
                        // Used for protocol internals.
                        let Ok(call) = ::libd7::d7rpc::ipc_unpack::<ProtocolInternalCall, _>(
                            args_data,
                            caps
                        ) else {
                            ::libd7::log::warn!("Incorrect message received (protocol internal call)");
                            return;
                        };

                        let public = badge == ::libd7::ipc::PUBLIC_BADGE;
                        match call {
                            ProtocolInternalCall::RegisterReturn(_) if public => {
                                ::libd7::log::warn!("{}: RegisterReturn on the public sender: connect first", #service_name);
                            },
                            ProtocolInternalCall::RegisterReturn(return_tx) => {
                                // Borrow ends with this statement
                                let old = self.state.clients.borrow_mut().insert(badge, return_tx);
                                if old.is_some() {
                                    ::libd7::log::warn!("RegisterReturn called again");
                                }
                            },
                            ProtocolInternalCall::MintNewClient(reply_tx) => {
                                if !public {
                                    ::libd7::log::warn!("{}: MintNewClient on a client sender: only on the public one", #service_name);
                                    return;
                                }
                                ::libd7::ipc::send_reply(&reply_tx, self.make_client());
                            },
                        }
                    },
                    other => {
                        ::libd7::log::warn!("Incorrect message received (unknown method index)");
                        return;
                    }
                }
            }

            /// A new client sender, with a badge of its own.
            ///
            /// Replies are routed by badge, so the sender is minted without the
            /// DUPLICATE permission: copies would share the badge, and get each other's replies.
            pub fn make_client(&self) -> ::libd7::ipc::Sender {
                let id = self.state.next_client_id.get();
                self.state.next_client_id.set(id.strict_add(1));
                self.rx.mint(id, ::libd7::d7abi::MintPermissions::Transfer)
                    .expect("TODO: error handling?")
            }

            /// The public sender: unlike client senders, it can be shared.
            /// It can't be used for calls, only to connect with `connect_public`,
            /// which gives the caller a client sender of its own.
            /// Has the DUPLICATE permission, so that it can be handed out.
            pub fn make_public_client(&self) -> ::libd7::ipc::Sender {
                self.rx.mint(::libd7::ipc::PUBLIC_BADGE, ::libd7::d7abi::MintPermissions::All)
                    .expect("TODO: error handling?")
            }

            #(#server_items)*
        }

        #vis struct #client_ident {
            tx: ::libd7::ipc::Sender,
            return_rx: ::libd7::ipc::Receiver,
        }

        impl #client_ident {
            pub fn connect(tx: ::libd7::ipc::Sender) -> ::libd7::syscall::SyscallResult<Self> {
                use ::libd7::{capability::{Capability, RawCapability}, ipc::ProtocolInternalCall};

                let return_rx = ::libd7::ipc::Receiver::new();
                // DUPLICATE, so that `#[deferred]` methods can keep a copy to reply later
                // TODO: TRANSFER | DUPLICATE once minting takes a permission mask
                let return_tx = return_rx.mint(0, ::libd7::d7abi::MintPermissions::All)?;
                let call = ProtocolInternalCall::RegisterReturn(return_tx);
                let (data, caps) = ::libd7::d7rpc::ipc_pack::<_, RawCapability>((u16::MAX, call)).unwrap();
                tx.send(
                    &data,
                    caps.into_iter().map(::libd7::ipc::SendCap::Move),
                    true
                ).map_err(|s| s.code)?;
                Ok(Self { tx, return_rx })
            }

            /// Connect through the server's public sender: asks for a client sender
            /// with a badge of its own, and connects with it.
            pub fn connect_public(public_tx: &::libd7::ipc::Sender) -> Result<Self, ::libd7::ipc::ConnectError> {
                use ::libd7::{capability::RawCapability, ipc::ProtocolInternalCall};

                // Only for the reply with the client sender
                let reply_rx = ::libd7::ipc::Receiver::new();
                let reply_tx = reply_rx.mint(0, ::libd7::d7abi::MintPermissions::Transfer)?;
                let call = ProtocolInternalCall::MintNewClient(reply_tx);
                let (data, caps) = ::libd7::d7rpc::ipc_pack::<_, RawCapability>((u16::MAX, call)).unwrap();
                public_tx.send(
                    &data,
                    caps.into_iter().map(::libd7::ipc::SendCap::Move),
                    true
                ).map_err(|s| s.code)?;
                let (data, caps, _badge) = reply_rx.receive()?;
                let tx: ::libd7::ipc::Sender = ::libd7::d7rpc::ipc_unpack(&data, caps)
                    .map_err(::libd7::ipc::ConnectError::Unpack)?;
                Ok(Self::connect(tx)?)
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

            fn _prepare_rx(&self) -> ::libd7::syscall::SyscallResult<::libd7::ipc::Receiver> {
                use ::libd7::{capability::{Capability, RawCapability}, ipc::ProtocolInternalCall};

                let return_rx = ::libd7::ipc::Receiver::new();
                // DUPLICATE, so that `#[deferred]` methods can keep a copy to reply later
                // TODO: TRANSFER | DUPLICATE once minting takes a permission mask
                let return_tx = return_rx.mint(0, ::libd7::d7abi::MintPermissions::All)?;
                let call = ProtocolInternalCall::RegisterReturn(return_tx);
                let (data, caps) = ::libd7::d7rpc::ipc_pack::<_, RawCapability>((u16::MAX, call)).unwrap();
                self.tx.send(
                    &data,
                    caps.into_iter().map(::libd7::ipc::SendCap::Move),
                    true
                ).map_err(|s| s.code)?;
                Ok(return_rx)
            }

            #(#client_items)*
        }
    };

    // eprintln!("{res}");

    res.into()
}
