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

use core::cell::RefCell;
use core::convert::TryInto;

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;
use alloc::{borrow::ToOwned, slice};
use hashbrown::{HashMap, HashSet};

use libd7::bootstrap::{self, BootstrapSend};
use libd7::d7abi::{CapPermissions, MintPermissions};
use libd7::ipc::{DeferredReply, PUBLIC_BADGE, Sender, protocols::ServiceDirectoryServerBuilder};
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

use d7_daemon_service_api::{ROUTING_LOOKUP, RoutingError, RoutingServerBuilder};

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

type FindReply = DeferredReply<Result<Sender, RoutingError>>;
type LookupReply = DeferredReply<Option<Sender>>;

/// A call waiting for a port: `Routing::find_port` or `ServiceDirectory::lookup`
enum Waiter {
    Find(FindReply),
    Lookup(LookupReply),
}
impl Waiter {
    fn reply(self, result: Result<Sender, RoutingError>) {
        match self {
            Self::Find(reply) => reply.reply(result),
            Self::Lookup(reply) => {
                if let Err(err) = &result {
                    log::warn!("Lookup failed: {:?}", err);
                }
                reply.reply(result.ok())
            },
        }
    }
}

/// Names in paths and of ports: non-empty, without `/`
fn valid_name(name: &str) -> bool {
    !name.is_empty() && !name.contains('/')
}

/// A service path, e.g. `driver_pci/rtl8139`
fn parse_path(service: &str) -> Option<Vec<ServiceName>> {
    service
        .split('/')
        .map(|name| valid_name(name).then(|| ServiceName(name.to_owned())))
        .collect()
}

/// A copy of a registered public sender, for a finder.
/// It can be passed on and copied, like the public sender itself.
fn copy_public(tx: &Sender) -> Result<Sender, RoutingError> {
    tx.duplicate(CapPermissions::TRANSFER | CapPermissions::DUPLICATE)
        .map_err(|code| {
            log::warn!("Copying a public sender failed: {:?}", code);
            RoutingError::NotPublic
        })
}

struct RoutingTree {
    // Badge to path segments
    service_path: HashMap<u64, Vec<ServiceName>>,
    /// Next free badge
    next_badge: u64,
    /// mappings from port paths (e.g. "netd/new_socket") to matching senders.
    /// These are public senders, and finders get copies of them.
    ports: HashMap<(Vec<ServiceName>, String), Sender>,
    /// Calls waiting for the port to be registered
    waiting: HashMap<(Vec<ServiceName>, String), Vec<Waiter>>,
    /// Routing senders not looked up yet, by badge (`ROUTING_LOOKUP`)
    routing_senders: HashMap<u64, Sender>,
    /// The receivers of the servers, only for minting senders: the handlers
    /// can't reach the servers. A service has the same badge in both.
    minters: Option<Minters>,
}

struct Minters {
    routing: Receiver,
    directory: Receiver,
}
impl RoutingTree {
    fn new() -> Self {
        Self {
            service_path: HashMap::new(),
            // Badges are minted here, not by the server, so they must
            // skip the public badge. The server's `make_client` isn't used.
            next_badge: PUBLIC_BADGE + 1,
            ports: HashMap::new(),
            waiting: HashMap::new(),
            routing_senders: HashMap::new(),
            minters: None,
        }
    }

    /// A new service at `path`, with a badge of its own.
    /// Returns its service directory sender; its routing sender is kept for its lookup.
    fn add_service(&mut self, path: Vec<ServiceName>) -> Result<Sender, RoutingError> {
        if self.service_path.values().any(|p| *p == path) {
            return Err(RoutingError::AlreadyRegistered);
        }
        let minters = self.minters.as_ref().expect("Set before adding services");
        let badge = self.next_badge;
        // Not duplicable: copies would share the badge, and get each other's replies
        let mint = |rx: &Receiver| {
            rx.mint(badge, MintPermissions::Transfer)
                .expect("TODO: handle capability exhaustion")
        };
        let directory_tx = mint(&minters.directory);
        let routing_tx = mint(&minters.routing);
        self.next_badge = badge.strict_add(1);
        self.service_path.insert(badge, path);
        self.routing_senders.insert(badge, routing_tx);
        Ok(directory_tx)
    }

    fn caller_path(&self, badge: u64) -> Result<&Vec<ServiceName>, RoutingError> {
        self.service_path.get(&badge).ok_or_else(|| {
            log::warn!("Routing call from unknown badge {}", badge);
            RoutingError::UnknownCaller
        })
    }

    fn child(&mut self, badge: u64, name: &str) -> Result<Sender, RoutingError> {
        if !valid_name(name) {
            return Err(RoutingError::InvalidName);
        }
        let mut path = self.caller_path(badge)?.clone();
        path.push(ServiceName(name.to_owned()));
        self.add_service(path)
    }

    fn register_port(&mut self, badge: u64, name: &str, tx: Sender) -> Result<(), RoutingError> {
        if !valid_name(name) {
            return Err(RoutingError::InvalidName);
        }
        let path = self.caller_path(badge)?.clone();
        self.register(path, name, tx)
    }

