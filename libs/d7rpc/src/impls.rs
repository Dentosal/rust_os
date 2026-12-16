use alloc::{string::String, vec::Vec};
use core::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV4, SocketAddrV6};
use core::time::Duration;

use crate::{
    RpcTransferFormat, UnpackConfig,
    error::*,
    io::*,
    restore::{Mark, restore, rewind},
};

macro_rules! impl_integer {
    ($t:ty) => {
        impl<A> RpcTransferFormat<A> for $t {
            fn pack<D: PushData, X: PushAuxiliary<A>>(
                self, data: &mut D, _auxiliary: &mut X,
            ) -> Result<(), PackError<Self>> {
                // `extend` writes nothing on failure
                data.extend(&self.to_le_bytes())
                    .map_err(|DataFull| PackError::new(PackErrorKind::DataFull, self))
            }

            fn unpack<D: PullData, X: PullAuxiliary<A>>(
                data: &mut D, _auxiliary: &mut X, _config: &UnpackConfig,
            ) -> Result<Self, UnpackError> {
                Ok(Self::from_le_bytes(data.pull_fixed()?))
            }
        }
    };
}

impl_integer!(u8);
impl_integer!(u16);
impl_integer!(u32);
impl_integer!(u64);
impl_integer!(u128);
impl_integer!(i8);
impl_integer!(i16);
impl_integer!(i32);
impl_integer!(i64);
impl_integer!(i128);

/// Arrays have a fixed length, so it's not encoded: the items are packed in order,
/// like a tuple of `S` items.
impl<A, T: RpcTransferFormat<A>, const S: usize> RpcTransferFormat<A> for [T; S] {
    fn pack<D: PushData, X: PushAuxiliary<A>>(
        self, data: &mut D, auxiliary: &mut X,
    ) -> Result<(), PackError<Self>> {
        let start = Mark::new(data, auxiliary);
        let mut items = self.into_iter();
        let mut packed: usize = 0;
        while let Some(item) = items.next() {
            if let Err(err) = item.pack(data, auxiliary) {
                // Unpack the items packed before this one
                let mut restored = restore(start, data, auxiliary, |d, x, c| {
                    let mut restored = Vec::with_capacity(S);
                    for _ in 0..packed {
                        restored.push(T::unpack(d, x, c)?);
                    }
                    Ok(restored)
                });
                return Err(err.map(|item| {
                    restored.push(item);
                    restored.extend(items);
                    vec_into_array(restored)
                }));
            }
            packed += 1;
        }
        Ok(())
    }

    fn unpack<D: PullData, X: PullAuxiliary<A>>(
        data: &mut D, auxiliary: &mut X, config: &UnpackConfig,
    ) -> Result<Self, UnpackError> {
        // No allocation limit check: the size is fixed by the receiver's type,
        // not by the message, and the result needs this much space anyway
        let mut items = Vec::with_capacity(S);
        for _ in 0..S {
            items.push(T::unpack(data, auxiliary, config)?);
        }
        Ok(vec_into_array(items))
    }
}

/// # Panics
/// If `items.len() != S`
fn vec_into_array<T, const S: usize>(items: Vec<T>) -> [T; S] {
    match items.try_into() {
        Ok(array) => array,
        Err(items) => panic!("Expected {} items, got {}", S, items.len()),
    }
}

/// Length prefix of a sequence. Writes nothing on failure.
fn pack_len<A, D: PushData, X: PushAuxiliary<A>>(
    len: usize, data: &mut D, auxiliary: &mut X,
) -> Result<(), PackErrorKind> {
    RpcTransferFormat::<A>::pack(len as u64, data, auxiliary).map_err(|e| e.kind)
}

/// Read a length prefix, checking that `len` items of `T` fit in the allocation limit
fn unpack_len<A, T, D: PullData, X: PullAuxiliary<A>>(
    data: &mut D, auxiliary: &mut X, config: &UnpackConfig,
) -> Result<usize, UnpackError> {
    let len = <u64 as RpcTransferFormat<A>>::unpack(data, auxiliary, config)?;
    let len = usize::try_from(len).map_err(|_| UnpackError::AllocationLimit)?;
    let bytes = len
        .checked_mul(core::mem::size_of::<T>())
        .ok_or(UnpackError::AllocationLimit)?;
    if bytes > config.allocation_limit {
        return Err(UnpackError::AllocationLimit);
    }
    Ok(len)
}

/// Borrowed slices pack like `Vec<T>`. They cannot implement `RpcTransferFormat`,
/// as unpacking produces owned data: unpack these as `Vec<T>`.
/// Packing consumes values, so each item is cloned.
///
/// On failure the sinks are rewound; the clones packed so far are dropped.
pub fn pack_slice<A, T: RpcTransferFormat<A> + Clone, D: PushData, X: PushAuxiliary<A>>(
    items: &[T], data: &mut D, auxiliary: &mut X,
) -> Result<(), PackErrorKind> {
    let start = Mark::new(data, auxiliary);
    pack_len(items.len(), data, auxiliary)?;
    for item in items {
        if let Err(err) = item.clone().pack(data, auxiliary) {
            rewind(start, data, auxiliary);
            return Err(err.kind);
        }
    }
    Ok(())
}

