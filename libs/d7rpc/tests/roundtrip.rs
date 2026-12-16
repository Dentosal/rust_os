//! Roundtrip tests: unpacking a packed value gives the same value back,
//! consuming exactly the packed data and auxiliary items.
//!
//! Uses [`Token`] as the auxiliary item type, standing in for libd7's
//! `RawCapability`, which can't be built on the host.

use std::fmt::Debug;

use d7rpc::{
    RpcTransferFormat, UnpackConfig,
    error::{PackErrorKind, UnpackError},
    io::{Bounded, SliceWriter},
};
use proptest::prelude::*;

/// Test auxiliary item, standing in for a capability
#[derive(Debug, Clone, PartialEq)]
struct Token(u32);
d7rpc::impl_auxiliary!(Token);

/// A second auxiliary item type, to check that plain data works with any
#[derive(Debug, Clone, PartialEq)]
struct OtherToken;
d7rpc::impl_auxiliary!(OtherToken);

/// Pack into growing buffers
fn pack<T: RpcTransferFormat<Token>>(value: T) -> (Vec<u8>, Vec<Token>) {
    let mut data = Vec::new();
    let mut aux = Vec::new();
    value
        .pack(&mut data, &mut aux)
        .expect("packing into a Vec cannot fail");
    (data, aux)
}

/// Unpack, requiring that all data and auxiliary items were consumed
fn unpack<T: RpcTransferFormat<Token>>(
    data: &[u8], aux: Vec<Token>, config: &UnpackConfig,
) -> Result<T, UnpackError> {
    let mut data_src = data;
    let mut aux_src = aux.into_iter();
    let value = T::unpack(&mut data_src, &mut aux_src, config)?;
    assert!(data_src.is_empty(), "{} bytes left over", data_src.len());
    assert_eq!(aux_src.len(), 0, "auxiliary items left over");
    Ok(value)
}

fn roundtrip<T: RpcTransferFormat<Token> + Clone + PartialEq + Debug>(value: T) {
    let (data, aux) = pack(value.clone());
    let unpacked: T = unpack(&data, aux, &UnpackConfig::default()).expect("unpack failed");
    assert_eq!(unpacked, value);
}

// ---- Derived types ----

#[derive(RpcTransferFormat, Debug, Clone, PartialEq)]
struct Named {
    a: u32,
    b: String,
    c: Vec<i16>,
}

#[derive(RpcTransferFormat, Debug, Clone, PartialEq)]
struct Tuple(u8, (u64, i128));

#[derive(RpcTransferFormat, Debug, Clone, PartialEq)]
struct Unit;

#[derive(RpcTransferFormat, Debug, Clone, PartialEq)]
struct Generic<T> {
    items: Vec<T>,
}

#[derive(RpcTransferFormat, Debug, Clone, PartialEq)]
enum Enum<T> {
    A,
    B(u32, String),
    C { x: T, named: Named },
    D(Unit, Tuple),
}

#[derive(RpcTransferFormat, Debug, Clone, PartialEq)]
struct WithAux {
    id: u32,
    first: Token,
    rest: Vec<Token>,
}

/// Only usable with `Token`, but generic code can still be derived
#[derive(RpcTransferFormat, Debug, Clone, PartialEq)]
enum MaybeAux<T> {
    None,
    Some(T, Token),
}

prop_compose! {
    fn named()(a: u32, b: String, c: Vec<i16>) -> Named {
        Named { a, b, c }
    }
}

prop_compose! {
    fn tuple()(a: u8, b: u64, c: i128) -> Tuple {
        Tuple(a, (b, c))
    }
}

fn enum_value() -> impl Strategy<Value = Enum<u64>> {
    prop_oneof![
        Just(Enum::A),
        (any::<u32>(), any::<String>()).prop_map(|(n, s)| Enum::B(n, s)),
        (any::<u64>(), named()).prop_map(|(x, named)| Enum::C { x, named }),
        tuple().prop_map(|t| Enum::D(Unit, t)),
    ]
}

