//! Networking daemon
//!
//! TODO: route broadcast packets to correct interfaces
//! TOOD: react to ARP overlap
//! TOOD: offer APIs to query interfaces

#![no_std]
#![deny(unused_must_use)]

#[macro_use]
extern crate alloc;

#[macro_use]
extern crate libd7;

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU64, Ordering};
use hashbrown::HashMap;

use spin::RwLock;

use serde::{Deserialize, Serialize};

use d7_daemon_net_api::{NetworkServerBuilder, UplinkServerBuilder};
use d7_daemon_service_api::{ROUTING_LOOKUP, RoutingClient};
use libd7::{
    bootstrap,
    d7abi::CapPermissions,
    ipc::{
        Sender,
        protocols::NicSendClient,
    },
    net::{
        NetworkError, SocketId,
        d7net::*,
        tcp::socket_ipc_protocol::TcpSocketServerBuilder,
    },
    select,
};

mod arp_handler;
mod dhcp_client;
mod dns_resolver;
mod interface;
mod ports;
mod tcp_handler;

use self::dns_resolver::DnsResolver;
use self::interface::{Interface, InterfaceSettings};
use self::tcp_handler::TcpHandler;

#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize, Serialize)]
pub struct Driver {
    name: String,
    path: String,
}

/// Socket ids are the badges of the sockets' `TcpSocket` senders,
/// so they skip the public badge
static NEXT_SOCKET_ID: AtomicU64 = AtomicU64::new(libd7::ipc::PUBLIC_BADGE + 1);

fn new_socket_id() -> SocketId {
    SocketId::from_u64(NEXT_SOCKET_ID.fetch_add(1, Ordering::SeqCst))
}

struct NetState {
    pub interfaces: Vec<Interface>,
    pub arp_table: HashMap<Ipv4Addr, MacAddr>,
    pub udp_handlers:
        HashMap<SocketAddr, fn(&mut Self, ethernet::FrameHeader, ipv4::Header, udp::Packet)>,
}
impl NetState {
    pub fn new() -> Self {
        Self {
            interfaces: Vec::new(),
            arp_table: HashMap::new(),
            udp_handlers: HashMap::new(),
        }
    }

    /// Default interface for outbound packets, if any available
    pub fn default_send_interface(&self) -> Option<&Interface> {
        // TODO: when virtual interfaces are added, the first one might not be valid pick anymore
        // TODO: check that this interface is ready for sending
        self.interfaces.first()
    }

    pub fn interface(&self, mac_addr: MacAddr) -> Option<&Interface> {
        if mac_addr == MacAddr::BROADCAST {
            return self.interfaces.get(0);
        }
        self.interfaces
            .iter()
            .find(|intf| intf.mac_addr == mac_addr)
    }

    pub fn interface_mut(&mut self, mac_addr: MacAddr) -> Option<&mut Interface> {
        if mac_addr == MacAddr::BROADCAST {
            return self.interfaces.get_mut(0);
        }
        self.interfaces
            .iter_mut()
            .find(|intf| intf.mac_addr == mac_addr)
    }
}

/// Registered NICs, by MAC address.
/// Separate from `NET_STATE`, as frames are often sent while holding it:
/// this lock must not be held while taking other locks.
static NICS: spin::Mutex<Vec<(MacAddr, NicSendClient)>> = spin::Mutex::new(Vec::new());

/// Send an ethernet frame through the NIC of its source MAC address.
/// Failures are logged.
pub fn send_frame(frame: &[u8]) {
    if let Err(err) = try_send_frame(frame) {
        log::warn!("Sending a frame failed: {:?}", err);
    }
}

pub fn try_send_frame(frame: &[u8]) -> Result<(), NetworkError> {
    log::info!("Sending net frame {frame:?}");

    let src_mac = ethernet::Frame::from_bytes(frame).header.src_mac;
    let nics = NICS.lock();
    let (_, nic) = nics
        .iter()
        .find(|(mac, _)| *mac == src_mac)
        .ok_or(NetworkError::NoInterfaces)?;
    // TODO: if the NIC is blocked sending to netd with a full mailbox, this blocks forever
    nic.send(frame.to_vec()).map_err(|err| {
        log::warn!("Calling NIC {:?} failed: {:?}", src_mac, err);
        NetworkError::NoInterfaces
    })
}

