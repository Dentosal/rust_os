//! Undoing a failed pack.
//!
//! [`RpcTransferFormat::pack`] consumes the value, but must give the whole
//! value back on failure, leaving the sinks as they were. Composite values do
//! this by unpacking their already-packed parts back out of the sinks:
//!
//! 1. Take a [`Mark`] before packing anything.
//! 2. Pack the parts in order. Each part restores itself on failure,
//!    so after a failure the sinks contain exactly the parts packed before it.
//! 3. On failure, [`restore`] unpacks those parts from everything written
//!    after the mark, and removes it from the sinks.
//! 4. Rebuild the value from the restored parts, the part returned in the
//!    error, and the parts not packed yet.
//!
//! Restoring unpacks data written by `pack` itself, so it can't fail unless
//! a `pack` and `unpack` implementation disagree: that's a bug, and panics.

use alloc::vec;

use crate::{
    RpcTransferFormat, UnpackConfig,
    error::UnpackError,
    io::{PushAuxiliary, PushData},
};

/// Positions in the sinks, to restore or rewind to
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mark {
    pub data: usize,
    pub auxiliary: usize,
}

impl Mark {
    pub fn new<A, D: PushData, X: PushAuxiliary<A>>(data: &D, auxiliary: &X) -> Self {
        Self {
            data: data.len(),
            auxiliary: auxiliary.len(),
        }
    }
}

/// Restoring unpacks only what `pack` wrote, so no allocation limit is needed
const RESTORE_CONFIG: UnpackConfig = UnpackConfig {
    allocation_limit: usize::MAX,
};

/// Unpack values written after `mark` with `f`, removing them from the sinks.
/// `f` must consume everything written after `mark`.
///
/// # Panics
/// If `f` fails or leaves something unconsumed: `pack` and `unpack` disagree.
pub fn restore<A, D: PushData, X: PushAuxiliary<A>, R>(
    mark: Mark, data: &mut D, auxiliary: &mut X,
    f: impl FnOnce(&mut &[u8], &mut vec::IntoIter<A>, &UnpackConfig) -> Result<R, UnpackError>,
) -> R {
    let mut aux_src = auxiliary.split_off(mark.auxiliary).into_iter();
    let mut data_src: &[u8] = &data.as_slice()[mark.data..];
    let value = match f(&mut data_src, &mut aux_src, &RESTORE_CONFIG) {
        Ok(value) => value,
        Err(err) => panic!(
            "Restoring a failed pack: unpack failed ({:?}): pack and unpack disagree",
            err
        ),
    };
    assert!(
        data_src.is_empty() && aux_src.len() == 0,
        "Restoring a failed pack: data left over: pack and unpack disagree"
    );
    data.truncate(mark.data);
    value
}

/// [`restore`] a single value of type `T`
pub fn restore_value<A, T: RpcTransferFormat<A>, D: PushData, X: PushAuxiliary<A>>(
    mark: Mark, data: &mut D, auxiliary: &mut X,
) -> T {
    restore(mark, data, auxiliary, |d, x, c| T::unpack(d, x, c))
}

/// Discard everything written after `mark`.
/// Auxiliary items are dropped: use only for items that are copies,
/// as for capabilities dropping deletes them.
pub fn rewind<A, D: PushData, X: PushAuxiliary<A>>(mark: Mark, data: &mut D, auxiliary: &mut X) {
    data.truncate(mark.data);
    drop(auxiliary.split_off(mark.auxiliary));
}