proptest! {
    // ---- Builtin impls ----

    #[test]
    fn integers(a: u8, b: u16, c: u32, d: u64, e: u128) {
        roundtrip(a);
        roundtrip(b);
        roundtrip(c);
        roundtrip(d);
        roundtrip(e);
    }

    #[test]
    fn signed_integers(a: i8, b: i16, c: i32, d: i64, e: i128) {
        roundtrip(a);
        roundtrip(b);
        roundtrip(c);
        roundtrip(d);
        roundtrip(e);
    }

    #[test]
    fn strings(s: String) {
        roundtrip(s);
    }

    #[test]
    fn vecs(bytes: Vec<u8>, words: Vec<u64>, strings: Vec<String>, nested: Vec<Vec<i32>>) {
        roundtrip(bytes);
        roundtrip(words);
        roundtrip(strings);
        roundtrip(nested);
    }

    #[test]
    fn arrays(a: [u32; 3], b: [String; 2], c: [[i16; 2]; 3], d: [(u8, String); 4]) {
        roundtrip::<[u8; 0]>([]);
        roundtrip(a);
        roundtrip(b);
        roundtrip(c);
        roundtrip(d);
    }

    /// No length prefix: an array packs like its items in order
    #[test]
    fn array_encoding(a: [u32; 3]) {
        let (array_data, _) = pack(a);
        let (tuple_data, _) = pack((a[0], a[1], a[2]));
        prop_assert_eq!(array_data, tuple_data);
    }

    #[test]
    fn options(a: Option<u32>, b: Option<String>, c: Option<Option<i8>>, d: Vec<Option<u16>>) {
        roundtrip(a);
        roundtrip(b);
        roundtrip(c);
        roundtrip(d);
    }

    #[test]
    fn results(a: Result<u32, String>, b: Vec<Result<(), i8>>, c: bool, d: Vec<bool>) {
        roundtrip(a);
        roundtrip(b);
        roundtrip(c);
        roundtrip(d);
    }

    #[test]
    fn net_addresses(v4: [u8; 4], v6: [u8; 16], port: u16, flowinfo: u32, scope_id: u32) {
        use core::net::*;
        let v4 = Ipv4Addr::from(v4);
        let v6 = Ipv6Addr::from(v6);
        roundtrip(v4);
        roundtrip(v6);
        roundtrip(IpAddr::V4(v4));
        roundtrip(IpAddr::V6(v6));
        roundtrip(SocketAddr::new(IpAddr::V4(v4), port));
        roundtrip(SocketAddr::V6(SocketAddrV6::new(v6, port, flowinfo, scope_id)));
    }

    /// Same encoding as the equivalent derived enum
    #[test]
    fn ip_addr_encoding(v4: [u8; 4]) {
        let (enum_data, _) = pack(core::net::IpAddr::from(v4));
        let (result_data, _) = pack(Ok::<_, [u8; 16]>(v4));
        prop_assert_eq!(enum_data, result_data);
    }

    #[test]
    fn durations(secs: u64, nanos in 0u32..1_000_000_000) {
        roundtrip(core::time::Duration::new(secs, nanos));
    }

    #[test]
    fn invalid_values_fail(b in 2u8.., nanos in 1_000_000_000u32..) {
        let bad_bool: Result<bool, _> = unpack(&[b], Vec::new(), &UnpackConfig::default());
        prop_assert!(matches!(bad_bool, Err(UnpackError::InvalidValue)));
        let mut data = Vec::new();
        data.extend_from_slice(&0u64.to_le_bytes());
        data.extend_from_slice(&nanos.to_le_bytes());
        let bad_duration: Result<core::time::Duration, _> = unpack(&data, Vec::new(), &UnpackConfig::default());
        prop_assert!(matches!(bad_duration, Err(UnpackError::InvalidValue)));
    }

    #[test]
    fn tuples(a: (u8,), b: (u16, String), c: (u32, (i64, Vec<u8>), String)) {
        roundtrip(());
        roundtrip(a);
        roundtrip(b);
        roundtrip(c);
    }

    // ---- Derived impls ----

    #[test]
    fn derived_structs(n in named(), t in tuple(), items: Vec<String>) {
        roundtrip(n);
        roundtrip(t);
        roundtrip(Unit);
        roundtrip(Generic { items });
    }

    #[test]
    fn derived_enums(e in enum_value()) {
        roundtrip(e);
    }

    // ---- Auxiliary items ----

    #[test]
    fn auxiliary_keep_order(id: u32, first: u32, rest: Vec<u32>) {
        let value = WithAux { id, first: Token(first), rest: rest.iter().copied().map(Token).collect() };
        let (data, aux) = pack(value.clone());

        // Items go to the auxiliary stream in field order, not into the data
        let expected: Vec<Token> = core::iter::once(first).chain(rest).map(Token).collect();
        prop_assert_eq!(&aux, &expected);
        prop_assert_eq!(data.len(), 4 + 8, "only id and the length of rest");

        roundtrip(value);
    }

    #[test]
    fn auxiliary_in_generic_enum(x: Vec<String>, token: u32, some: bool) {
        roundtrip(if some { MaybeAux::Some(x, Token(token)) } else { MaybeAux::None });
    }

    /// Plain data implements the format for every auxiliary type
    #[test]
    fn plain_data_any_auxiliary(n in named()) {
        let mut data = Vec::new();
        n.clone().pack(&mut data, &mut Vec::<OtherToken>::new()).unwrap();
        let mut data_src: &[u8] = &data;
        let unpacked = <Named as RpcTransferFormat<OtherToken>>::unpack(
            &mut data_src, &mut core::iter::empty(), &UnpackConfig::default(),
        ).unwrap();
        prop_assert_eq!(unpacked, n);
    }

    #[test]
    fn missing_auxiliary_fails(id: u32, token: u32) {
        let (data, _aux) = pack(WithAux { id, first: Token(token), rest: Vec::new() });
        let mut data_src: &[u8] = &data;
        let result = <WithAux as RpcTransferFormat<Token>>::unpack(
            &mut data_src, &mut core::iter::empty(), &UnpackConfig::default(),
        );
        prop_assert!(matches!(result, Err(UnpackError::AuxiliaryEmpty)));
    }

    // ---- Malformed input ----

    /// Every strict prefix of a message is rejected
    #[test]
    fn truncated_data_fails(e in enum_value(), cut: prop::sample::Index) {
        let (data, _caps) = pack(e);
        let len = cut.index(data.len());
        let mut data_src = &data[..len];
        let result = <Enum<u64> as RpcTransferFormat<Token>>::unpack(
            &mut data_src, &mut core::iter::empty(), &UnpackConfig::default(),
        );
        prop_assert!(matches!(result, Err(UnpackError::DataEmpty)));
    }

    #[test]
    fn invalid_variant_fails(index in 4u32..) {
        let (data, caps) = pack(index);
        let result = unpack::<Enum<u64>>(&data, caps, &UnpackConfig::default());
        prop_assert!(matches!(result, Err(UnpackError::InvalidVariant)));
    }

    #[test]
    fn invalid_utf8_fails(bytes in any::<Vec<u8>>().prop_filter("must be invalid UTF-8", |b| std::str::from_utf8(b).is_err())) {
        // Same encoding as Vec<u8>
        let (data, caps) = pack(bytes);
        let result = unpack::<String>(&data, caps, &UnpackConfig::default());
        prop_assert!(matches!(result, Err(UnpackError::InvalidUtf8)));
    }

    /// Length prefixes over the allocation limit are rejected before allocating
    #[test]
    fn allocation_limit(len in 1u64..1024, limit in 0usize..8192) {
        let (data, _caps) = pack(len);
        let config = UnpackConfig { allocation_limit: limit };
        let mut data_src: &[u8] = &data;
        let result = <Vec<u64> as RpcTransferFormat<Token>>::unpack(&mut data_src, &mut core::iter::empty(), &config);
        let fits = len * 8 <= limit as u64;
        if fits {
            // Length accepted, but the items are missing
            prop_assert!(matches!(result, Err(UnpackError::DataEmpty)), "{:?}", result);
        } else {
            prop_assert!(matches!(result, Err(UnpackError::AllocationLimit)), "{:?}", result);
        }
    }

    // ---- Sinks ----

    #[test]
    fn slice_writer_matches_vec(n in named(), extra in 0usize..16) {
        let (expected, _caps) = pack(n.clone());
        let mut buffer = vec![0u8; expected.len() + extra];
        let mut writer = SliceWriter::new(&mut buffer);
        n.pack(&mut writer, &mut Vec::<Token>::new()).unwrap();
        prop_assert_eq!(writer.written(), &expected[..]);
    }

    #[test]
    fn slice_writer_too_small_fails(n in named()) {
        let (expected, _caps) = pack(n.clone());
        prop_assume!(!expected.is_empty());
        let mut buffer = vec![0u8; expected.len() - 1];
        let mut writer = SliceWriter::new(&mut buffer);
        let err = n.clone().pack(&mut writer, &mut Vec::<Token>::new()).unwrap_err();
        prop_assert_eq!(err.kind, PackErrorKind::DataFull);
        prop_assert_eq!(err.value, n);
        prop_assert!(writer.is_empty(), "nothing left written");
    }

    #[test]
    fn bounded_data(n in named(), limit in 0usize..256) {
        let (expected, _caps) = pack(n.clone());
        let mut sink = Bounded::new(Vec::new(), limit);
        let result = n.clone().pack(&mut sink, &mut Vec::<Token>::new());
        if expected.len() <= limit {
            prop_assert!(result.is_ok());
            prop_assert_eq!(sink.into_inner(), expected);
        } else {
            let err = result.unwrap_err();
            prop_assert_eq!(err.kind, PackErrorKind::DataFull);
            prop_assert_eq!(err.value, n);
            prop_assert_eq!(sink.count(), 0);
            prop_assert!(sink.inner().is_empty());
        }
    }

    /// The whole Vec is given back, in order, with nothing left in the sinks
    #[test]
    fn bounded_auxiliary_return_overflow(ids in prop::collection::vec(any::<u32>(), 1..16), limit in 0usize..16) {
        prop_assume!(limit < ids.len());
        let tokens: Vec<Token> = ids.iter().copied().map(Token).collect();
        let mut data = Vec::new();
        let mut sink = Bounded::new(Vec::new(), limit);
        let err = tokens.clone().pack(&mut data, &mut sink).unwrap_err();
        prop_assert_eq!(err.kind, PackErrorKind::AuxiliaryFull);
        prop_assert_eq!(err.value, tokens);
        prop_assert!(data.is_empty());
        prop_assert_eq!(sink.count(), 0);
        prop_assert!(sink.inner().is_empty());
    }
}

