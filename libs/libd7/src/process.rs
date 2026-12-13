pub use d7abi::process::{ProcessId, ProcessResult};

use crate::{
    ipc,
    capability::Capability,
    capability::RawCapability,
    syscall::{self, SyscallResult},
};

/// A safe wrapper for a process control capability
pub struct Process(RawCapability);
impl !Send for Process {}
impl Capability for Process {
    fn cap_slot(&self) -> u32 {
        self.0.cap_slot()
    }
}
impl Process {
    pub unsafe fn from_cap_slot(cap_slot: u32) -> Self {
        Self(RawCapability::from_cap_slot(cap_slot))
    }

    pub fn pid(&self) -> ProcessId {
        todo!()
    }
}
