use alloc::vec::Vec;

use d7abi::process::ProcessResult;

use crate::{
    capability::Capability,
    multitasking::{ExplicitEventId, Process, ProcessId, Scheduler, WaitFor},
};

mod event_queue;
mod mailbox;

pub use self::mailbox::Mailbox;

/// Marker type to indicate that an even should be triggered
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TriggerEvent(pub ExplicitEventId);

#[derive(Debug)]
pub struct Message {
    /// Arbitrary data by the clients
    pub selector: u64,
    /// Payload object
    pub payload: Vec<Capability>,
}
