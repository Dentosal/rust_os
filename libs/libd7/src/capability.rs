use core::mem;

use crate::syscall;

/// User-space capability handle.
///
/// A handle owns its capability slot: dropping it deletes the capability.
/// Ownership is transferred with [`Capability::into_raw`] and the typed
/// `from_raw` constructors, never by creating a second handle for the same slot.
pub trait Capability {
    fn cap_slot(&self) -> u32;

    /// Give up the typed wrapper, keeping ownership of the capability
    fn into_raw(self) -> RawCapability
    where Self: Sized;

    /// Obtain a typed Capability. Note that this doesn't actually verify the type (yet).
    fn from_raw(raw: RawCapability) -> Self
    where Self: Sized;
}

#[derive(Debug)]
#[repr(transparent)]
#[must_use = "Dropping causes the capability to be deleted"]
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

    fn into_raw(self) -> RawCapability {
        self
    }

    fn from_raw(raw: RawCapability) -> Self {
        raw
    }
}
impl RawCapability {
    /// # Safety
    /// `cap_slot` must contain a valid capability, and no other handle may own it
    pub unsafe fn from_cap_slot(cap_slot: u32) -> Self {
        Self { cap_slot }
    }

    /// Release ownership without deleting the capability, returning its slot.
    /// Used once the kernel has taken the capability, e.g. after moving it with `ipc_send`.
    pub fn into_slot(self) -> u32 {
        let slot = self.cap_slot;
        mem::forget(self);
        slot
    }
}
impl Drop for RawCapability {
    fn drop(&mut self) {
        if let Err(err) = unsafe { syscall::cap_delete_raw(self.cap_slot) } {
            panic!(
                "Deleting capability slot {} failed ({:?}): the slot was aliased, or moved without releasing the handle",
                self.cap_slot, err
            );
        }
    }
}

// Capabilities are the auxiliary items of RPC messages
d7rpc::impl_auxiliary!(RawCapability);
