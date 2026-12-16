// Only x86_64 is supported. Elsewhere the crate is empty, e.g. for clippy on the host.
#![cfg(target_arch = "x86_64")]
#![no_std]
#![allow(unused_imports, dead_code)]
#![deny(unused_must_use)]
#![allow(clippy::needless_range_loop)]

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

mod ne2k;

/// netd's uplink, through the service directory.
/// Waits until netd has registered it.
fn connect_uplink() -> Option<UplinkClient> {
    let Some(srv_dir) = bootstrap::srv_dir() else {
        log::warn!("ne2k: no service directory");
        return None;
    };
    let tx = match srv_dir.lookup("netd/uplink") {
        Ok(Some(tx)) => tx,
        Ok(None) => {
            log::warn!("ne2k: netd uplink not found");
            return None;
        },
        Err(err) => {
            log::warn!("ne2k: netd uplink lookup failed: {:?}", err);
            return None;
        },
    };
    match UplinkClient::connect_public(&tx) {
        Ok(uplink) => Some(uplink),
        Err(err) => {
            log::warn!("ne2k: connecting to netd uplink failed: {:?}", err);
            None
        },
    }
}

/// Process received packets by forwarding them to netd
fn deliver_received(uplink: &Option<UplinkClient>, packets: Vec<Vec<u8>>) {
    for packet in packets {
        let Some(uplink) = uplink else {
            log::trace!("ne2k: no uplink, dropping a packet");
            continue;
        };
        if let Err(err) = uplink.received(packet) {
            log::warn!("ne2k: delivering a packet to netd failed: {:?}", err);
        }
    }
}

#[unsafe(no_mangle)]
fn main() -> ! {
    syscall::debug_print("Ne2k driver starting");

    // Get device info from arguments. This should really be passed in more elegantly.
    let device_info_json = env::args().next().unwrap();

    let pci_device: d7pci::Device = serde_json::from_str(device_info_json).unwrap();

    // Initialize the driver. In a `RefCell`, as both the IRQ handling
    // and the `NicSend` server use it, from this thread.
    let device = RefCell::new(unsafe { ne2k::Ne2k::new(pci_device) });
    let mac_addr = device.borrow().mac_addr();
    let pci_irq = device.borrow().irq;

    // Subscribe to hardware events
    // TODO: dynamic IRQ detection (in kernel?)
    // The PCI interrupt line is the legacy PIC one, and with the IOAPIC
    // the device shows up on 17 (at least on Bochs), so listen to both.
    // If they're the same, handling the IRQ twice is harmless.
    let irq1 = syscall::irq_subscribe(17).unwrap();
    let irq2 = syscall::irq_subscribe(pci_irq).unwrap();

    // Outgoing packets from netd
    let nic = NicSendServerBuilder {
        send: Box::new(|packet: Vec<u8>| {
            // Sending panics on these, and they come from another process
            if packet.len() > ne2k::PACKET_SIZE_MAX {
                log::warn!("ne2k: dropping a too large packet ({} bytes)", packet.len());
                return;
            }
            device.borrow_mut().send(&packet);
        }),
    }
    .start();

    // Register with netd. Without it, received packets are dropped.
    let uplink = connect_uplink();
    if let Some(uplink) = &uplink {
        if let Err(err) = uplink.register(mac_addr, nic.make_client()) {
            log::warn!("ne2k: registering with netd failed: {:?}", err);
        }
    }

    log::info!("ne2k: ready, uplink connected: {}", uplink.is_some());

    loop {
        select! {
            one(irq1) => {
                let _ = irq1.receive();
                deliver_received(&uplink, device.borrow_mut().notify_irq());
            },
            one(irq2) => {
                let _ = irq2.receive();
                deliver_received(&uplink, device.borrow_mut().notify_irq());
            },
            one(nic.receiver()) => match nic.receiver().receive() {
                Ok((data, caps, badge)) => nic.on_message(data, caps, badge),
                Err(err) => log::warn!("ne2k: receiving from netd failed: {:?}", err),
            }
        }
    }
}
