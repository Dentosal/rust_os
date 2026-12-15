pub use d7abi::ipc::*;

use alloc::vec::Vec;
use core::mem::MaybeUninit;

use crate::syscall::SyscallResult;
use crate::{
    capability::{Capability, RawCapability},
    syscall,
};

mod select;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SendCapability {
    Move,
    Copy,
}

pub struct Sender(RawCapability);
impl Capability for Sender {
    fn cap_slot(&self) -> u32 {
        self.0.cap_slot()
    }
}
impl Sender {
    pub unsafe fn from_cap_slot(cap_slot: u32) -> Self {
        Self(RawCapability::from_cap_slot(cap_slot))
    }
}

pub struct Receiver(RawCapability);
/// Not `Sync`: concurrent receivers on the same channel would
/// get messages in an unpredictable order. Use one receiver per thread.
impl !Sync for Receiver {}
impl Capability for Receiver {
    fn cap_slot(&self) -> u32 {
        self.0.cap_slot()
    }
}
impl Receiver {
    pub unsafe fn from_cap_slot(cap_slot: u32) -> Self {
        Self(RawCapability::from_cap_slot(cap_slot))
    }

    /// Receive a message (blocking), returning its data and capabilities
    pub fn receive(&self) -> SyscallResult<(Vec<u8>, Vec<RawCapability>)> {
        // Max-size buffer on the stack, so that every message fits
        let mut buf = [0u8; MAX_BYTES_PER_SEND];
        let mut arr = [const { MaybeUninit::uninit() }; MAX_CAPABILITIES_PER_SEND];
        let (data_len, caps_len) = syscall::ipc_receive(self, &mut buf, &mut arr)?;
        let caps = arr[..caps_len]
            .iter()
            // Safety: the kernel initialized the first `caps_len` entries
            .map(|c| unsafe { c.assume_init_read() })
            .collect();
        Ok((buf[..data_len].to_vec(), caps))
    }
}
