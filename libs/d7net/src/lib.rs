//! Panics on invalid data

#![cfg_attr(not(test), no_std)]
#![allow(clippy::vec_init_then_push)]

#[macro_use]
extern crate alloc;

mod checksum;
mod ethertype;
mod ip_protocol;
mod mac;

pub mod arp;
pub mod dhcp;
pub mod dns;
pub mod ethernet;
pub mod ipv4;
pub mod tcp;
pub mod udp;

pub mod builder;

pub use self::ethertype::EtherType;
pub use self::ip_protocol::IpProtocol;
pub use self::mac::MacAddr;

pub use core::net::*;

/// Parse an IPv4 address from a big-endian byte slice.
/// Panics if the slice is not exactly 4 bytes long.
pub fn ipv4_from_bytes(bytes: &[u8]) -> Ipv4Addr {
    let octets: [u8; 4] =
        core::convert::TryFrom::try_from(bytes).expect("IPv4 address must be 4 bytes");
    Ipv4Addr::from(octets)
}

/// Parse an IPv6 address from a big-endian byte slice.
/// Panics if the slice is not exactly 16 bytes long.
pub fn ipv6_from_bytes(bytes: &[u8]) -> Ipv6Addr {
    let octets: [u8; 16] =
        core::convert::TryFrom::try_from(bytes).expect("IPv6 address must be 16 bytes");
    Ipv6Addr::from(octets)
}
