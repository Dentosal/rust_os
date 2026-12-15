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
    PhysAddr, VirtAddr,
    bootstrap::BootstrapSend,
    capability::Capability,
    d7abi::{
        ipc::protocol::{ProcessTerminated, init::InitBootstrap, service::*},
        process::ProcessResult,
    },
    ipc::{self, Receiver, SendCapability, Sender},
    pinecone,
    process::{Process, ProcessId},
    select,
    syscall::{self, MemoryProtectionFlags, SyscallResult},
};

// HACK: hardcoded pages sizes, fix once mem_alloc is neater
pub const PAGE_SIZE_BYTES: u64 = 0x200_000;
pub const fn to_pages_round_up(bytes: u64) -> u64 {
    (bytes + (PAGE_SIZE_BYTES - 1)) / PAGE_SIZE_BYTES
}

#[unsafe(no_mangle)]
fn main() -> ! {
    // Custom bootstrap channel handling for init
    let initrd = unsafe {
        let bootstrap_channel = Receiver::from_cap_slot(0);
        let (data, caps) = bootstrap_channel.receive().unwrap();
        assert!(caps.is_empty());
        let info: InitBootstrap =
            pinecone::from_bytes(&data).expect("Invalid init bootstrap message");

        initrd::init(initrd::Info {
            start_addr: info.initrd_start,
            total_size: info.initrd_size,
        })
    };

    // Pass initrd resolution service to initrd
    // TODO: currently this just uses service directory directly; really we should
    //       have a service directory with this available as only service instead
    let (tx, rx) = syscall::ipc_make_mailbox().expect("Failed to create IPC channel");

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
            Ok((data, caps)) => {
                if caps.len() != 1 {
                    log::warn!("No capability received");
                    continue;
                }

                let Ok(name) = pinecone::from_bytes::<String>(&data) else {
                    log::warn!("Failed to parse input");
                    continue;
                };
                let Some(data) = initrd.read(&name) else {
                    log::warn!("Failed to read file {:?}", name);
                    continue;
                };

                // TODO: cache these?

                // TODO: change size when smaller pages work and when mem_alloc is neater
                let allocation = syscall::mem_alloc(
                    (to_pages_round_up(data.len() as u64) * PAGE_SIZE_BYTES) as usize,
                )
                .expect("Failed to allocate");

                let vp = VirtAddr::new(0x3100_0000_0000); // HACK

                unsafe {
                    syscall::mem_map(
                        &allocation,
                        vp,
                        MemoryProtectionFlags::READ | MemoryProtectionFlags::WRITE,
                    )
                    .expect("Failed to map");
                    vp.as_mut_ptr::<u8>().copy_from(data.as_ptr(), data.len());
                }

                unsafe {
                    syscall::ipc_send(
                        &Sender::from_cap_slot(caps[0].cap_slot()),
                        &(data.len() as u64).to_le_bytes(),
                        &[(SendCapability::Move, &allocation)],
                        true,
                    )
                    .expect("Failed to send back (TODO: do not crash on closed client)");
                }
            },
            Err(err) => {
                log::warn!("Failed to receive {:?}", err);
                continue;
            },
        };
    }
}
