// Only x86_64 is supported. Elsewhere the crate is empty, e.g. for clippy on the host.
#![cfg(target_arch = "x86_64")]
#![no_std]
#![deny(unused_must_use)]

#[macro_use]
extern crate alloc;

#[macro_use]
extern crate libd7;

use alloc::boxed::Box;
use alloc::vec::Vec;
use core::cell::RefCell;

use d7_daemon_net_api::UplinkClient;
use libd7::env;
use libd7::ipc::protocols::NicSendServerBuilder;
use libd7::{bootstrap, select, syscall};

mod dma;
mod rtl8139;

/// netd's uplink, through the service directory.
/// Waits until netd has registered it.
fn connect_uplink() -> Option<UplinkClient> {
    let Some(srv_dir) = bootstrap::srv_dir() else {
        log::warn!("rtl: no service directory");
        return None;
    };
    let tx = match srv_dir.lookup("netd/uplink") {
        Ok(Some(tx)) => tx,
        Ok(None) => {
            log::warn!("rtl: netd uplink not found");
            return None;
        },
        Err(err) => {
            log::warn!("rtl: netd uplink lookup failed: {:?}", err);
            return None;
        },
    };
    match UplinkClient::connect_public(&tx) {
        Ok(uplink) => Some(uplink),
        Err(err) => {
            log::warn!("rtl: connecting to netd uplink failed: {:?}", err);
            None
        },
    }
}

#[unsafe(no_mangle)]
fn main() -> ! {
    syscall::debug_print("RTL8139 driver starting");

    // Get device info from arguments. This should really be passed in more elegantly.
    let device_info_json = env::args().next().unwrap();

    let pci_device: d7pci::Device = serde_json::from_str(device_info_json).unwrap();

    // Initialize the driver. In a `RefCell`, as both the IRQ handling
    // and the `NicSend` server use it, from this thread.
    let device = RefCell::new(unsafe { rtl8139::RTL8139::new(pci_device) });
    let mac_addr = device.borrow().mac_addr();

    // Subscribe to hardware events
    // TODO: dynamic IRQ detection (in kernel?)
    // TODO: device.irq vs 11 vs 17?
    let irq = syscall::irq_subscribe(11).unwrap();

    // Outgoing packets from netd
    let nic = NicSendServerBuilder {
        send: Box::new(|packet: Vec<u8>| {
            log::info!("DEBUG rtl: send request, {} bytes", packet.len()); // TODO: remove
            // Sending panics on these, and they come from another process
            if packet.len() > rtl8139::PACKET_SIZE_MAX {
                log::warn!("rtl: dropping a too large packet ({} bytes)", packet.len());
                return;
            }
            device.borrow_mut().send(&packet);
            log::info!("DEBUG rtl: sent to hardware"); // TODO: remove
        }),
    }
    .start();

    // Register with netd. Without it, received packets are dropped.
    let uplink = connect_uplink();
    if let Some(uplink) = &uplink {
        if let Err(err) = uplink.register(mac_addr, nic.make_client()) {
            log::warn!("rtl: registering with netd failed: {:?}", err);
        }
    }

    log::info!("DEBUG rtl: ready, uplink connected: {}", uplink.is_some()); // TODO: remove

    loop {
        select! {
            one(irq) => {
                let _ = irq.receive();

                let received_packets = device.borrow_mut().notify_irq();
                log::info!("DEBUG rtl: IRQ, {} packets received", received_packets.len()); // TODO: remove
                for packet in received_packets {
                    let Some(uplink) = &uplink else {
                        log::trace!("rtl: no uplink, dropping a packet");
                        continue;
                    };
                    if let Err(err) = uplink.received(packet) {
                        log::warn!("rtl: delivering a packet to netd failed: {:?}", err);
                    }
                }
            },
            one(nic.receiver()) => match nic.receiver().receive() {
                Ok((data, caps, badge)) => nic.on_message(data, caps, badge),
                Err(err) => log::warn!("rtl: receiving from netd failed: {:?}", err),
            }
        }
    }
}
