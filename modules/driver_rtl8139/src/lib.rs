#![no_std]
#![allow(unused_imports, dead_code)]
#![deny(unused_must_use)]

#[macro_use]
extern crate alloc;

#[macro_use]
extern crate libd7;

use alloc::vec::Vec;
use hashbrown::HashMap;

use libd7::env;
use libd7::net::d7net::MacAddr;
use libd7::{ipc, process::ProcessId, select, syscall};

mod dma;
mod rtl8139;

#[unsafe(no_mangle)]
fn main() -> ! {
    syscall::debug_print("RTL8139 driver starting");

    // Get device info from arguments. This should really be passed in more elegantly.
    let device_info_json = env::args().next().unwrap();

    let pci_device: d7pci::Device = serde_json::from_str(&device_info_json).unwrap();

    // Initialize the driver
    let mut device = unsafe { rtl8139::RTL8139::new(pci_device) };

    // Subscribe to hardware events
    // TODO: dynamic IRQ detection (in kernel?)
    // TODO: device.irq vs 11 vs 17?
    let irq = syscall::irq_subscribe(11).unwrap();

    // Subscribe to client requests
    // let get_mac: ipc::Server<(), MacAddr> = ipc::Server::exact("nic/rtl8139/mac").unwrap();
    // let send = ipc::UnreliableSubscription::<Vec<u8>>::exact("nic/send").unwrap();

    log::debug!("rtl Ready");

    loop {
        select! {
            one(irq) => {
                log::debug!("rtl: IRQ NOTIFY");
                let received_packets = device.notify_irq();
                for packet in received_packets {
                    // ipc::deliver("netd/received", &packet).unwrap();
                    todo!("recv");
                }
            }
            // one(get_mac) => get_mac.handle(|()| Ok(device.mac_addr())).unwrap(),
            // one(send) => {
            //     let packet: Vec<u8> = send.receive().unwrap();
            //     log::debug!("rtl: SEND PKT");
            //     device.send(&packet);
            // }
        }
    }
}
