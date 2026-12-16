use alloc::vec::Vec;

use d7_driver_ata_pio_api::{BlockDeviceClient, DISK_PORT, SECTOR_SIZE};
use libd7::bootstrap;

/// A drive of the ATA PIO driver
pub struct Disk {
    client: BlockDeviceClient,
    drive: u8,
}
impl Disk {
    /// Waits until the driver has registered its port
    pub fn connect(drive: u8) -> Self {
        let tx = bootstrap::srv_dir()
            .expect("No service directory")
            .lookup(DISK_PORT)
            .expect("call to lookup failed")
            .expect("Disk port not available");
        let client = BlockDeviceClient::connect_public(&tx).expect("Connecting to disk failed");
        let drives = client.drives().expect("call to drives failed");
        assert!(
            (drive as usize) < drives.len(),
            "Drive {} not found, drives: {:?}",
            drive,
            drives
        );
        Self { client, drive }
    }

    pub fn sector_size(&self) -> usize {
        SECTOR_SIZE
    }

    pub fn read(&self, sector: u64) -> Vec<u8> {
        self.client
            .read(self.drive, sector, 1)
            .expect("ata read call")
            .expect("ata read")
    }

    pub fn write(&self, sector: u64, data: Vec<u8>) {
        self.client
            .write(self.drive, sector, data)
            .expect("ata write call")
            .expect("ata write")
    }
}
