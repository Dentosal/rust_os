//! Starts drivers for found PCI devices,
//! and then reponds to device queries

#![no_std]
#![deny(unused_must_use)]

#[macro_use]
extern crate alloc;

#[macro_use]
extern crate libd7;

use core::mem;

use alloc::borrow::ToOwned;
use alloc::string::String;
use alloc::vec::Vec;
use core::convert::TryInto;
use core::slice;

use hashbrown::HashMap;
use serde::Deserialize;

use libd7::{
    VirtAddr, bootstrap,
    d7abi::MemoryProtectionFlags,
    ipc::{self, SendCap},
    pinecone,
    process::Process,
    syscall,
};

#[derive(Debug, Deserialize)]
struct ConfigDevice {
    shortname: Option<String>,
    name: String,
    driver: Option<ConfigDeviceDriver>,
}

#[derive(Debug, Deserialize)]
struct ConfigDeviceDriver {
    from_initrd: bool,
    executable: String,
}

fn fetch_initrd_file(path: &str) -> Option<Vec<u8>> {
    todo!();

    //     let srv_dir = bootstrap::srv_dir().unwrap();
    // let initrd = srv_dir.lookup("initrd").expect("initrd service not found");
    // let client = d7_init_api::InitRDClient::connect(initrd);

    // let rx = syscall::ipc_make_mailbox().unwrap();
    // let tx = rx.mint(0).unwrap();
    // // TODO: service resolution here
    // let bd_srv_dir_tx = bootstrap::srv_dir().unwrap();
    // syscall::ipc_send(
    //     bd_srv_dir_tx,
    //     &pinecone::to_vec(path).unwrap(),
    //     [SendCap::moved(tx)],
    //     true,
    // )
    // .unwrap();
    // let (data, caps, badge) = rx.receive().unwrap();
    // let len = u64::from_le_bytes(data.try_into().unwrap());
    // if len == u64::MAX {
    //     // Marker for file not found
    //     return None;
    // }
    // let len = len as usize;

    // let vp = VirtAddr::new(0x3000_0000_0000); // HACK
    // unsafe {
    //     syscall::mem_map(&caps[0], vp, MemoryProtectionFlags::READ).unwrap();
    //     let contents = slice::from_raw_parts(vp.as_ptr::<u8>(), len).to_vec();
    //     syscall::mem_unmap(&caps[0]).unwrap();
    //     Some(contents)
    // }
}

#[unsafe(no_mangle)]
fn main() {
    syscall::debug_print("PCI driver starting");

    let s = fetch_initrd_file("pci_devices.json").unwrap();
    let config_devices: HashMap<String, ConfigDevice> = serde_json::from_slice(&s).unwrap();

    let devices = unsafe { d7pci::list_devices() };

    for device in &devices {
        let vendor_and_id = format!("{:x}:{:x}", device.vendor, device.id);

        if let Some(device_config) = config_devices.get(&vendor_and_id) {
            println!(
                "PCI device: {}/{:?} {} ({})",
                vendor_and_id,
                device.location,
                device_config.name,
                device_config
                    .driver
                    .as_ref()
                    .map(|d| d.executable.as_ref())
                    .unwrap_or("no driver")
            );
            if let Some(driver) = &device_config.driver {
                assert!(
                    driver.from_initrd,
                    "Non-initrd executables are not supported yet"
                );

                // TODO: this should be behind some layers of abstraction
                let Some(executable) = fetch_initrd_file(&driver.executable) else {
                    panic!("Executable not found (/initrd/{})", driver.executable);
                };
                let (process, bootstrap) =
                    syscall::exec(&executable, &[&serde_json::to_string(device).unwrap()])
                        .expect("Failed to start");

                // TODO bootstrap

                mem::forget(process); // TODO: hand this over to serviced instead?
            }
        } else {
            println!("Ignoring unknown PCI device {}", vendor_and_id);
        }
    }
}