// ---- Recursive types ----

#[derive(RpcTransferFormat, Debug, Clone, PartialEq)]
struct Tree {
    value: u32,
    children: Vec<Tree>,
}

#[derive(RpcTransferFormat, Debug, Clone, PartialEq)]
enum List {
    Nil,
    Cons(Token, Vec<Self>),
}

fn tree() -> impl Strategy<Value = Tree> {
    any::<u32>()
        .prop_map(|value| Tree {
            value,
            children: Vec::new(),
        })
        .prop_recursive(4, 32, 4, |inner| {
            (any::<u32>(), prop::collection::vec(inner, 0..4))
                .prop_map(|(value, children)| Tree { value, children })
        })
}

fn list() -> impl Strategy<Value = List> {
    Just(List::Nil).prop_recursive(4, 32, 4, |inner| {
        (any::<u32>(), prop::collection::vec(inner, 0..4))
            .prop_map(|(t, rest)| List::Cons(Token(t), rest))
    })
}

proptest! {
    #[test]
    fn recursive_types(t in tree(), l in list()) {
        roundtrip(t);
        roundtrip(l);
    }
}

// ---- Failed packing restores the value ----

/// A value of any of the test types
#[derive(Debug, Clone, PartialEq, RpcTransferFormat)]
enum Any {
    Enum(Enum<u64>),
    WithAux(WithAux),
    Tree(Tree),
    List(List),
    Many(Vec<WithAux>),
    Mixed((String, Token, Vec<(Token, u8)>)),
    Array([WithAux; 3]),
    Optional(Option<WithAux>),
    Fallible(Result<WithAux, (u8, WithAux)>),
}

