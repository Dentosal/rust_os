pub mod protocol;

pub const MAX_BYTES_PER_SEND: usize = 64 * 1024;
pub const MAX_CAPABILITIES_PER_SEND: usize = 64;
pub const MAX_CAPABILITIES_PER_SELECT: usize = 1024;
