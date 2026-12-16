#![no_std]
#![deny(unused_must_use)]

extern crate alloc;

use alloc::vec::Vec;

/// Service directory path of the disk port
pub const DISK_PORT: &str = "driver_ata_pio/disk";

/// Sector size of all drives, in bytes
pub const SECTOR_SIZE: usize = 0x200;

/// Most sectors in one read or write, so that the data fits in a single message
pub const MAX_SECTORS_PER_CALL: u8 = 64;

/// Served by driver_ata_pio, used by filesystem daemons
#[libd7::ipc::service]
pub trait BlockDevice {
    /// Capacity of each drive, in sectors. Drives are indexed by position.
    fn drives() -> Vec<u64>;

    /// Read `count` sectors, starting from `sector`
    fn read(drive: u8, sector: u64, count: u8) -> Result<Vec<u8>, DiskError>;

    /// Write whole sectors, starting from `sector`
    fn write(drive: u8, sector: u64, data: Vec<u8>) -> Result<(), DiskError>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, d7rpc::RpcTransferFormat)]
pub enum DiskError {
    /// No drive with this index
    NoSuchDrive,
    /// The sectors are not all on the drive, or not addressable by the driver
    OutOfRange,
    /// Zero sectors, more than `MAX_SECTORS_PER_CALL`,
    /// or the data isn't a whole number of sectors
    InvalidLength,
}
