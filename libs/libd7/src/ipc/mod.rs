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
impl !Send for Sender {}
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
impl !Send for Receiver {}
impl Capability for Receiver {
    fn cap_slot(&self) -> u32 {
        self.0.cap_slot()
    }
}
impl Receiver {
    pub unsafe fn from_cap_slot(cap_slot: u32) -> Self {
        Self(RawCapability::from_cap_slot(cap_slot))
    }

    pub fn receive(&self) -> SyscallResult<(u64, Vec<RawCapability>)> {
        let mut arr = [const { MaybeUninit::uninit() }; MAX_CAPABILITIES_PER_SEND];
        let (selector, count) = syscall::ipc_receive(self, &mut arr)?;
        assert!(
            count <= MAX_CAPABILITIES_PER_SEND,
            "Kernel returned too many capabilities"
        );
        let caps = arr[..count]
            .iter()
            // Safety: the kernel initialized the first `count` entries
            .map(|c| unsafe { c.assume_init_read() })
            .collect();
        Ok((selector, caps))
    }
}
