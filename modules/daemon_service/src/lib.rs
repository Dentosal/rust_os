//! Provides the following functionality:
//! * Starts services on startup
//! * Service status annoncements
//! * Service running status queries
//! * Service registration/discovery

#![no_std]
#![deny(unused_must_use)]

#[macro_use]
extern crate alloc;

#[macro_use]
extern crate libd7;

use core::convert::TryInto;

use alloc::string::String;
use alloc::vec::Vec;
use alloc::{borrow::ToOwned, slice};
use hashbrown::{HashMap, HashSet};

use libd7::bootstrap;
use libd7::d7abi::MintPermissions;
use libd7::ipc::Sender;
use serde::{Deserialize, Serialize};

use libd7::{
    VirtAddr,
    d7abi::{
        MemoryProtectionFlags,
        ipc::protocol::{ProcessTerminated, service::*},
        process::ProcessResult,
    },
    ipc::{self, Receiver, SendCap},
    pinecone,
    process::{Process, ProcessId},
    select,
    syscall::{self, SyscallResult},
};

/// Analogous to systemd service files
#[derive(Debug, Clone, Deserialize, Serialize)]
struct ServiceDefinition {
    /// Name of the service
    name: ServiceName,
    /// A (short) description of the service
    description: Option<String>,
    /// Executable points to initrd
    from_initrd: bool,
    /// Absolute path to the executable
    executable: String,
}

struct RoutingTree {
    // Badge to path segments
    service_path: HashMap<u64, Vec<ServiceName>>,
    /// Next free badge
    next_badge: u64,
    /// mappings from port paths (e.g. "netd/new_socket") to matching senders
    ports: HashMap<(Vec<ServiceName>, String), Sender>,
}

fn fetch_initrd_file(path: &str) -> Option<Vec<u8>> {
    let srv_dir = bootstrap::srv_dir().unwrap();
    let initrd = srv_dir
        .lookup("initrd")
        .expect("call to lookup failed")
        .expect("initrd service not found");
    let client = d7_init_api::InitRDClient::connect(initrd).expect("initrd connection failed"); // TODO: reuse client?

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
fn main() -> ! {
    println!("Service daemon starting");

    // Prepare mailbox
    let mailbox = syscall::ipc_make_mailbox().unwrap();
    let mut tree = RoutingTree {
        service_path: HashMap::new(),
        next_badge: 0,
        ports: HashMap::new(),
    };

    // Start initial services
    let contents =
        fetch_initrd_file("startup_services.json").expect("startup_services.json not found");
    let definitions: Vec<ServiceDefinition> = serde_json::from_slice(&contents).unwrap();

    for def in definitions {
        assert!(def.from_initrd, "Non-initrd files not supported yet");

        let Some(executable) = fetch_initrd_file(&def.executable) else {
            panic!(
                "Executable for {} not found (/initrd/{})",
                def.name, def.executable
            );
        };
        let (process, bootstrap) = syscall::exec(&executable, &[]).expect("Failed to start");

        let badge = tree.next_badge;
        tree.next_badge = tree.next_badge.strict_add(1);

        let tx = mailbox.mint(badge, MintPermissions::All).unwrap();
        tree.service_path.insert(badge, vec![def.name]);
    }

    // Serve requests
    loop {
        let (msg, caps, badge) = mailbox.receive().expect("TODO");
        todo!();
    }
}
