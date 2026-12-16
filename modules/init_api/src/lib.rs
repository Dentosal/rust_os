#![no_std]
#![deny(unused_must_use)]

use libd7::capability::RawCapability;

extern crate alloc;

#[libd7::ipc::service]
pub trait InitRD {
    // TODO: read-only memory allocation capability instead
    fn read(filename: &str) -> Option<(u64, RawCapability)>;
}