/// A NIC registered through the uplink
fn register_nic(mac_addr: MacAddr, nic: Sender) {
    let nic = match NicSendClient::connect(nic) {
        Ok(nic) => nic,
        Err(err) => {
            log::warn!("Connecting to NIC {:?} failed: {:?}", mac_addr, err);
            return;
        },
    };
    {
        let mut nics = NICS.lock();
        if nics.iter().any(|(mac, _)| *mac == mac_addr) {
            log::warn!("NIC {:?} registered again, ignoring", mac_addr);
            return;
        }
        nics.push((mac_addr, nic));
    }

    println!("NIC registered {:?}", mac_addr);

    let mut net_state = NET_STATE.write();
    net_state.interfaces.push(Interface::new(mac_addr));
    let intf = net_state.interfaces.last_mut().expect("Pushed above");
    println!("intf {:?}", intf);
    intf.dhcp_client.send_discover();
}

pub fn on_packet(packet: &[u8]) {
    let frame = ethernet::Frame::from_bytes(&packet);

    log::trace!(
        "Received {:?} packet from {:?}",
        frame.header.ethertype,
        frame.header.src_mac
    );

    match frame.header.ethertype {
        EtherType::ARP => {
            let arp_packet = arp::Packet::from_bytes(&frame.payload);
            log::debug!("ARP: pckt {:?}", arp_packet);
            arp_handler::handle_arp_packet(&frame, &arp_packet);
            // The router's MAC address may be known now, so DNS requests can be sent
            DNS_RESOLVER.write().retry_waiting();
        },
        EtherType::Ipv4 => {
            let ip_packet = ipv4::Packet::from_bytes(&frame.payload);
            log::trace!("{:?}", ip_packet.header);

            match ip_packet.header.protocol {
                IpProtocol::TCP => {
                    let tcp_segment = tcp::Segment::from_bytes(&ip_packet.payload);
                    log::trace!("{:?}", tcp_segment);
                    let mut tcp_handler = TCP_HANDLER.write();
                    tcp_handler.handle_packet(ip_packet.header, tcp_segment);
                },
                IpProtocol::UDP => {
                    let udp_packet = udp::Packet::from_bytes(&ip_packet.payload);
                    println!("{:?}", udp_packet.header);

                    let addr_exact = SocketAddr::new(
                        IpAddr::V4(ip_packet.header.dst_ip),
                        udp_packet.header.dst_port,
                    );

                    let addr_any_ip = SocketAddr::new(
                        IpAddr::V4(Ipv4Addr::UNSPECIFIED),
                        udp_packet.header.dst_port,
                    );

                    let mut net_state = NET_STATE.write();
                    if let Some(handler) = net_state
                        .udp_handlers
                        .get(&addr_exact)
                        .or(net_state.udp_handlers.get(&addr_any_ip))
                    {
                        handler(&mut net_state, frame.header, ip_packet.header, udp_packet);
                        return;
                    } else {
                        println!("No UDP handlers assigned for {:?}", addr_exact);
                    }
                },
                _ => {},
            }
        },
        _ => {},
    }
}

lazy_static::lazy_static! {
    static ref NET_STATE: RwLock<NetState> = RwLock::new(NetState::new());
    static ref DNS_RESOLVER: RwLock<DnsResolver> = RwLock::new(DnsResolver::new());
    static ref TCP_HANDLER: RwLock<TcpHandler> = RwLock::new(TcpHandler::new());
}

