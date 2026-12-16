use alloc::sync::{Arc, Weak};
use d7abi::process::ProcessId;
use spin::Mutex;

use crate::{ipc::Mailbox, memory::phys::Allocation, multitasking::ExplicitEventId};

pub type CapabilitySlot = u32;

/// Kernel-side capability data
#[derive(Debug, Clone)]
pub struct Capability {
    pub permissions: Permissions,
    pub object: Object,
}

/// The object controlled by the capability
#[derive(Debug, Clone)]
pub enum Object {
    /// Physical memory region, consisting of one or more page-sized allocations.
    /// The pages are not necessarily physically contiguous.
    /// Note that this holds the pages by Arc; dropping all capabilities
    /// to the region frees all of its pages at once.
    ///
    /// Mappings of the region hold their own references to it, so the
    /// pages stay allocated while mapped even if all capabilities are gone.
    ///
    /// TODO: allow split operation / subranges. A capability granting only part
    /// of a region can be represented by adding a page index range
    /// (e.g. `range: Range<usize>`) next to the shared `pages`, instead of moving
    /// to per-page refcounts. Deriving a narrower capability is then a cheap
    /// Arc clone with a smaller range. The tradeoff is that a small subrange
    /// keeps the whole region alive.
    Memory {
        pages: Arc<[Allocation]>,
        permissions: MemoryPermissions,
    },
    /// Wait for IRQ to trigger. Currently just a token object that anyone can request.
    Irq { number: u8 },
    /// Process control permissions
    Process {
        id: ProcessId,
        permissions: ProcessPermissions,
    },
    /// IPC channel receiver
    /// TODO: change from Arc<Mutex<>> to something that has:
    /// * "last sender closed" -detection
    /// * lockless semantics?
    Receiver(Arc<Mutex<Mailbox>>),
    /// IPC channel sender
    Sender {
        /// Target mailbox. Held using Weak so sender doesn't keep mailbox alive.
        target: Weak<Mutex<Mailbox>>,
        /// Badge is given by the creator of this Sender.
        badge: u64,
    },
}

bitflags::bitflags! {
    /// General permissions for any [`Capability`]
    #[derive(Debug, Copy, Clone)]
    pub struct Permissions: u8 {
        /// Can make copies
        const DUPLICATE = (1 << 0);
        /// Can send over IPC
        const TRANSFER  = (1 << 1);
        /// Can send over IPC only once, i.e. this gets removed on first ipc transfer.
        /// Note that if TRANSFER bit is on, transferring is still allowed afterwards.
        const TRANSFER_ONCE  = (1 << 2);
    }

    /// Permissions for memory capability [`Object::Memory`].
    /// I.e. these limit what mmap flags can be used when accessing
    /// memory through the capability.
    #[derive(Debug, Copy, Clone)]
    pub struct MemoryPermissions: u8 {
        const READ   = (1 << 0);
        const WRITE  = (1 << 1);
        const EXEC   = (1 << 2);
    }

    /// Permissions for process control.
    #[derive(Debug, Copy, Clone)]
    pub struct ProcessPermissions: u8 {
        const TERMINATE = (1 << 0);
    }
}
