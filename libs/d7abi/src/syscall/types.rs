use bitflags::bitflags;
use num_enum::TryFromPrimitive;

bitflags! {
    #[derive(Debug, Clone, Copy, PartialEq)]
    pub struct MemoryProtectionFlags: u8 {
        const READ      = (1 << 0);
        const WRITE     = (1 << 1);
        const EXECUTE   = (1 << 2);
    }
}

bitflags! {
    /// Permissions any capability can have.
    /// Used as the generic permission mask of `cap_duplicate`.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct CapPermissions: u8 {
        /// Can make copies
        const DUPLICATE     = (1 << 0);
        /// Can send over IPC
        const TRANSFER      = (1 << 1);
        /// Can send over IPC only once
        const TRANSFER_ONCE = (1 << 2);
    }
}

#[derive(Debug, TryFromPrimitive)]
#[repr(u64)]
pub enum MintPermissions {
    All = 0x00,
    Transfer = 0x01,
    TransferOnce = 0x02,
    None = 0x03,
}
