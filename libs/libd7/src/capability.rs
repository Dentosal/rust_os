/// User-space capability handle
pub trait Capability {
    fn cap_slot(&self) -> u32;
}

#[repr(transparent)]
pub struct RawCapability {
    cap_slot: u32,
}
impl !Send for RawCapability {}
impl Capability for RawCapability {
    fn cap_slot(&self) -> u32 {
        self.cap_slot
    }
}
impl RawCapability {
    /// # Safety
    /// `cap_slot` must contain a valid capability
    pub unsafe fn from_cap_slot(cap_slot: u32) -> Self {
        Self {cap_slot}
    }
}
