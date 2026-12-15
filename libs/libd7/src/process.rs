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
}
impl Process {
    pub unsafe fn from_cap_slot(cap_slot: u32) -> Self {
        Self {
            raw: unsafe { RawCapability::from_cap_slot(cap_slot) },
            cached_pid: spin::Once::new(),
        }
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
