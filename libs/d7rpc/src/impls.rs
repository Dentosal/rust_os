use alloc::{string::String, vec::Vec};

use crate::{RpcTransferFormat, UnpackConfig, error::*, io::*};

macro_rules! impl_integer {
    ($t:ty) => {
        impl<A> RpcTransferFormat<A> for $t {
            fn pack<D: PushData, X: PushAuxiliary<A>>(
                self, data: &mut D, _auxiliary: &mut X,
            ) -> Result<(), PackError<A>> {
                data.extend(&self.to_le_bytes())?;
                Ok(())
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

/// Length prefix of a sequence
fn pack_len<A, D: PushData, X: PushAuxiliary<A>>(
    len: usize, data: &mut D, auxiliary: &mut X,
) -> Result<(), PackError<A>> {
    RpcTransferFormat::<A>::pack(len as u64, data, auxiliary)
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
pub fn pack_slice<A, T: RpcTransferFormat<A> + Clone, D: PushData, X: PushAuxiliary<A>>(
    items: &[T], data: &mut D, auxiliary: &mut X,
) -> Result<(), PackError<A>> {
    pack_len(items.len(), data, auxiliary)?;
    for item in items {
        item.clone().pack(data, auxiliary)?;
    }
    Ok(())
}

impl<A, T: RpcTransferFormat<A>> RpcTransferFormat<A> for Vec<T> {
    fn pack<D: PushData, X: PushAuxiliary<A>>(
        self, data: &mut D, auxiliary: &mut X,
    ) -> Result<(), PackError<A>> {
        pack_len(self.len(), data, auxiliary)?;
        for item in self {
            item.pack(data, auxiliary)?;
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
pub fn pack_str<A, D: PushData, X: PushAuxiliary<A>>(
    s: &str, data: &mut D, auxiliary: &mut X,
) -> Result<(), PackError<A>> {
    pack_len(s.len(), data, auxiliary)?;
    data.extend(s.as_bytes())?;
    Ok(())
}

impl<A> RpcTransferFormat<A> for String {
    fn pack<D: PushData, X: PushAuxiliary<A>>(
        self, data: &mut D, auxiliary: &mut X,
    ) -> Result<(), PackError<A>> {
        pack_str(&self, data, auxiliary)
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

macro_rules! impl_tuple {
    ($($ty:ident $var:ident)*) => {
        impl<A, $($ty: RpcTransferFormat<A>),*> RpcTransferFormat<A> for ($($ty,)*) {
            #[allow(unused_variables)]
            fn pack<D: PushData, X: PushAuxiliary<A>>(
                self, data: &mut D, auxiliary: &mut X,
            ) -> Result<(), PackError<A>> {
                let ($($var,)*) = self;
                $($var.pack(data, auxiliary)?;)*
                Ok(())
            }

            #[allow(unused_variables)]
            fn unpack<D: PullData, X: PullAuxiliary<A>>(
                data: &mut D, auxiliary: &mut X, config: &UnpackConfig,
            ) -> Result<Self, UnpackError> {
                // Tuple expressions are evaluated left to right, so fields unpack in order
                Ok(($($ty::unpack(data, auxiliary, config)?,)*))
            }
        }
    };
}

impl_tuple!();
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
