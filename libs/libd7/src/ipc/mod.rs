pub use d7abi::ipc::*;
use d7abi::{CapPermissions, MintPermissions};

use alloc::vec::Vec;
use core::mem::MaybeUninit;

use crate::syscall::{SyscallErrorCode, SyscallResult};
use crate::{
    capability::{Capability, RawCapability},
    syscall,
};

pub mod protocols;
mod rpc_call;
mod rpc_server;
mod select;

pub use rpc_call::{
    CallError, ConnectError, NotSentKind, PUBLIC_BADGE, ProtocolInternalCall, ReplyError, RpcError,
};
pub use rpc_server::DeferredReply;
#[doc(hidden)]
pub use rpc_server::send_reply;

/// Define an RPC service: generates a server builder, server and clients
pub use d7rpc_api::service;

/// How a single capability is attached to a message.
///
/// Moving gives the capability away: the handle is owned by the `SendCap`,
/// and is released once the kernel accepts the message. Copying only borrows it.
pub enum SendCap<'a> {
    Move(RawCapability),
    Copy(&'a dyn Capability),
}
impl<'a> SendCap<'a> {
    /// Move the capability to the receiver
    pub fn moved(cap: impl Capability) -> Self {
        Self::Move(cap.into_raw())
    }

    /// Copy the capability to the receiver; requires the DUPLICATE permission
    pub fn copied(cap: &'a impl Capability) -> Self {
        Self::Copy(cap)
    }
}

/// Like [`SendCap`], but keeps the type of the capability.
/// Used where the receiver relies on the capability being of a certain type.
pub enum Transfer<'a, T: Capability> {
    Move(T),
    Copy(&'a T),
}
impl<'a, T: Capability> From<Transfer<'a, T>> for SendCap<'a> {
    fn from(t: Transfer<'a, T>) -> Self {
        match t {
            Transfer::Move(cap) => SendCap::moved(cap),
            Transfer::Copy(cap) => SendCap::copied(cap),
        }
    }
}

/// A failed send. Capabilities are only transferred if the send succeeds,
/// so the moved capabilities are given back to the caller.
#[derive(Debug)]
pub struct SendError {
    pub code: SyscallErrorCode,
    /// The capabilities that were to be moved, in their original order
    pub returned: Vec<RawCapability>,
}
impl From<SendError> for SyscallErrorCode {
    fn from(e: SendError) -> Self {
        e.code
    }
}

#[derive(Debug)]
pub struct Sender(RawCapability);
impl Capability for Sender {
    fn cap_slot(&self) -> u32 {
        self.0.cap_slot()
    }

    fn into_raw(self) -> RawCapability {
        self.0
    }

    fn from_raw(raw: RawCapability) -> Self {
        Self(raw)
    }
}
impl Sender {
    /// # Safety
    /// `cap_slot` must contain a sender capability, and no other handle may own it
    pub(crate) unsafe fn from_cap_slot(cap_slot: u32) -> Self {
        Self(unsafe { RawCapability::from_cap_slot(cap_slot) })
    }

    pub fn send<'a>(
        &self, data: &[u8], capabilities: impl IntoIterator<Item = SendCap<'a>>, blocking: bool,
    ) -> Result<(), SendError> {
        syscall::ipc_send(self, data, capabilities, blocking)
    }

    pub fn send_nocaps(&self, data: &[u8], blocking: bool) -> SyscallResult<()> {
        syscall::ipc_send_nocaps(self, data, blocking)
    }

    /// Another sender to the same mailbox, with the same badge.
    /// It has the permissions of this one that are in `permissions`.
    /// Requires the DUPLICATE permission.
    ///
    /// Sending on a sender needs no permissions, so `CapPermissions::empty()`
    /// gives a sender that can be used but not copied or passed on.
    pub fn duplicate(&self, permissions: CapPermissions) -> SyscallResult<Sender> {
        syscall::cap_duplicate(self, permissions.bits().into(), 0)
    }
}

/// Moved as its capability, in the auxiliary stream.
///
/// Unpacking trusts the peer that the capability is a sender: the kernel can't
/// be asked for a capability's type. A wrong type isn't unsafe, as the kernel
/// checks it on use: calls on it fail with `cap_type_unsupported`.
impl d7rpc::RpcTransferFormat<RawCapability> for Sender {
    fn pack<D: d7rpc::io::PushData, X: d7rpc::io::PushAuxiliary<RawCapability>>(
        self, data: &mut D, auxiliary: &mut X,
    ) -> Result<(), d7rpc::error::PackError<Self>> {
        self.into_raw()
            .pack(data, auxiliary)
            // The capability was taken from a sender just above
            .map_err(|err| err.map(Sender::from_raw))
    }

    fn unpack<D: d7rpc::io::PullData, X: d7rpc::io::PullAuxiliary<RawCapability>>(
        data: &mut D, auxiliary: &mut X, config: &d7rpc::UnpackConfig,
    ) -> Result<Self, d7rpc::error::UnpackError> {
        let raw = RawCapability::unpack(data, auxiliary, config)?;
        // Trusts the peer, see above
        Ok(Sender::from_raw(raw))
    }
}

#[derive(Debug)]
pub struct Receiver(RawCapability);
/// Not `Sync`: concurrent receivers on the same channel would
/// get messages in an unpredictable order. Use one receiver per thread.
impl !Sync for Receiver {}
impl Capability for Receiver {
    fn cap_slot(&self) -> u32 {
        self.0.cap_slot()
    }

    fn into_raw(self) -> RawCapability {
        self.0
    }

    fn from_raw(raw: RawCapability) -> Self {
        Self(raw)
    }
}
impl Receiver {
    /// # Safety
    /// `cap_slot` must contain a receiver capability, and no other handle may own it
    pub(crate) unsafe fn from_cap_slot(cap_slot: u32) -> Self {
        Self(unsafe { RawCapability::from_cap_slot(cap_slot) })
    }

    /// Create a new mailbox
    // No Default: this makes a system call, and panics on failure
    #[allow(clippy::new_without_default)]
    pub fn new() -> Self {
        syscall::ipc_make_mailbox().expect("Failed")
    }

    /// Receive a message (blocking), returning its data and capabilities
    pub fn receive(&self) -> SyscallResult<(Vec<u8>, Vec<RawCapability>, u64)> {
        // Max-size buffer on the stack, so that every message fits
        let mut buf = [0u8; MAX_BYTES_PER_SEND];
        let mut arr = [const { MaybeUninit::uninit() }; MAX_CAPABILITIES_PER_SEND];
        let (data_len, caps_len, badge) = syscall::ipc_receive(self, &mut buf, &mut arr)?;
        let caps = arr[..caps_len]
            .iter()
            // Safety: the kernel initialized the first `caps_len` entries
            .map(|c| unsafe { c.assume_init_read() })
            .collect();
        Ok((buf[..data_len].to_vec(), caps, badge))
    }

    pub fn mint(&self, badge: u64, permissions: MintPermissions) -> SyscallResult<Sender> {
        syscall::ipc_mint(self, badge, permissions)
    }

    /// Another receiver for the same mailbox.
    /// It has the permissions of this one that are in `permissions`.
    /// Requires the DUPLICATE permission.
    pub fn duplicate(&self, permissions: CapPermissions) -> SyscallResult<Receiver> {
        syscall::cap_duplicate(self, permissions.bits().into(), 0)
    }
}
