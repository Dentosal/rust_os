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
    let srv_dir = bootstrap::srv_dir().unwrap();
    let initrd = srv_dir
        .lookup("init/initrd")
        .expect("call to lookup failed")
        .expect("initrd service not found");
    let client = d7_init_api::InitRDClient::connect_public(&initrd)
        .expect("initrd connection failed"); // TODO: reuse client?

    let (len, cap) = client.read(path).expect("initrd messaging failed")?;
    let len = len as usize;

    let vp = VirtAddr::new(0x3000_0000_0000); // HACK
    unsafe {
        syscall::mem_map(&cap, vp, MemoryProtectionFlags::READ).unwrap();
        let contents = slice::from_raw_parts(vp.as_ptr::<u8>(), len).to_vec();
        syscall::mem_unmap(&cap).unwrap();
        Some(contents)
    }
}


#[unsafe(no_mangle)]
fn main() {
    syscall::debug_print("PCI driver starting");

    let s = fetch_initrd_file("pci_devices.json").unwrap();
    let config_devices: HashMap<String, ConfigDevice> = serde_json::from_slice(&s).unwrap();

    let devices = unsafe { d7pci::list_devices() };

    // For giving drivers service directories of their own
    let routing = bootstrap::srv_dir()
        .expect("No service directory")
        .lookup(d7_daemon_service_api::ROUTING_LOOKUP)
        .expect("call to lookup failed")
        .expect("Routing sender not available");
    let routing = d7_daemon_service_api::RoutingClient::connect(routing)
        .expect("Connecting to routing failed");
    // Drivers started per executable, for unique child names
    let mut started: HashMap<String, usize> = HashMap::new();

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

                // A service directory of its own, as a child of this one,
                // e.g. "driver_pci/driver_rtl8139", or "driver_pci/driver_rtl8139_1" for a second one
                let count = started.entry(driver.executable.clone()).or_insert(0);
                let child_name = match *count {
                    0 => driver.executable.clone(),
                    n => format!("{}_{}", driver.executable, n),
                };
                *count += 1;
                let srv_dir = routing
                    .child(&child_name)
                    .expect("call to child failed")
                    .unwrap_or_else(|err| panic!("Child {} not created: {:?}", child_name, err));

                let mut bootstrap_data = bootstrap::BootstrapSend::default();
                bootstrap_data.srv_dir = Some(ipc::Transfer::Move(srv_dir));
                bootstrap_data
                    .send(&bootstrap)
                    .expect("Failed to send bootstrap message to driver");

                mem::forget(process); // TODO: hand this over to serviced instead?
            }
        } else {
            println!("Ignoring unknown PCI device {}", vendor_and_id);
        }
    }
}