    /// Register a port at `path`, which doesn't have to be a service of the tree
    fn register(
        &mut self, path: Vec<ServiceName>, name: &str, tx: Sender,
    ) -> Result<(), RoutingError> {
        let key = (path, name.to_owned());
        if self.ports.contains_key(&key) {
            return Err(RoutingError::AlreadyRegistered);
        }
        // Finders get copies, so check that copying works before accepting it
        let first_copy = copy_public(&tx)?;

        let mut waiting = self.waiting.remove(&key).unwrap_or_default().into_iter();
        if let Some(reply) = waiting.next() {
            reply.reply(Ok(first_copy));
        }
        for reply in waiting {
            reply.reply(copy_public(&tx));
        }

        self.ports.insert(key, tx);
        Ok(())
    }

    /// `ServiceDirectory::lookup`: like `find_port`, with the arguments joined
    /// with `/`, e.g. `"netd/uplink"` or `"driver_pci/rtl8139/port"`
    ///
    /// [`ROUTING_LOOKUP`] gives the caller's own routing sender, only once:
    /// copies of it would share the badge.
    fn lookup(&mut self, badge: u64, name: &str, reply: LookupReply) {
        if name == ROUTING_LOOKUP {
            let tx = self.routing_senders.remove(&badge);
            if tx.is_none() {
                log::warn!(
                    "Routing sender of badge {} looked up again, or unknown",
                    badge
                );
            }
            reply.reply(tx);
            return;
        }
        let Some((service, port)) = name.rsplit_once('/') else {
            log::warn!("Lookup failed: {:?} has no port", name);
            reply.reply(None);
            return;
        };
        self.find(service, port, Waiter::Lookup(reply))
    }

    fn find_port(&mut self, service: &str, port: &str, reply: FindReply) {
        self.find(service, port, Waiter::Find(reply))
    }

    fn find(&mut self, service: &str, port: &str, reply: Waiter) {
        let Some(path) = parse_path(service) else {
            reply.reply(Err(RoutingError::InvalidName));
            return;
        };
        if !valid_name(port) {
            reply.reply(Err(RoutingError::InvalidName));
            return;
        }
        let key = (path, port.to_owned());
        match self.ports.get(&key) {
            Some(tx) => reply.reply(copy_public(tx)),
            None => self.waiting.entry(key).or_default().push(reply),
        }
    }
}

/// initrd's public sender, from init's service directory
fn initrd_public() -> Sender {
    bootstrap::srv_dir()
        .expect("No service directory from init")
        .lookup("initrd")
        .expect("call to lookup failed")
        .expect("initrd service not found")
}

fn fetch_initrd_file(path: &str) -> Option<Vec<u8>> {
    let client = d7_init_api::InitRDClient::connect_public(&initrd_public())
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
fn main() -> ! {
    println!("Service daemon starting");

    // Used by the handlers, which can't borrow mutably
    let tree = RefCell::new(RoutingTree::new());

    let routing_server = RoutingServerBuilder {
        child: Box::new(|badge, name: &str| tree.borrow_mut().child(badge, name)),
        register_port: Box::new(|badge, name: &str, tx| {
            tree.borrow_mut().register_port(badge, name, tx)
        }),
        find_port: Box::new(|service: &str, port: &str, reply| {
            tree.borrow_mut().find_port(service, port, reply)
        }),
    }
    .start();

    // Given to services as their service directory (bootstrap `srv_dir`)
    let directory_server = ServiceDirectoryServerBuilder {
        lookup: Box::new(|badge, name: &str, reply| tree.borrow_mut().lookup(badge, name, reply)),
    }
    .start();

    // Only for minting, so no permissions
    let minter = |rx: &Receiver| {
        rx.duplicate(CapPermissions::empty())
            .expect("Duplicating a server receiver failed")
    };
    tree.borrow_mut().minters = Some(Minters {
        routing: minter(routing_server.receiver()),
        directory: minter(directory_server.receiver()),
    });

    // initrd from init, as "init/initrd": services' directories are this one
    tree.borrow_mut()
        .register(
            vec![ServiceName("init".to_owned())],
            "initrd",
            initrd_public(),
        )
        .expect("Registering init/initrd failed");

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

        let directory_tx = tree
            .borrow_mut()
            .add_service(vec![def.name.clone()])
            .unwrap_or_else(|err| panic!("Service {} defined twice: {:?}", def.name, err));

        let mut bootstrap_data = BootstrapSend::default();
        bootstrap_data.srv_dir = Some(ipc::Transfer::Move(directory_tx));
        bootstrap_data.send(&bootstrap).expect("TODO");
    }

    // Serve requests
    loop {
        select! {
            one(routing_server.receiver()) => match routing_server.receiver().receive() {
                Ok((data, caps, badge)) => routing_server.on_message(data, caps, badge),
                Err(err) => log::warn!("Receiving routing call failed: {:?}", err),
            },
            one(directory_server.receiver()) => match directory_server.receiver().receive() {
                Ok((data, caps, badge)) => directory_server.on_message(data, caps, badge),
                Err(err) => log::warn!("Receiving directory call failed: {:?}", err),
            },
            error -> e => panic!("select failed: {:?}", e),
        }
    }
}
