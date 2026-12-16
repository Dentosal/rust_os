// Only x86_64 is supported. Elsewhere the crate is empty, e.g. for clippy on the host.
#![cfg(target_arch = "x86_64")]
#![no_std]
#![deny(unused_must_use)]
#![allow(clippy::needless_range_loop)]

extern crate alloc;

extern crate libd7;

use alloc::boxed::Box;
use alloc::vec::Vec;

use d7_daemon_service_api::{ROUTING_LOOKUP, RoutingClient};
use d7_driver_ata_pio_api::{
    BlockDeviceServerBuilder, DiskError, MAX_SECTORS_PER_CALL, SECTOR_SIZE,
};
use libd7::{bootstrap, select};

mod ata_pio;

/// The driver only supports LBA28
const LBA_LIMIT: u64 = 1 << 28;

/// Checks that the sectors are on the drive
fn check_range(drive_info: &[u64], drive: u8, sector: u64, count: u64) -> Result<usize, DiskError> {
    let capacity = *drive_info
        .get(drive as usize)
        .ok_or(DiskError::NoSuchDrive)?;
    if count == 0 || count > MAX_SECTORS_PER_CALL as u64 {
        return Err(DiskError::InvalidLength);
    }
    let end = sector.checked_add(count).ok_or(DiskError::OutOfRange)?;
    if end > capacity || end > LBA_LIMIT {
        return Err(DiskError::OutOfRange);
    }
    Ok(drive as usize)
}

#[unsafe(no_mangle)]
fn main() -> ! {
    log::info!("driver starting");

    let controller = ata_pio::AtaPio::new();
    assert_eq!(ata_pio::SECTOR_SIZE, SECTOR_SIZE);

    let drive_count = controller.drive_count();
    assert!(drive_count > 0, "No drives found");

    let drive_info: Vec<u64> = (0..drive_count)
        .map(|i| controller.capacity_sectors(i))
        .collect();

    log::info!("drives found {:?}", drive_info);

    let disk = BlockDeviceServerBuilder {
        drives: Box::new(|| drive_info.clone()),
        read: Box::new(|drive: u8, sector: u64, count: u8| {
            let drive = check_range(&drive_info, drive, sector, count as u64)?;
            Ok(unsafe { controller.read_lba(drive, sector, count) })
        }),
        write: Box::new(|drive: u8, sector: u64, data: Vec<u8>| {
            if !data.len().is_multiple_of(SECTOR_SIZE) {
                return Err(DiskError::InvalidLength);
            }
            let count = (data.len() / SECTOR_SIZE) as u64;
            let drive = check_range(&drive_info, drive, sector, count)?;
            unsafe { controller.write_lba(drive, sector, &data) };
            Ok(())
        }),
    }
    .start();

    // Port "driver_ata_pio/disk".
    // A public sender, as each user connects with it for a sender of its own.
    let routing = bootstrap::srv_dir()
        .expect("No service directory")
        .lookup(ROUTING_LOOKUP)
        .expect("call to lookup failed")
        .expect("Routing sender not available");
    let routing = RoutingClient::connect(routing).expect("Connecting to routing failed");
    routing
        .register_port("disk", disk.make_public_client())
        .expect("call to register_port failed")
        .expect("Registering port disk failed");

    log::info!("driver running");

    loop {
        select! {
            one(disk.receiver()) => match disk.receiver().receive() {
                Ok((data, caps, badge)) => disk.on_message(data, caps, badge),
                Err(err) => log::warn!("Receiving from clients failed: {:?}", err),
            }
        }
    }
}
