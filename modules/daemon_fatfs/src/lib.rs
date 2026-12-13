#![no_std]
#![deny(unused_must_use)]

#[macro_use]
extern crate alloc;
extern crate libd7;

use alloc::boxed::Box;
use alloc::vec::Vec;

use libd7::fs::ipc_protocol as proto;
use libd7::ipc::{self, InternalSubscription};
use libd7::select;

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

// TODO: cache entire files esp. executables

#[unsafe(no_mangle)]
fn main() -> ! {
    log::info!("daemon starting");

    // Storage backends
    // TODO: backend registers to us, instead of active waiting
    libd7::service::wait_for_one("driver_ata_pio");

    // TODO: using hardcoded disk index for now, should scan all drives instead or read config?
    let access = DiskAccess::new(
        Disk {
            sector_size: 0x200,
            read: |sector: u64| -> Vec<u8> {
                ipc::request("ata_pio/drive/1/read", (sector, 1u8)).expect("ata read")
            },
            write: |sector: u64, data: Vec<u8>| {
                ipc::deliver("ata_pio/drive/1/write", &(sector, data)).expect("ata write")
            },
        },
        CACHE_SECTORS,
    );
    let fs = fatfs::FileSystem::new(DiskCursor::new(access), fatfs::FsOptions::new())
        .expect("Unable to open FAT filesystem");

    // The filesystem lives for the rest of the process.
    let fs: &'static server::Fs = Box::leak(Box::new(fs));

    let mut state = FsServer::new(fs);

    // Subscribe to client requests
    let server: ipc::Server<proto::Request, Result<proto::Reply, proto::Error>> =
        ipc::Server::exact(proto::FS_TOPIC).unwrap();

    // Inform serviced that we are running.
    libd7::service::register("fatfsd", false);

    log::info!("daemon running");

    loop {
        let (file_ids, file_subs): (Vec<_>, Vec<_>) = state
            .open_files()
            .map(|(id, sub)| (id, sub.sub_id()))
            .unzip();

        select! {
            any(file_subs) -> i => state.file_event(file_ids[i]),
            one(server) => {
                let (reply_ctx, request) = server.receive().unwrap();
                log::debug!("Request {:?}", request);
                let reply = state.fs_request(request);
                if let Err(err) = reply_ctx.reply(reply) {
                    log::warn!("Unable to reply to client: {:?}", err);
                }
            }
        };
    }
}
