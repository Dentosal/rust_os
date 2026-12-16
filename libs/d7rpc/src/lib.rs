//! RPC transfer format and service macros.
//!
//! # Data and auxiliary streams
//!
//! A message consists of two streams:
//! * Data: plain bytes.
//! * Auxiliary: a sequence of out-of-band items of type `A`, which can't be
//!   represented as bytes. For IPC these are capabilities (libd7's
//!   `RawCapability`), transferred by the kernel.
//!
//! [`RpcTransferFormat<A>`] is generic over the auxiliary item type, so the
//! format itself doesn't depend on what the items are. Types that contain no
//! auxiliary items implement it for every `A`. An item type is made
//! transferable with [`impl_auxiliary!`]; auxiliary items are matched by their
//! order in the auxiliary stream, and write nothing to the data stream.
//!
//! # Auxiliary items are moved
//!
//! [`RpcTransferFormat::pack`] takes `self`, so any auxiliary item in the packed
//! value is moved to the receiver: for capabilities, the sender's handle is gone
//! once the message is sent. This matches what the kernel does for moved capabilities.
//!
//! The tradeoff is the lack of control: values can't be packed from a borrow,
//! and keeping a capability while sending it is not possible. Copying would
//! require duplicating it first, which is not implemented yet (`cap_duplicate`).
//! Borrowed data is cloned instead, e.g. with [`pack_slice`] or by the service
//! client for `&T` arguments.
//!
//! # Failed packing gives the value back
//!
//! Packing can fail when a sink is full. As the value was consumed, a failed
//! [`RpcTransferFormat::pack`] returns the whole value in [`error::PackError`],
//! rebuilt from the parts already packed (see [`restore`]), and leaves the sinks
//! as they were. So no auxiliary item (capability) is ever lost to a failure.
//!
//! A future option is to push `SendCap<'a>` (move or copy) instead of
//! `RawCapability`, letting the packed type decide per capability, at the cost
//! of splitting this trait into separate pack and unpack halves.

#![no_std]
#![allow(clippy::len_without_is_empty)]

#[cfg(feature = "ipc")]
use alloc::vec::Vec;
pub use d7rpc_derive::*;

extern crate alloc;

mod impls;

pub use impls::{pack_slice, pack_str};
pub mod error;
pub mod io;
pub mod restore;

use error::{PackError, UnpackError};
use io::*;

pub struct UnpackConfig {
    /// Maximum number of bytes to allocate for a signle structure; used to avoid dos attacks
    pub allocation_limit: usize,
}
impl Default for UnpackConfig {
    fn default() -> Self {
        Self {
            allocation_limit: 1 << 20, // 1 MiB
        }
    }
}

/// Transfer format, with auxiliary items of type `A`. See the crate docs.
pub trait RpcTransferFormat<A>
where Self: Sized
{
    /// Prepare the content for transfer, consuming it.
    /// See the crate docs on why packing takes `self`.
    ///
    /// On failure, the whole value is given back in the error, and the sinks
    /// are left as they were before the call. See [`restore`] on how composite
    /// values do this. Callers can then retry with other sinks, or recover any
    /// auxiliary items, as nothing is dropped.
    fn pack<D: PushData, X: PushAuxiliary<A>>(
        self, data: &mut D, auxiliary: &mut X,
    ) -> Result<(), PackError<Self>>;

    /// Unpack from transfer
    ///
    /// Takes the sources by reference, so that composite types can unpack
    /// their fields one after another from the same message.
    fn unpack<D: PullData, X: PullAuxiliary<A>>(
        data: &mut D, auxiliary: &mut X, config: &UnpackConfig,
    ) -> Result<Self, UnpackError>;
}

#[cfg(feature = "ipc")]
pub fn ipc_pack<T, A>(value: T) -> Result<(Vec<u8>, Vec<A>), PackError<T>>
where T: RpcTransferFormat<A> {
    let mut data = io::Bounded::new(Vec::new(), d7abi::ipc::MAX_BYTES_PER_SEND);
    let mut caps = io::Bounded::new(Vec::new(), d7abi::ipc::MAX_CAPABILITIES_PER_SEND);
    RpcTransferFormat::<A>::pack(value, &mut data, &mut caps)?;
    Ok((data.into_inner(), caps.into_inner()))
}

#[cfg(feature = "ipc")]
pub fn ipc_unpack<T, A>(data: &[u8], caps: Vec<A>) -> Result<T, UnpackError>
where T: RpcTransferFormat<A> {
    let mut data_src: &[u8] = &data;
    let mut caps_src = caps.into_iter();
    let value: T =
        RpcTransferFormat::<A>::unpack(&mut data_src, &mut caps_src, &UnpackConfig::default())?;
    if !data_src.is_empty() || caps_src.len() != 0 {
        return Err(UnpackError::TrailingData);
    }
    Ok(value)
}

/// Make `$t` an auxiliary item type: values of it are moved to the auxiliary
/// stream as-is, writing nothing to the data stream.
///
/// Implements `RpcTransferFormat<$t> for $t`.
/// Must be invoked in the crate defining `$t`, due to coherence rules.
#[macro_export]
macro_rules! impl_auxiliary {
    ($t:ty) => {
        impl $crate::RpcTransferFormat<$t> for $t {
            fn pack<D: $crate::io::PushData, X: $crate::io::PushAuxiliary<$t>>(
                self, _data: &mut D, auxiliary: &mut X,
            ) -> ::core::result::Result<(), $crate::error::PackError<Self>> {
                auxiliary
                    .push(self)
                    .map_err(|$crate::io::AuxiliaryFull(item)| {
                        $crate::error::PackError::new(
                            $crate::error::PackErrorKind::AuxiliaryFull,
                            item,
                        )
                    })
            }

            fn unpack<D: $crate::io::PullData, X: $crate::io::PullAuxiliary<$t>>(
                _data: &mut D, auxiliary: &mut X, _config: &$crate::UnpackConfig,
            ) -> ::core::result::Result<Self, $crate::error::UnpackError> {
                Ok(auxiliary.pull()?)
            }
        }
    };
}

/// Used by generated code
#[doc(hidden)]
pub mod __private {
    /// Bound for service method arguments passed by reference
    #[diagnostic::on_unimplemented(
        message = "service method argument `&{Self}` must be cloneable (`ToOwned`) to be sent",
        label = "borrowed arguments are sent as an owned copy",
        note = "values that can't be copied, like capabilities, must be passed by value: they are moved to the server"
    )]
    pub trait BorrowedArgument: alloc::borrow::ToOwned {}
    impl<T: ?Sized + alloc::borrow::ToOwned> BorrowedArgument for T {}

    pub const fn assert_borrowed_argument<T: ?Sized + BorrowedArgument>() {}
}