impl<A, T: RpcTransferFormat<A>> RpcTransferFormat<A> for Vec<T> {
    fn pack<D: PushData, X: PushAuxiliary<A>>(
        self, data: &mut D, auxiliary: &mut X,
    ) -> Result<(), PackError<Self>> {
        let start = Mark::new(data, auxiliary);
        if let Err(kind) = pack_len(self.len(), data, auxiliary) {
            return Err(PackError::new(kind, self));
        }
        let mut items = self.into_iter();
        let mut packed: usize = 0;
        while let Some(item) = items.next() {
            if let Err(err) = item.pack(data, auxiliary) {
                // Unpack the length prefix and the items packed before this one
                let mut restored = restore(start, data, auxiliary, |d, x, c| {
                    let _len = <u64 as RpcTransferFormat<A>>::unpack(d, x, c)?;
                    let mut restored = Vec::with_capacity(packed);
                    for _ in 0..packed {
                        restored.push(T::unpack(d, x, c)?);
                    }
                    Ok(restored)
                });
                return Err(err.map(|item| {
                    restored.push(item);
                    restored.extend(items);
                    restored
                }));
            }
            packed += 1;
        }
        Ok(())
    }

    fn unpack<D: PullData, X: PullAuxiliary<A>>(
        data: &mut D, auxiliary: &mut X, config: &UnpackConfig,
    ) -> Result<Self, UnpackError> {
        let len = unpack_len::<A, T, _, _>(data, auxiliary, config)?;
        let mut result = Vec::with_capacity(len);
        for _ in 0..len {
            result.push(T::unpack(data, auxiliary, config)?);
        }
        Ok(result)
    }
}

/// Borrowed strings pack like `String`, see [`pack_slice`].
/// On failure the sinks are rewound.
pub fn pack_str<A, D: PushData, X: PushAuxiliary<A>>(
    s: &str, data: &mut D, auxiliary: &mut X,
) -> Result<(), PackErrorKind> {
    let start = Mark::new(data, auxiliary);
    pack_len(s.len(), data, auxiliary)?;
    if data.extend(s.as_bytes()).is_err() {
        rewind(start, data, auxiliary);
        return Err(PackErrorKind::DataFull);
    }
    Ok(())
}

impl<A> RpcTransferFormat<A> for String {
    fn pack<D: PushData, X: PushAuxiliary<A>>(
        self, data: &mut D, auxiliary: &mut X,
    ) -> Result<(), PackError<Self>> {
        pack_str(&self, data, auxiliary).map_err(|kind| PackError::new(kind, self))
    }

    fn unpack<D: PullData, X: PullAuxiliary<A>>(
        data: &mut D, auxiliary: &mut X, config: &UnpackConfig,
    ) -> Result<Self, UnpackError> {
        let len = unpack_len::<A, u8, _, _>(data, auxiliary, config)?;
        let mut bytes = alloc::vec![0u8; len];
        data.pull(&mut bytes)?;
        String::from_utf8(bytes).map_err(|_| UnpackError::InvalidUtf8)
    }
}

/// Encoded like a derived enum: a `u32` variant index (`None` = 0, `Some` = 1),
/// then the value if any.
impl<A, T: RpcTransferFormat<A>> RpcTransferFormat<A> for Option<T> {
    fn pack<D: PushData, X: PushAuxiliary<A>>(
        self, data: &mut D, auxiliary: &mut X,
    ) -> Result<(), PackError<Self>> {
        let Some(value) = self else {
            return RpcTransferFormat::<A>::pack(0u32, data, auxiliary)
                .map_err(|err| PackError::new(err.kind, None));
        };
        let start = Mark::new(data, auxiliary);
        if let Err(err) = RpcTransferFormat::<A>::pack(1u32, data, auxiliary) {
            return Err(PackError::new(err.kind, Some(value)));
        }
        value.pack(data, auxiliary).map_err(|err| {
            // The index wrote no auxiliary items, so this drops nothing
            rewind(start, data, auxiliary);
            err.map(Some)
        })
    }

    fn unpack<D: PullData, X: PullAuxiliary<A>>(
        data: &mut D, auxiliary: &mut X, config: &UnpackConfig,
    ) -> Result<Self, UnpackError> {
        match <u32 as RpcTransferFormat<A>>::unpack(data, auxiliary, config)? {
            0 => Ok(None),
            1 => Ok(Some(T::unpack(data, auxiliary, config)?)),
            _ => Err(UnpackError::InvalidVariant),
        }
    }
}