fn with_aux() -> impl Strategy<Value = WithAux> {
    (
        any::<u32>(),
        any::<u32>(),
        prop::collection::vec(any::<u32>(), 0..4),
    )
        .prop_map(|(id, first, rest)| WithAux {
            id,
            first: Token(first),
            rest: rest.into_iter().map(Token).collect(),
        })
}

fn any_value() -> impl Strategy<Value = Any> {
    prop_oneof![
        enum_value().prop_map(Any::Enum),
        with_aux().prop_map(Any::WithAux),
        tree().prop_map(Any::Tree),
        list().prop_map(Any::List),
        prop::collection::vec(with_aux(), 0..4).prop_map(Any::Many),
        [with_aux(), with_aux(), with_aux()].prop_map(Any::Array),
        prop::option::of(with_aux()).prop_map(Any::Optional),
        prop::result::maybe_ok(with_aux(), (any::<u8>(), with_aux())).prop_map(Any::Fallible),
        (
            any::<String>(),
            any::<u32>(),
            prop::collection::vec((any::<u32>(), any::<u8>()), 0..4)
        )
            .prop_map(|(s, t, v)| Any::Mixed((
                s,
                Token(t),
                v.into_iter().map(|(t, b)| (Token(t), b)).collect()
            ))),
    ]
}

