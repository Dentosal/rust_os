pub use d7abi::process::{ProcessId, ProcessResult};

use core::fmt;

use crate::{
    capability::{Capability, RawCapability},
    syscall::{self, SyscallResult},
};

/// A safe wrapper for a process control capability
pub struct Process {
    raw: RawCapability,
    /// Process ids never change, so the id is only queried once
    cached_pid: spin::Once<ProcessId>,
}
impl Capability for Process {
    fn cap_slot(&self) -> u32 {
        self.raw.cap_slot()
    }

    fn into_raw(self) -> RawCapability {
        self.raw
    }
}
impl Process {
    /// # Safety
    /// `raw` must be a process capability
    pub unsafe fn from_raw(raw: RawCapability) -> Self {
        Self {
            raw,
            cached_pid: spin::Once::new(),
        }
    }

    /// # Safety
    /// `cap_slot` must contain a process capability, and no other handle may own it
    pub(crate) unsafe fn from_cap_slot(cap_slot: u32) -> Self {
        unsafe { Self::from_raw(RawCapability::from_cap_slot(cap_slot)) }
    }

    /// Process id of the process, queried from the kernel on first use
    pub fn try_pid(&self) -> SyscallResult<ProcessId> {
        if let Some(pid) = self.cached_pid.get() {
            return Ok(*pid);
        }
        let pid = syscall::get_pid(self)?;
        Ok(*self.cached_pid.call_once(|| pid))
    }

    /// Process id of the process, queried from the kernel on first use
    pub fn pid(&self) -> ProcessId {
        self.try_pid().expect("Failed to get process id")
    }
}
impl fmt::Debug for Process {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut d = f.debug_struct("Process");
        d.field("cap_slot", &self.cap_slot());
        match self.try_pid() {
            Ok(pid) => d.field("pid", &pid.as_u64()),
            Err(err) => d.field("pid", &err),
        };
        d.finish()
    }
}