/// Encoded like a derived enum: a `u32` variant index (`Ok` = 0, `Err` = 1),
/// then the value.
impl<A, T: RpcTransferFormat<A>, E: RpcTransferFormat<A>> RpcTransferFormat<A> for Result<T, E> {
    fn pack<D: PushData, X: PushAuxiliary<A>>(
        self, data: &mut D, auxiliary: &mut X,
    ) -> Result<(), PackError<Self>> {
        let start = Mark::new(data, auxiliary);
        let index: u32 = match self {
            Ok(_) => 0,
            Err(_) => 1,
        };
        if let Err(err) = RpcTransferFormat::<A>::pack(index, data, auxiliary) {
            return Err(PackError::new(err.kind, self));
        }
        let result = match self {
            Ok(value) => value.pack(data, auxiliary).map_err(|err| err.map(Ok)),
            Err(value) => value.pack(data, auxiliary).map_err(|err| err.map(Err)),
        };
        result.map_err(|err| {
            // The index wrote no auxiliary items, so this drops nothing
            rewind(start, data, auxiliary);
            err
        })
    }

    fn unpack<D: PullData, X: PullAuxiliary<A>>(
        data: &mut D, auxiliary: &mut X, config: &UnpackConfig,
    ) -> Result<Self, UnpackError> {
        match <u32 as RpcTransferFormat<A>>::unpack(data, auxiliary, config)? {
            0 => Ok(Ok(T::unpack(data, auxiliary, config)?)),
            1 => Ok(Err(E::unpack(data, auxiliary, config)?)),
            _ => Err(UnpackError::InvalidVariant),
        }
    }
}

/// A single byte, 0 or 1
impl<A> RpcTransferFormat<A> for bool {
    fn pack<D: PushData, X: PushAuxiliary<A>>(
        self, data: &mut D, auxiliary: &mut X,
    ) -> Result<(), PackError<Self>> {
        RpcTransferFormat::<A>::pack(self as u8, data, auxiliary).map_err(|err| err.map(|_| self))
    }

    fn unpack<D: PullData, X: PullAuxiliary<A>>(
        data: &mut D, auxiliary: &mut X, config: &UnpackConfig,
    ) -> Result<Self, UnpackError> {
        match <u8 as RpcTransferFormat<A>>::unpack(data, auxiliary, config)? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(UnpackError::InvalidValue),
        }
    }
}

/// Plain data types encoded as another type: `$wire` must hold any `$t`.
/// Unpacking with `$from_wire` may fail with `UnpackError`.
macro_rules! impl_via {
    ($t:ty, $wire:ty, $to_wire:expr, $from_wire:expr) => {
        impl<A> RpcTransferFormat<A> for $t {
            fn pack<D: PushData, X: PushAuxiliary<A>>(
                self, data: &mut D, auxiliary: &mut X,
            ) -> Result<(), PackError<Self>> {
                let wire: $wire = ($to_wire)(self);
                // Plain data, so the value can be given back as-is
                RpcTransferFormat::<A>::pack(wire, data, auxiliary).map_err(|err| err.map(|_| self))
            }

            fn unpack<D: PullData, X: PullAuxiliary<A>>(
                data: &mut D, auxiliary: &mut X, config: &UnpackConfig,
            ) -> Result<Self, UnpackError> {
                let wire = <$wire as RpcTransferFormat<A>>::unpack(data, auxiliary, config)?;
                ($from_wire)(wire)
            }
        }
    };
}

// Seconds and nanoseconds; nanoseconds must be below 1e9
impl_via!(
    Duration,
    (u64, u32),
    |d: Duration| (d.as_secs(), d.subsec_nanos()),
    |(secs, nanos)| {
        if nanos >= 1_000_000_000 {
            return Err(UnpackError::InvalidValue);
        }
        Ok(Duration::new(secs, nanos))
    }
);

