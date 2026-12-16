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

#[derive(Debug, TryFromPrimitive)]
#[repr(u64)]
pub enum MintPermissions {
    All = 0x00,
    Transfer = 0x01,
    TransferOnce = 0x02,
    None = 0x03,
}
