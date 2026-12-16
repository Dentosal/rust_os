use alloc::vec::Vec;

use libd7::net::d7net::*;
use libd7::{ipc::DeferredReply, random};

use crate::{NET_STATE, ports};

use d7_daemon_net_api::dns::*;

/// TODO: make configurable
const DEFAULT_NAMESERVERS: &[Ipv4Addr] = &[Ipv4Addr::new(1, 1, 1, 1), Ipv4Addr::new(1, 0, 0, 1)];

pub struct DnsResolver {
    servers: Vec<Ipv4Addr>,
    /// TODO: cache?
    /// TODO: timeout and retrying
    pending_requests: Vec<(u16, Query, DeferredReply<Answer>)>,
    /// Requests that couldn't be sent yet, e.g. before DHCP and ARP of the router
    /// TODO: timeout, so that these don't wait forever without a network
    waiting_for_network: Vec<(Query, DeferredReply<Answer>)>,
}

impl DnsResolver {
    pub fn new() -> Self {
        Self {
            servers: DEFAULT_NAMESERVERS.to_vec(),
            pending_requests: Vec::new(),
            waiting_for_network: Vec::new(),
        }
    }

    pub fn on_packet(&mut self, p: udp::Packet) {
        match dns::parse_reply(&p.payload) {
            Ok(reply) => {
                // Resolve user requests
                self.pending_requests
                    .extract_if(.., |(req_id, q, _)| {
                        (*req_id, &*q) == (reply.req_id, &reply.query)
                    })
                    .for_each(|(_, _, user_reply)| {
                        // Failures are logged; the caller may be gone
                        user_reply.reply(
                            reply
                                .records
                                .clone()
                                .map(|v| v.into_iter().map(|(_, _, c)| c).collect()),
                        );
                    });
            },
            Err(err) => log::warn!("DNS server replied with an error {:?}", err),
        }
    }

    pub fn user_resolve(&mut self, user_reply: DeferredReply<Answer>, query: Query) {
        log::debug!("Resolve {:?}", query);

        let req_id = u16::from_le_bytes(random::fast_arr());
        let r = try_send(
            self.servers[0],
            dns::make_question(req_id, &query.0, query.1),
        );

        match r {
            Ok(()) => {
                self.pending_requests.push((req_id, query, user_reply));
            },
            Err(SendError) => {
                log::debug!("Network not ready, DNS request waits");
                self.waiting_for_network.push((query, user_reply));
            },
        }
    }

    /// Retry requests waiting for the network.
    /// Must be called without holding `NET_STATE`.
    pub fn retry_waiting(&mut self) {
        for (query, user_reply) in core::mem::take(&mut self.waiting_for_network) {
            self.user_resolve(user_reply, query);
        }
    }
}

fn try_send(dst_ip: Ipv4Addr, payload: Vec<u8>) -> Result<(), SendError> {
    let (dst_mac, src_mac, src_ip) = {
        let net_state = NET_STATE.try_read().expect("NET_STATE locked");
        let intf = net_state.default_send_interface().ok_or(SendError)?;
        let router_ip = intf.settings.routers.first().ok_or(SendError)?;
        let router_mac = net_state.arp_table.get(router_ip).ok_or(SendError)?;
        let ip_addr = intf.settings.ipv4.ok_or(SendError)?;
        (*router_mac, intf.mac_addr, ip_addr)
    };

    let udp_payload =
        builder::ipv4_udp::Builder::new(src_ip, dst_ip, ports::FIXED_DNS_CLIENT, 53, payload);

    let ef = ethernet::Frame {
        header: ethernet::FrameHeader {
            dst_mac,
            src_mac,
            ethertype: EtherType::Ipv4,
        },
        payload: udp_payload.build(),
    };

    let mut packet = ef.to_bytes();
    while packet.len() < 64 {
        packet.push(0);
    }

    crate::try_send_frame(&packet).map_err(|_| SendError)
}

struct SendError;
