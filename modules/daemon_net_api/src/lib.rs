#![no_std]
#![deny(unused_must_use)]

extern crate alloc;

use alloc::vec::Vec;

use libd7::{ipc::Sender, net::d7net::MacAddr};

pub mod dns;

/// netd's client API. In libd7, as libd7's networking uses it.
pub use libd7::ipc::protocols::{
    NetworkClient, NetworkLazyClient, NetworkServer, NetworkServerBuilder,
};

/// Served by netd, used by NIC drivers
#[libd7::ipc::service]
pub trait Uplink {
    /// NICs register with this. `nic` is a sender to the NIC's `NicSend` service.
    fn register(mac: MacAddr, nic: Sender);
    /// A registered NIC calls this on an incoming packet.
    /// TODO: change it so that the reads occur directly to allocations
    fn received(packet: Vec<u8>);
}
