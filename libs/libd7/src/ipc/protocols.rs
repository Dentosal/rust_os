use alloc::vec::Vec;

use d7net::{MacAddr, dns};

use crate::{
    ipc::Sender,
    net::tcp::socket_ipc_protocol::{Bind, BindError},
};

#[crate::ipc::service]
pub trait ServiceDirectory {
    /// A sender to the named service. Deferred, as servers may wait
    /// for the service to become available, e.g. `"netd/uplink"` in serviced.
    /// The caller's badge identifies it, e.g. for entries that differ per caller.
    #[deferred]
    #[with_badge]
    fn lookup(name: &str) -> Option<Sender>;
}

/// Served by NIC drivers, used by netd
#[crate::ipc::service]
pub trait NicSend {
    /// Send an ethernet frame.
    /// TODO: use allocation type, so that the frame isn't copied
    fn send(packet: Vec<u8>);
}

/// Served by netd. Here instead of netd's API crate, as libd7's networking uses it.
#[crate::ipc::service]
pub trait Network {
    /// MAC address of the first interface, if any NICs are registered.
    /// TODO: proper ifconfig instead
    fn current_mac() -> Option<MacAddr>;

    /// Waits for the nameserver, so the reply is deferred
    #[deferred]
    fn dns_resolve(
        name: &str, query_type: dns::QueryType,
    ) -> Result<Vec<dns::QueryResult>, dns::NxDomain>;

    // TODO: UDP sockets
    // fn new_socket_udp() -> Sender;

    /// A new TCP socket, as a sender to netd's `TcpSocket` service
    fn new_socket_tcp(bind: Bind) -> Result<Sender, BindError>;
}
