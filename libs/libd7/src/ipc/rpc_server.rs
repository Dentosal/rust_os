//! Replies of RPC servers made with `#[libd7::ipc::service]`

use core::marker::PhantomData;

use d7abi::CapPermissions;
use d7rpc::RpcTransferFormat;

use crate::{
    capability::RawCapability,
    ipc::{SendCap, Sender},
    syscall::SyscallResult,
};

/// Send `value` as the reply to a call. The reply is the bare packed value.
///
/// There's no error reply in the protocol yet, so failures are only logged,
/// and the client keeps waiting.
#[doc(hidden)]
pub fn send_reply<T: RpcTransferFormat<RawCapability>>(return_tx: &Sender, value: T) {
    let (data, caps) = match d7rpc::ipc_pack::<_, RawCapability>(value) {
        Ok(packed) => packed,
        Err(err) => {
            // TODO: tell the client; for now the value is dropped
            log::warn!("Failed to pack reply: {:?}", err.kind);
            return;
        },
    };
    if let Err(err) = return_tx.send(&data, caps.into_iter().map(SendCap::Move), true) {
        // TODO: the returned capabilities are dropped (deleted)
        log::warn!("Failed to send reply: {:?}", err.code);
    }
}

/// The reply to a call of a `#[deferred]` service method, to be sent later.
///
/// The client blocks until the reply is sent, so every `DeferredReply`
/// should be replied to. Dropping one leaves the client waiting forever,
/// as there's no error reply in the protocol yet; this is logged.
///
/// Holds its own copy of the client's return channel, so it stays usable
/// independently of the server.
#[must_use = "The client waits until this is replied to"]
pub struct DeferredReply<T> {
    /// `None` once replied
    return_tx: Option<Sender>,
    /// Badge of the calling client
    badge: u64,
    /// `fn(T)`, so that `T` doesn't affect auto traits: this only sends a `T`
    _value: PhantomData<fn(T)>,
}

impl<T: RpcTransferFormat<RawCapability>> DeferredReply<T> {
    /// Copies the client's return channel, which requires the DUPLICATE
    /// permission on it. The copy has no permissions, so it can't leave this process.
    #[doc(hidden)]
    pub fn new(return_tx: &Sender, badge: u64) -> SyscallResult<Self> {
        Ok(Self {
            return_tx: Some(return_tx.duplicate(CapPermissions::empty())?),
            badge,
            _value: PhantomData,
        })
    }

    /// Badge of the calling client
    pub fn badge(&self) -> u64 {
        self.badge
    }

    /// Send the reply. Failures are logged, see [`send_reply`].
    pub fn reply(mut self, value: T) {
        let return_tx = self.return_tx.take().expect("Replied only once");
        send_reply(&return_tx, value);
    }
}

impl<T> Drop for DeferredReply<T> {
    fn drop(&mut self) {
        if self.return_tx.is_some() {
            log::warn!(
                "DeferredReply for client {} dropped without replying: the client waits forever",
                self.badge
            );
        }
    }
}

impl<T> core::fmt::Debug for DeferredReply<T> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("DeferredReply")
            .field("badge", &self.badge)
            .finish_non_exhaustive()
    }
}
