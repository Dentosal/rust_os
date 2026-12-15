/// User-space capability handle
pub trait Capability {
    fn cap_slot(&self) -> u32;
}

#[repr(transparent)]
pub struct RawCapability {
    cap_slot: u32,
}
// Send + Sync: capability slots are process-wide, so a handle is valid in every
// thread of the process. Moving capabilities between processes is only possible
// with `ipc_send`, which is handled by the kernel.
impl Capability for RawCapability {
    fn cap_slot(&self) -> u32 {
        self.cap_slot
    }
}
impl RawCapability {
    /// # Safety
    /// `cap_slot` must contain a valid capability
    pub unsafe fn from_cap_slot(cap_slot: u32) -> Self {
        Self { cap_slot }
    }
}