#[unsafe(no_mangle)]
fn main() -> ! {
    println!("Network daemon starting");

    {
        let mut net_state = NET_STATE.write();

        fn handle_udp_dhcp(
            ns: &mut NetState, e: ethernet::FrameHeader, h: ipv4::Header, p: udp::Packet,
        ) {
            println!("{:?}", ns.interfaces);
            println!("{:?}", e.dst_mac);
            let intf = ns.interface_mut(e.dst_mac).unwrap();
            intf.on_dhcp_packet(e, h, p)
        }

        net_state.udp_handlers.insert(
            SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 68),
            handle_udp_dhcp,
        );

        fn handle_udp_dns(
            _: &mut NetState, _: ethernet::FrameHeader, _: ipv4::Header, p: udp::Packet,
        ) {
            let mut resolver = DNS_RESOLVER.write();
            resolver.on_packet(p)
        }

        net_state.udp_handlers.insert(
            SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), ports::FIXED_DNS_CLIENT),
            handle_udp_dns,
        );
    }

    // NICs register here, and deliver received packets
    let uplink = UplinkServerBuilder {
        register: Box::new(register_nic),
        received: Box::new(|packet: Vec<u8>| {
            log::info!("DEBUG netd: received {} bytes", packet.len()); // TODO: remove
            on_packet(&packet)
        }),
    }
    .start();

    // Clients
    let network = NetworkServerBuilder {
        current_mac: Box::new(|| {
            let net_state = NET_STATE.read();
            net_state.interfaces.first().map(|intf| intf.mac_addr)
        }),
        dns_resolve: Box::new(|name: &str, query_type, reply| {
            let mut dns_resolver = DNS_RESOLVER.write();
            dns_resolver.user_resolve(reply, (name.into(), query_type));
        }),
        new_socket_tcp: Box::new(|bind| {
            let mut tcp_handler = TCP_HANDLER.write();
            // TODO: ignoring bind ip parameter for now
            tcp_handler.new_user_socket(bind.0.port())
        }),
    }
    .start();

    // All TCP sockets; the badge of the caller is the socket id
    let tcp_sockets = TcpSocketServerBuilder {
        request: Box::new(|request, reply| {
            let socket_id = SocketId::from_u64(reply.badge());
            let mut tcp_handler = TCP_HANDLER.write();
            tcp_handler.user_request(socket_id, request, reply);
        }),
    }
    .start();
    // Only for minting socket senders, so no permissions
    let minter = tcp_sockets
        .receiver()
        .duplicate(CapPermissions::empty())
        .expect("Duplicating TcpSocket receiver failed");
    tcp_handler::set_socket_minter(minter);

    // Ports "netd/uplink" for NICs, and "netd/network" for clients.
    // Public senders, as each user connects with them for a sender of its own.
    let routing = bootstrap::srv_dir()
        .expect("No service directory")
        .lookup(ROUTING_LOOKUP)
        .expect("call to lookup failed")
        .expect("Routing sender not available");
    let routing = RoutingClient::connect(routing).expect("Connecting to routing failed");
    for (name, tx) in [
        ("uplink", uplink.make_public_client()),
        ("network", network.make_public_client()),
    ] {
        routing
            .register_port(name, tx)
            .expect("call to register_port failed")
            .unwrap_or_else(|err| panic!("Registering port {} failed: {:?}", name, err));
    }

    println!("netd running");

    loop {
        select! {
            one(uplink.receiver()) => match uplink.receiver().receive() {
                Ok((data, caps, badge)) => uplink.on_message(data, caps, badge),
                Err(err) => log::warn!("Receiving from uplink failed: {:?}", err),
            },
            one(network.receiver()) => match network.receiver().receive() {
                Ok((data, caps, badge)) => network.on_message(data, caps, badge),
                Err(err) => log::warn!("Receiving from clients failed: {:?}", err),
            },
            one(tcp_sockets.receiver()) => match tcp_sockets.receiver().receive() {
                Ok((data, caps, badge)) => tcp_sockets.on_message(data, caps, badge),
                Err(err) => log::warn!("Receiving from TCP sockets failed: {:?}", err),
            },
            error -> e => panic!("ERROR {:?}", e),
        };
    }
}
