//! Init service handles initrd serving and starting the actual service daemon

#![no_std]
#![deny(unused_must_use)]

#[macro_use]
extern crate alloc;

#[macro_use]
extern crate libd7;

mod initrd;

use alloc::borrow::ToOwned;
use alloc::string::String;
use alloc::vec::Vec;
use hashbrown::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

use libd7::{
    PhysAddr,
    bootstrap::BootstrapSend,
    d7abi::{
        ipc::protocol::{ProcessTerminated, service::*},
        process::ProcessResult,
    },
    ipc::{self, Receiver, SendCapability},
    process::{Process, ProcessId},
    select,
    syscall::{self, SyscallResult},
};

#[unsafe(no_mangle)]
fn main() -> ! {
    // Custom bootstrap channel handling for init
    let initrd = unsafe {
        let bootstrap_channel = Receiver::from_cap_slot(0);
        let (initrd_phys_addr, caps) = bootstrap_channel.receive().unwrap();
        assert!(caps.is_empty());
        let (initrd_total_size, caps) = bootstrap_channel.receive().unwrap();
        assert!(caps.is_empty());

        initrd::init(initrd::Info {
            start_addr: PhysAddr::new(initrd_phys_addr),
            total_size: initrd_total_size,
        })
    };

    // Create a minimal service directory that resolved initrd
    let (tx, rx) = syscall::ipc_make_channel().expect("Failed to create IPC channel");

    // Launch the primary serviced
    let serviced = initrd
        .read("serviced")
        .expect("serviced not found on initrd");

    let (_serviced_process, serviced_bootstrap) =
        syscall::exec(&serviced, &[]).expect("Failed to start serviced");

    let mut bootstrap = BootstrapSend::default();
    bootstrap.srv_dir = Some((SendCapability::Copy, &tx));
    bootstrap
        .send(&serviced_bootstrap)
        .expect("Failed to send bootstrap message to serviced");

    loop {
        match rx.receive() {
            Ok((selector, caps)) => {
                if caps.len() != 1 {
                    log::warn!("No return channel provided");
                    continue;
                }

                let name = str::from_utf8(&selector.to_le_bytes());
                let Some(data) = initrd.read(name) else {
                    log::warn!("Failed to receive {:?}", err);
                    continue;
                };

                // TODO: allocate some memory, copy the file to it, and send the capability to caller
                todo!()

            },
            Err(err) => {
                log::warn!("Failed to receive {:?}", err);
                continue;
            },
        };
    }
}
