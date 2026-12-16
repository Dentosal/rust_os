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
//! A future option is to push `SendCap<'a>` (move or copy) instead of
//! `RawCapability`, letting the packed type decide per capability, at the cost
//! of splitting this trait into separate pack and unpack halves.

#![no_std]

pub use d7rpc_derive::*;

extern crate alloc;

mod impls;

pub use impls::{pack_slice, pack_str};
pub mod error;
pub mod io;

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
    fn pack<D: PushData, X: PushAuxiliary<A>>(
        self, data: &mut D, auxiliary: &mut X,
    ) -> Result<(), PackError<A>>;

    /// Unpack from transfer
    ///
    /// Takes the sources by reference, so that composite types can unpack
    /// their fields one after another from the same message.
    fn unpack<D: PullData, X: PullAuxiliary<A>>(
        data: &mut D, auxiliary: &mut X, config: &UnpackConfig,
    ) -> Result<Self, UnpackError>;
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
            ) -> ::core::result::Result<(), $crate::error::PackError<$t>> {
                auxiliary.push(self)?;
                Ok(())
            }

            fn unpack<D: $crate::io::PullData, X: $crate::io::PullAuxiliary<$t>>(
                _data: &mut D, auxiliary: &mut X, _config: &$crate::UnpackConfig,
            ) -> ::core::result::Result<Self, $crate::error::UnpackError> {
                Ok(auxiliary.pull()?)
            }
        }
    };
}
