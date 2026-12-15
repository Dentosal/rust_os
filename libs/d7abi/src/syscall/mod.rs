use num_enum::{IntoPrimitive, TryFromPrimitive};
use serde::{Deserialize, Serialize};

mod types;

pub use self::types::*;

#[derive(Debug, TryFromPrimitive)]
#[allow(non_camel_case_types)]
#[repr(u64)]
pub enum SyscallNumber {
    exit = 0x00,
    get_pid = 0x01,
    debug_print = 0x02,
    exec = 0x30,
    random = 0x40,
    sched_yield = 0x50,
    sched_sleep_ns = 0x51,
    cap_duplicate = 0x60,
    cap_delete = 0x61,
    ipc_make_mailbox = 0x70,
    ipc_mint = 0x71,
    ipc_send = 0x72,
    ipc_receive = 0x73,
    ipc_select = 0x74,
    kernel_log_read = 0x80,
    irq_set_handler = 0x84,
    mmap_physical = 0x90,
    dma_allocate = 0x92,
    dma_free = 0x93,
    mem_alloc = 0x94,
    mem_map = 0x95,
    mem_unmap = 0x96,
}

#[derive(Debug, Copy, Clone, TryFromPrimitive, IntoPrimitive, Deserialize, Serialize)]
#[allow(non_camel_case_types)]
#[repr(u64)]
pub enum SyscallErrorCode {
    unknown = 0,
    /// Requested operation is not supported yet
    unsupported,
    /// Not enough memory available for requested action
    out_of_memory,
    /// Empty list given, but now allowed
    empty_list_argument,
    /// Argument is too large to process
    too_large,
    /// System call done in nonblocking mode would block
    would_block,
    /// Capability slot too large
    cap_slot_invalid,
    /// Capability slot empty
    cap_slot_empty,
    /// Incorrect capabilty type for this operation
    ipc_incorrect_cap,
    /// Reliable transfer failed: no targets selected
    ipc_delivery_no_target,
    /// Reliable transfer failed: target inbox is full
    ipc_delivery_target_full,
    /// Reliable transfer failed: target negative acknowledged
    ipc_delivery_target_nack,
    /// Attempt use unsubscribed id
    ipc_unsubscribed,
    /// Permission error
    ipc_permission_error,
    /// Attempting to use too many capabilities in a single ipc call
    ipc_too_many_caps,
    /// Invalid UTF-8
    invalid_utf8,
    /// Invalid alignment of a pointer
    ptr_unaligned,
    /// Invalid or unsupported memory protection flags given to mmap
    mmap_invalid_protection_flags,
    /// A specific aligment or size is required, but not respected
    mmap_incorrect_alignment,
    /// Operation is not allowed
    mmap_permission_error,
    /// Receive buffer is too small for the message. The message is not consumed.
    ipc_buffer_too_small,
}