// Addresses as their octets, in network order
impl_via!(
    Ipv4Addr,
    [u8; 4],
    |a: Ipv4Addr| a.octets(),
    |o: [u8; 4]| Ok(Ipv4Addr::from(o))
);
impl_via!(
    Ipv6Addr,
    [u8; 16],
    |a: Ipv6Addr| a.octets(),
    |o: [u8; 16]| Ok(Ipv6Addr::from(o))
);
// Like a derived enum `{ V4(Ipv4Addr), V6(Ipv6Addr) }`
impl_via!(
    IpAddr,
    Result<Ipv4Addr, Ipv6Addr>,
    |a: IpAddr| match a {
        IpAddr::V4(a) => Ok(a),
        IpAddr::V6(a) => Err(a),
    },
    |w: Result<Ipv4Addr, Ipv6Addr>| Ok(match w {
        Ok(a) => IpAddr::V4(a),
        Err(a) => IpAddr::V6(a),
    })
);
impl_via!(
    SocketAddrV4,
    (Ipv4Addr, u16),
    |a: SocketAddrV4| (*a.ip(), a.port()),
    |(ip, port)| Ok(SocketAddrV4::new(ip, port))
);
// Address, port, flow info and scope id
impl_via!(
    SocketAddrV6,
    (Ipv6Addr, u16, u32, u32),
    |a: SocketAddrV6| (*a.ip(), a.port(), a.flowinfo(), a.scope_id()),
    |(ip, port, flowinfo, scope_id)| Ok(SocketAddrV6::new(ip, port, flowinfo, scope_id))
);
// Like a derived enum `{ V4(SocketAddrV4), V6(SocketAddrV6) }`
impl_via!(
    SocketAddr,
    Result<SocketAddrV4, SocketAddrV6>,
    |a: SocketAddr| match a {
        SocketAddr::V4(a) => Ok(a),
        SocketAddr::V6(a) => Err(a),
    },
    |w: Result<SocketAddrV4, SocketAddrV6>| Ok(match w {
        Ok(a) => SocketAddr::V4(a),
        Err(a) => SocketAddr::V6(a),
    })
);

impl<A> RpcTransferFormat<A> for () {
    fn pack<D: PushData, X: PushAuxiliary<A>>(
        self, _data: &mut D, _auxiliary: &mut X,
    ) -> Result<(), PackError<Self>> {
        Ok(())
    }

    fn unpack<D: PullData, X: PullAuxiliary<A>>(
        _data: &mut D, _auxiliary: &mut X, _config: &UnpackConfig,
    ) -> Result<Self, UnpackError> {
        Ok(())
    }
}

/// Tuples pack as their head, then the tail as a smaller tuple.
/// That has the same encoding as packing the fields in order,
/// and needs only one restore step per level.
macro_rules! impl_tuple {
    ($head_ty:ident $head:ident $($ty:ident $var:ident)*) => {
        impl<A, $head_ty: RpcTransferFormat<A>, $($ty: RpcTransferFormat<A>),*> RpcTransferFormat<A>
            for ($head_ty, $($ty,)*)
        {
            fn pack<D: PushData, X: PushAuxiliary<A>>(
                self, data: &mut D, auxiliary: &mut X,
            ) -> Result<(), PackError<Self>> {
                let ($head, $($var,)*) = self;
                let start = Mark::new(data, auxiliary);
                if let Err(err) = $head.pack(data, auxiliary) {
                    return Err(err.map(|$head| ($head, $($var,)*)));
                }
                if let Err(err) = ($($var,)*).pack(data, auxiliary) {
                    let $head = restore(start, data, auxiliary, |d, x, c| $head_ty::unpack(d, x, c));
                    return Err(err.map(|($($var,)*)| ($head, $($var,)*)));
                }
                Ok(())
            }

            #[allow(unused_variables)]
            fn unpack<D: PullData, X: PullAuxiliary<A>>(
                data: &mut D, auxiliary: &mut X, config: &UnpackConfig,
            ) -> Result<Self, UnpackError> {
                // Tuple expressions are evaluated left to right, so fields unpack in order
                Ok((
                    $head_ty::unpack(data, auxiliary, config)?,
                    $($ty::unpack(data, auxiliary, config)?,)*
                ))
            }
        }
    };
}

impl_tuple!(T0 v0);
impl_tuple!(T0 v0 T1 v1);
impl_tuple!(T0 v0 T1 v1 T2 v2);
impl_tuple!(T0 v0 T1 v1 T2 v2 T3 v3);
impl_tuple!(T0 v0 T1 v1 T2 v2 T3 v3 T4 v4);
impl_tuple!(T0 v0 T1 v1 T2 v2 T3 v3 T4 v4 T5 v5);
impl_tuple!(T0 v0 T1 v1 T2 v2 T3 v3 T4 v4 T5 v5 T6 v6);
impl_tuple!(T0 v0 T1 v1 T2 v2 T3 v3 T4 v4 T5 v5 T6 v6 T7 v7);
impl_tuple!(T0 v0 T1 v1 T2 v2 T3 v3 T4 v4 T5 v5 T6 v6 T7 v7 T8 v8);
impl_tuple!(T0 v0 T1 v1 T2 v2 T3 v3 T4 v4 T5 v5 T6 v6 T7 v7 T8 v8 T9 v9);
impl_tuple!(T0 v0 T1 v1 T2 v2 T3 v3 T4 v4 T5 v5 T6 v6 T7 v7 T8 v8 T9 v9 T10 v10);
impl_tuple!(T0 v0 T1 v1 T2 v2 T3 v3 T4 v4 T5 v5 T6 v6 T7 v7 T8 v8 T9 v9 T10 v10 T11 v11);
