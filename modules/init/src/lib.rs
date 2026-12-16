//! Init service handles initrd serving and starting the actual service daemon

#![no_std]
#![deny(unused_must_use)]

#[macro_use]
extern crate alloc;

#[macro_use]
extern crate libd7;

mod initrd;

use alloc::string::String;
use alloc::vec::Vec;
use alloc::{borrow::ToOwned, boxed::Box};
use hashbrown::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

use libd7::{
    PhysAddr, VirtAddr,
    bootstrap::BootstrapSend,
    capability::{Capability, RawCapability},
    d7abi::{
        ipc::protocol::{ProcessTerminated, init::InitBootstrap, service::*},
        process::ProcessResult,
    },
    ipc::{self, Receiver, SendCap, Transfer, protocols::ServiceDirectoryServerBuilder},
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
        let bootstrap_channel = Receiver::from_raw(RawCapability::from_cap_slot(0));
        let (data, caps, _) = bootstrap_channel.receive().unwrap();
        assert!(caps.is_empty());
        let info: InitBootstrap =
            pinecone::from_bytes(&data).expect("Invalid init bootstrap message");

        initrd::init(initrd::Info {
            start_addr: info.initrd_start,
            total_size: info.initrd_size,
        })
    };

    let mut initrd_service = d7_init_api::InitRDServerBuilder {
        read: Box::new(|filename: &str| -> Option<(u64, RawCapability)> {
            let Some(data) = initrd.read(&filename) else {
                log::warn!("Failed to read file {:?}", filename);
                return None;
            };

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

            Some((data.len() as u64, allocation))
        }),
    }
    .start();

    let mut srvdir_service = ServiceDirectoryServerBuilder {
        lookup: Box::new(|_badge, name: &str, reply| {
            reply.reply(match name {
                // Public, so that serviced can share it as the "init/initrd" port
                "initrd" => Some(initrd_service.make_public_client()),
                _ => None,
            })
        }),
    }
    .start();

    // Launch the primary serviced
    let serviced = initrd
        .read("serviced")
        .expect("serviced not found on initrd");

    let (_serviced_process, serviced_bootstrap) =
        syscall::exec(&serviced, &[]).expect("Failed to start serviced");

    let mut bootstrap = BootstrapSend::default();
    bootstrap.srv_dir = Some(Transfer::Move(srvdir_service.make_client()));
    bootstrap
        .send(&serviced_bootstrap)
        .expect("Failed to send bootstrap message to serviced");

    loop {
        select! {
            one(srvdir_service.receiver()) => {
                match srvdir_service.receiver().receive() {
                    Ok((data, mut caps, badge)) => {
                        srvdir_service.on_message(data, caps, badge);
                    },
                    Err(err) => {
                        log::warn!("Failed to receive {:?}", err);
                    },
                };
            },
            one(initrd_service.receiver()) => {
                match initrd_service.receiver().receive() {
                    Ok((data, mut caps, badge)) => {
                        initrd_service.on_message(data, caps, badge);
                    },
                    Err(err) => {
                        log::warn!("Failed to receive {:?}", err);
                    },
                };
            }
        }
    }
}

// if caps.len() != 1 {
//     log::warn!("No capability received");
//     continue;
// }
// // Safety: the protocol requires the only capability to be the reply sender
// let reply = unsafe { Sender::from_raw(caps.pop().unwrap()) };

// let Ok(name) = pinecone::from_bytes::<String>(&data) else {
//     log::warn!("Failed to parse input");
//     continue;
// };
// let Some(data) = initrd.read(&name) else {
//     log::warn!("Failed to read file {:?}", name);
//     syscall::ipc_send_nocaps(
//         &reply,
//         &u64::MAX.to_le_bytes(), // Marker value
//         true,
//     )
//     .expect("Failed to send back (TODO: do not crash on closed client)");
//     continue;
// };

// // TODO: cache these?

// // TODO: change size when smaller pages work and when mem_alloc is neater
// let allocation = syscall::mem_alloc(
//     (to_pages_round_up(data.len() as u64) * PAGE_SIZE_BYTES) as usize,
// )
// .expect("Failed to allocate");

// let vp = VirtAddr::new(0x3100_0000_0000); // HACK

// unsafe {
//     syscall::mem_map(
//         &allocation,
//         vp,
//         MemoryProtectionFlags::READ | MemoryProtectionFlags::WRITE,
//     )
//     .expect("Failed to map");
//     vp.as_mut_ptr::<u8>().copy_from(data.as_ptr(), data.len());
// }

// syscall::ipc_send(
//     &reply,
//     &(data.len() as u64).to_le_bytes(),
//     [SendCap::moved(allocation)],
//     true,
// )
// .expect("Failed to send back (TODO: do not crash on closed client)");
