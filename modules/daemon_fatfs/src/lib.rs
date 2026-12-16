#![no_std]
#![deny(unused_must_use)]

#[macro_use]
extern crate alloc;
extern crate libd7;

use alloc::boxed::Box;
use core::cell::RefCell;

use d7_daemon_service_api::{ROUTING_LOOKUP, RoutingClient};
use libd7::fs::ipc_protocol::{FilesystemServerBuilder, FsFileServerBuilder};
use libd7::d7abi::CapPermissions;
use libd7::{bootstrap, select};

mod cache;
mod cursor;
mod disk;
mod server;

use crate::cache::DiskAccess;
use crate::cursor::DiskCursor;
use crate::disk::Disk;
use crate::server::FsServer;

/// Sectors kept in the disk cache
const CACHE_SECTORS: usize = 64;

/// The drive with the filesystem
/// TODO: using hardcoded disk index for now, should scan all drives instead or read config?
const DRIVE: u8 = 1;

// TODO: cache entire files esp. executables

#[unsafe(no_mangle)]
fn main() -> ! {
    log::info!("daemon starting");

    // Storage backend. Waits until the driver is available.
    let access = DiskAccess::new(Disk::connect(DRIVE), CACHE_SECTORS);
    let fs = fatfs::FileSystem::new(DiskCursor::new(access), fatfs::FsOptions::new())
        .expect("Unable to open FAT filesystem");

    // The filesystem lives for the rest of the process.
    let fs: &'static server::Fs = Box::leak(Box::new(fs));

    // In a `RefCell`, as both servers use it, from this thread
    let state = RefCell::new(FsServer::new(fs));

    // All open files; the badge of the caller is the file id
    let files = FsFileServerBuilder {
        request: Box::new(|badge, request| {
            log::debug!("File {} request {:?}", badge, request);
            state.borrow_mut().file_event(badge, request)
        }),
    }
    .start();
    // Only for minting file senders, so no permissions
    let minter = files
        .receiver()
        .duplicate(CapPermissions::empty())
        .expect("Duplicating FsFile receiver failed");
    state.borrow_mut().set_file_minter(minter);

    // Filesystem-wide requests
    let filesystem = FilesystemServerBuilder {
        request: Box::new(|request| {
            log::debug!("Request {:?}", request);
            state.borrow_mut().fs_request(request)
        }),
    }
    .start();

    // Port "fatfsd/fs" for clients.
    // A public sender, as each user connects with it for a sender of its own.
    let routing = bootstrap::srv_dir()
        .expect("No service directory")
        .lookup(ROUTING_LOOKUP)
        .expect("call to lookup failed")
        .expect("Routing sender not available");
    let routing = RoutingClient::connect(routing).expect("Connecting to routing failed");
    routing
        .register_port("fs", filesystem.make_public_client())
        .expect("call to register_port failed")
        .expect("Registering port fs failed");

    log::info!("daemon running");

    loop {
        select! {
            one(filesystem.receiver()) => match filesystem.receiver().receive() {
                Ok((data, caps, badge)) => filesystem.on_message(data, caps, badge),
                Err(err) => log::warn!("Receiving from clients failed: {:?}", err),
            },
            one(files.receiver()) => match files.receiver().receive() {
                Ok((data, caps, badge)) => files.on_message(data, caps, badge),
                Err(err) => log::warn!("Receiving from files failed: {:?}", err),
            }
        };
    }
}
