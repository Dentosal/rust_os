use serde::{Deserialize, Serialize};
use x86_64::PhysAddr;

/// Message passed to init process by kernel through it's bootstrap channel
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InitBootstrap {
    pub initrd_start: PhysAddr,
    pub initrd_size: u64,
}
