#![no_std]
#![deny(unused_must_use)]

#[macro_use]
extern crate alloc;

// #[libd7::ipc::service]
// trait Routing {
//     /// Request a separate badge for a child
//     fn child(name: &str) -> Sender;
//     /// Register a path under the caller service.
//     fn register_port(name: &str, tx: &Sender);
//     /// Blocks until the requuired port is available
//     fn find_port(service: &str, port: &str) -> Sender;
// }

// let register = ipc::ReliableSubscription::<Registration>::exact("serviced/register").unwrap();

// netd     -> serviced:    register_port nic_connected
// netd     -> serviced:    register_port new_socket
// rtl8139  -> serviced:    find_port netd/nic_connected
// rtl8139  -> netd:        nic_connected channel
