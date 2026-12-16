//! Errors of RPC calls made with `#[libd7::ipc::service]` clients

use core::fmt;

use d7rpc::error::{PackErrorKind, UnpackError};

use crate::{ipc::Sender, syscall::SyscallErrorCode};

/// Why a call wasn't made
#[derive(Debug, Clone, Copy)]
pub enum NotSentKind {
    /// Setting up the reply channel failed
    Prepare(SyscallErrorCode),
    /// The arguments don't fit in a single message
    Pack(PackErrorKind),
    /// The kernel refused the message
    Send(SyscallErrorCode),
}

/// The call was made, but getting its reply failed
#[derive(Debug)]
pub enum ReplyError {
    Receive(SyscallErrorCode),
    Unpack(UnpackError),
}

/// A failed RPC call.
///
/// `R` is a tuple of the owned arguments of the method, in order.
/// Borrowed arguments (`&T`) are left out, as the caller still has them.
pub enum CallError<R> {
    /// The call wasn't made, so nothing was consumed: the owned arguments are given back
    NotSent { kind: NotSentKind, returned: R },
    /// The call was made, so the arguments were consumed by the server
    Reply(ReplyError),
}

impl<R> CallError<R> {
    /// The returned arguments, if the call wasn't made
    pub fn into_returned(self) -> Option<R> {
        match self {
            Self::NotSent { returned, .. } => Some(returned),
            Self::Reply(_) => None,
        }
    }
}

/// Doesn't require `R: Debug`, so that `expect` works for any arguments
impl<R> fmt::Debug for CallError<R> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotSent { kind, .. } => f
                .debug_struct("NotSent")
                .field("kind", kind)
                .finish_non_exhaustive(),
            Self::Reply(err) => f.debug_tuple("Reply").field(err).finish(),
        }
    }
}

#[derive(Debug, d7rpc::RpcTransferFormat)]
pub enum ProtocolInternalCall {
    RegisterReturn(Sender),
}