/// Packs `value` into limited sinks that already contain something.
/// Either it fits and roundtrips, or the value and the sinks are exactly as before.
fn check_limited<T: RpcTransferFormat<Token> + Clone + PartialEq + Debug>(
    value: T, prefix: &[u8], prefix_aux: &[u32], data_limit: usize, aux_limit: usize,
) -> Result<(), TestCaseError> {
    let (full_data, full_aux) = pack(value.clone());

    let prefix_aux: Vec<Token> = prefix_aux.iter().copied().map(Token).collect();
    let mut data = Bounded::new(prefix.to_vec(), data_limit);
    let mut aux = Bounded::new(prefix_aux.clone(), aux_limit);

    match value.clone().pack(&mut data, &mut aux) {
        Ok(()) => {
            prop_assert!(full_data.len() <= data_limit && full_aux.len() <= aux_limit);
            prop_assert_eq!(&data.inner()[..prefix.len()], prefix);
            prop_assert_eq!(&aux.inner()[..prefix_aux.len()], &prefix_aux[..]);
            let unpacked: T = unpack(
                &data.inner()[prefix.len()..],
                aux.into_inner().split_off(prefix_aux.len()),
                &UnpackConfig::default(),
            )
            .unwrap();
            prop_assert_eq!(unpacked, value);
        },
        Err(err) => {
            prop_assert!(full_data.len() > data_limit || full_aux.len() > aux_limit);
            prop_assert_eq!(err.value, value);
            prop_assert_eq!(data.count(), 0);
            prop_assert_eq!(aux.count(), 0);
            prop_assert_eq!(&data.into_inner()[..], prefix);
            prop_assert_eq!(aux.into_inner(), prefix_aux);
        },
    }
    Ok(())
}

proptest! {
    #[test]
    fn failed_pack_restores(
        value in any_value(),
        prefix: Vec<u8>,
        prefix_aux: Vec<u32>,
        data_limit in 0usize..512,
        aux_limit in 0usize..24,
    ) {
        check_limited(value, &prefix, &prefix_aux, data_limit, aux_limit)?;
    }

    /// Limits around the exact size, where failures happen deep in the value
    #[test]
    fn failed_pack_restores_near_limit(
        value in any_value(),
        data_slack in -8isize..=0,
        aux_slack in -2isize..=0,
    ) {
        let (full_data, full_aux) = pack(value.clone());
        let data_limit = full_data.len().saturating_add_signed(data_slack);
        let aux_limit = full_aux.len().saturating_add_signed(aux_slack);
        check_limited(value, &[], &[], data_limit, aux_limit)?;
    }

    /// Fixed buffers rewind too
    #[test]
    fn failed_pack_restores_slice_writer(value in any_value(), size in 0usize..256) {
        let mut buffer = vec![0u8; size];
        let mut writer = SliceWriter::new(&mut buffer);
        let mut aux: Vec<Token> = Vec::new();
        match value.clone().pack(&mut writer, &mut aux) {
            Ok(()) => {
                let unpacked: Any = unpack(writer.written(), aux, &UnpackConfig::default()).unwrap();
                prop_assert_eq!(unpacked, value);
            },
            Err(err) => {
                prop_assert_eq!(err.kind, PackErrorKind::DataFull);
                prop_assert_eq!(err.value, value);
                prop_assert!(writer.is_empty());
                prop_assert!(aux.is_empty());
            },
        }
    }
}
