#![no_std]
#![deny(unused_must_use)]

use libd7::ipc::Sender;

#[macro_use]
extern crate alloc;

/// Service directory entry of the caller's own `Routing` sender.
/// Each service can look it up once, as the sender identifies the service.
pub const ROUTING_LOOKUP: &str = "serviced/routing";

/// Service routing by serviced.
///
/// Each service, and each child of one, has a badge of its own, which identifies
/// its path: the names from the root, e.g. `driver_pci/rtl8139`.
/// Services register ports under their own path, and others find them by the path.
///
/// Services get a service directory sender in their bootstrap. Looking up
/// [`ROUTING_LOOKUP`] there gives their `Routing` sender, and looking up
/// `"service/port"` is like `find_port`.
#[libd7::ipc::service]
pub trait Routing {
    /// A service directory sender for a child of the caller, e.g. a driver it starts,
    /// to be given to it in its bootstrap. Its path is the caller's path followed by `name`.
    #[with_badge]
    fn child(name: &str) -> Result<Sender, RoutingError>;

    /// Register a port under the caller's path.
    /// `tx` must be a public sender (`make_public_client`), as finders get copies of it.
    #[with_badge]
    fn register_port(name: &str, tx: Sender) -> Result<(), RoutingError>;

    /// A copy of the public sender of a port, e.g. `find_port("netd", "uplink")`.
    /// Waits until the port is registered.
    #[deferred]
    fn find_port(service: &str, port: &str) -> Result<Sender, RoutingError>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, d7rpc::RpcTransferFormat)]
pub enum RoutingError {
    /// The caller's badge isn't known. A serviced bug.
    UnknownCaller,
    /// Names must be non-empty, and not contain `/`
    InvalidName,
    /// The child or port exists already
    AlreadyRegistered,
    /// The registered sender can't be copied: it's not a public sender
    NotPublic,
}
