//! TODO: reject unused nonzero args

use alloc::borrow::ToOwned;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::convert::{TryFrom, TryInto};
use core::time::Duration;
use core::{fmt, mem, ptr};
use d7abi::ipc::{MAX_BYTES_PER_SEND, MAX_CAPABILITIES_PER_SELECT, MAX_CAPABILITIES_PER_SEND};
use hashbrown::HashSet;
use spin::Mutex;
use x86_64::structures::paging::PageTableFlags as Flags;
use x86_64::{PhysAddr, VirtAddr};

use d7abi::{MintPermissions, SyscallErrorCode as ErrorCode};

use crate::capability::{
    Capability, CapabilitySlot, MemoryPermissions, Object, Permissions, ProcessPermissions,
};
use crate::ipc::{self, Mailbox};
use crate::memory::phys::OutOfMemory;
use crate::memory::{self, phys_to_virt, prelude::*};
use crate::multitasking::{Process, ProcessId, SCHEDULER, Scheduler, WaitFor, process};
use crate::time::BSPInstant;

/// Separate module to get distinct logging path
#[allow(non_snake_case)]
mod PROCESS_OUTPUT {
    use d7abi::process::ProcessId;

    pub fn print(pid: ProcessId, string: &str) {
        log::info!("[pid={:2}] {}", pid.as_u64(), string);
    }
}

#[derive(Clone)]
#[must_use]
pub enum SyscallResult {
    /// Return a value to caller
    Continue(Result<(u64, u64, u64), u64>),
    /// Switch to another process immediately.
    /// Returns a value to the caller as well.
    /// The second argument describes scheduling
    /// conditions for the calling process.
    Switch(Result<(u64, u64, u64), u64>, WaitFor),
    /// Switch to another process immediately.
    /// Returns a value to the caller as well.
    /// The second argument describes scheduling
    /// conditions for the calling process.
    RepeatAfter(WaitFor),
    /// Terminate current process with status
    Terminate(process::ProcessResult),
}

fn _fmt_return_code(r: Result<(u64, u64, u64), u64>, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    match r {
        Err(ec) => match ErrorCode::try_from(ec) {
            Ok(ec) => write!(f, "Err({:?})", ec),
            Err(()) => write!(f, "Err(invalid-error-code)"),
        },
        Ok(v) => write!(f, "Ok({:?})", v),
    }
}

impl fmt::Debug for SyscallResult {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SyscallResult::Continue(r) => {
                write!(f, "Continue(")?;
                _fmt_return_code(*r, f)?;
                write!(f, ")")
            },
            SyscallResult::Switch(r, w) => {
                write!(f, "Switch(")?;
                _fmt_return_code(*r, f)?;
                write!(f, ", {:?})", w)
            },
            SyscallResult::RepeatAfter(w) => write!(f, "RepeatAfter({:?})", w),
            SyscallResult::Terminate(t) => write!(f, "Terminate({:?})", t),
        }
    }
}

macro_rules! try_len {
    ($len:expr) => {{
        if $len > 0x400000000 {
            // Arbitrary limit of 16 GiB
            return SyscallResult::Continue(Err(ErrorCode::too_large.into()));
        } else {
            $len as usize
        }
    }};
}

macro_rules! try_str {
    ($slice:expr) => {{
        // Sanity check
        assert!($slice.len() < 10000, "String length sanity check"); // TODO: client error
        match ::core::str::from_utf8($slice) {
            Ok(value) => value,
            Err(_) => {
                return SyscallResult::Continue(Err(ErrorCode::invalid_utf8.into()));
            },
        }
    }};
}

macro_rules! try_ipc {
    ($ipc_result:expr) => {
        match $ipc_result {
            Ok(value) => value,
            Err(error) => {
                return SyscallResult::Continue(Err(error.into()));
            },
        }
    };
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RawSyscall {
    pub routine: u64,
    args: (u64, u64, u64, u64, u64, u64),
}

fn syscall(sched: &mut Scheduler, process: &mut Process, rsc: RawSyscall) -> SyscallResult {
    use d7abi::SyscallNumber as SC;

    let pid = process.id();

    if let Ok(sc) = SC::try_from(rsc.routine) {
        match sc {
            SC::exit => SyscallResult::Terminate(process::ProcessResult::Completed(rsc.args.0)),
            SC::get_pid => {
                let (cap_slot, _, _, _, _, _) = rsc.args;

                let Ok(cap_slot) = CapabilitySlot::try_from(cap_slot) else {
                    return SyscallResult::Continue(Err(ErrorCode::cap_slot_invalid.into()));
                };

                let Some(cap) = process.capabilities.get(&cap_slot) else {
                    return SyscallResult::Continue(Err(ErrorCode::cap_slot_empty.into()));
                };

                let Object::Process { id, .. } = cap.object else {
                    return SyscallResult::Continue(Err(ErrorCode::cap_type_unsupported.into()));
                };

                SyscallResult::Continue(Ok((id.as_u64(), 0, 0)))
            },
            SC::debug_print => {
                let (str_len, str_ptr, _, _, _, _) = rsc.args;

                let str_ptr = VirtAddr::new(str_ptr);
                let str_len = try_len!(str_len);
                let (_area, slice) = unsafe {
                    match process.memory_slice(str_ptr, str_len) {
                        Some(v) => v,
                        None => {
                            return SyscallResult::Terminate(process::ProcessResult::Failed(
                                process::Error::Pointer(str_ptr),
                            ));
                        },
                    }
                };
                let string = try_str!(slice);

                PROCESS_OUTPUT::print(pid, string);

                SyscallResult::Continue(Ok((0, 0, 0)))
            },
            SC::exec => {
                let (image_len, image_ptr, args_size, args_ptr, _, _) = rsc.args;
                let image_len = try_len!(image_len);
                let args_size = try_len!(args_size);

                // TODO: maybe the system call should take args in some other format?
                let mut args: Vec<String> = Vec::new();
                let args_ptr = VirtAddr::new(args_ptr);
                if let Some((_area, slice)) = unsafe { process.memory_slice(args_ptr, args_size) } {
                    let mut buf = [0u8; 8];
                    buf.copy_from_slice(&slice[..8]);
                    let argc = u64::from_le_bytes(buf) as usize;

                    let arg_len = |i: usize| -> usize {
                        let mut buf = [0u8; 8];
                        buf.copy_from_slice(&slice[(1 + i) * 8..][..8]);
                        u64::from_le_bytes(buf) as usize
                    };

                    let mut cursor = (1 + argc) * 8;
                    for i in 0..argc {
                        let len = arg_len(i);
                        args.push(try_str!(&slice[cursor..][..len]).to_owned());
                        cursor += len;
                    }
                } else {
                    return SyscallResult::Terminate(process::ProcessResult::Failed(
                        process::Error::Pointer(args_ptr),
                    ));
                }

                let image_ptr = VirtAddr::new(image_ptr);
                let pid = if let Some((_area, slice)) =
                    unsafe { process.memory_slice(image_ptr, image_len) }
                {
                    log::debug!("[pid={:2}] exec len={:?} args={:?}", pid, slice.len(), args);

                    let Ok(elfimage) = crate::multitasking::load_elf(slice) else {
                        return SyscallResult::Continue(Err(ErrorCode::out_of_memory.into()));
                    };

                    log::debug!("[pid={:2}] exec elf ok", pid);

                    match sched.spawn(args.as_slice(), elfimage) {
                        Ok(pid) => pid,
                        Err(OutOfMemory) => {
                            return SyscallResult::Continue(Err(ErrorCode::out_of_memory.into()));
                        },
                    }
                } else {
                    return SyscallResult::Terminate(process::ProcessResult::Failed(
                        process::Error::Pointer(image_ptr),
                    ));
                };

                // Attach process control capability to creator process
                let cap_slot_control = process.next_capability_id;
                process.capabilities.insert(cap_slot_control, Capability {
                    permissions: Permissions::all(),
                    object: Object::Process {
                        id: pid,
                        permissions: ProcessPermissions::all(),
                    },
                });
                process.next_capability_id = process.next_capability_id.strict_add(1);

                // Return bootstrap channel capability to creator process
                let cap_slot_bootstrap = process.next_capability_id;
                let Object::Receiver(ref rx) = sched
                    .process_by_id(pid)
                    .unwrap()
                    .capabilities
                    .get(&0)
                    .expect("Missing bootstrap channel")
                    .object
                else {
                    panic!("Unexpected bootstrap channel object type");
                };
                let sender = Object::Sender {
                    target: Arc::downgrade(&rx),
                    badge: 0,
                };
                process.capabilities.insert(cap_slot_bootstrap, Capability {
                    permissions: Permissions::all(),
                    object: sender,
                });
                process.next_capability_id = process.next_capability_id.strict_add(1);

                SyscallResult::Continue(Ok((cap_slot_control as u64, cap_slot_bootstrap as u64, 0)))
            },
            SC::random => {
                let (entropy, _, _, _, _, _) = rsc.args;
                crate::random::insert_entropy(entropy);
                SyscallResult::Switch(Ok((crate::random::read(), 0, 0)), WaitFor::None)
            },
            SC::sched_yield => {
                let (_, _, _, _, _, _) = rsc.args;
                SyscallResult::Switch(Ok((0, 0, 0)), WaitFor::None)
            },
            SC::sched_sleep_ns => {
                let (time_ns, _, _, _, _, _) = rsc.args;
                log::trace!(
                    "[pid={:2}] sleep_ns {} ({} millis)",
                    pid,
                    time_ns,
                    time_ns / 1_000_000
                );
                if crate::smp::is_bsp() {
                    SyscallResult::Switch(
                        Ok((0, 0, 0)),
                        WaitFor::Time(BSPInstant::now().add_ns(time_ns)),
                    )
                } else {
                    todo!(); // If core != BSP, push into a set-to-sleep queue
                }
            },
            SC::cap_duplicate => {
                let (cap_slot, generic_permissions, specific_permissions, _, _, _) = rsc.args;

                let Ok(cap_slot) = CapabilitySlot::try_from(cap_slot) else {
                    return SyscallResult::Continue(Err(ErrorCode::cap_slot_invalid.into()));
                };

                let Some(cap) = process.capabilities.get(&cap_slot) else {
                    return SyscallResult::Continue(Err(ErrorCode::cap_slot_empty.into()));
                };

                if !cap.permissions.contains(Permissions::DUPLICATE) {
                    return SyscallResult::Continue(Err(ErrorCode::cap_permission_error.into()));
                }

                let Some(generic_permissions) = generic_permissions
                    .try_into()
                    .ok()
                    .and_then(Permissions::from_bits)
                else {
                    return SyscallResult::Continue(Err(
                        ErrorCode::cap_permissions_unsupported.into()
                    ));
                };
                let permissions = cap.permissions & generic_permissions;
                let object = match cap.object {
                    Object::Memory {
                        ref pages,
                        permissions,
                    } => {
                        let Some(specific_permissions) = specific_permissions
                            .try_into()
                            .ok()
                            .and_then(MemoryPermissions::from_bits)
                        else {
                            return SyscallResult::Continue(Err(
                                ErrorCode::cap_permissions_unsupported.into(),
                            ));
                        };
                        Object::Memory {
                            pages: pages.clone(),
                            permissions: permissions & specific_permissions,
                        }
                    },
                    Object::Irq { number } => {
                        if specific_permissions != 0 {
                            return SyscallResult::Continue(Err(
                                ErrorCode::cap_permissions_unsupported.into(),
                            ));
                        }
                        Object::Irq { number }
                    },
                    Object::Process { id, permissions } => {
                        let Some(specific_permissions) = specific_permissions
                            .try_into()
                            .ok()
                            .and_then(ProcessPermissions::from_bits)
                        else {
                            return SyscallResult::Continue(Err(
                                ErrorCode::cap_permissions_unsupported.into(),
                            ));
                        };
                        Object::Process {
                            id,
                            permissions: permissions & specific_permissions,
                        }
                    },
                    Object::Receiver(ref mutex) => {
                        if specific_permissions != 0 {
                            return SyscallResult::Continue(Err(
                                ErrorCode::cap_permissions_unsupported.into(),
                            ));
                        }
                        Object::Receiver(mutex.clone())
                    },
                    Object::Sender { ref target, badge } => {
                        if specific_permissions != 0 {
                            return SyscallResult::Continue(Err(
                                ErrorCode::cap_permissions_unsupported.into(),
                            ));
                        }
                        Object::Sender {
                            target: target.clone(),
                            badge,
                        }
                    },
                };

                let cap_id_start = process.next_capability_id;
                process
                    .capabilities
                    .insert(process.next_capability_id, Capability {
                        permissions,
                        object,
                    });
                process.next_capability_id = process.next_capability_id.strict_add(1);
                SyscallResult::Continue(Ok((cap_id_start as u64, 0, 0)))
            },
            SC::cap_delete => {
                let (cap_slot, _, _, _, _, _) = rsc.args;
                let Ok(cap_slot) = CapabilitySlot::try_from(cap_slot) else {
                    return SyscallResult::Continue(Err(ErrorCode::cap_slot_invalid.into()));
                };

                log::debug!("[pid={:2}] cap_delete slot={}", pid, cap_slot);

                match process.remove_capability(cap_slot) {
                    Some(_) => SyscallResult::Continue(Ok((0, 0, 0))),
                    None => SyscallResult::Continue(Err(ErrorCode::cap_slot_empty.into())),
                }
            },
            SC::ipc_make_mailbox => {
                let (_, _, _, _, _, _) = rsc.args;

                let mailbox = Arc::new(Mutex::new(Mailbox::new()));
                let cap_id_start = process.next_capability_id;
                process
                    .capabilities
                    .insert(process.next_capability_id, Capability {
                        permissions: Permissions::all(),
                        object: Object::Receiver(mailbox),
                    });
                process.next_capability_id = process.next_capability_id.strict_add(1);
                SyscallResult::Continue(Ok((cap_id_start as u64, 0, 0)))
            },
            SC::ipc_mint => {
                let (cap_slot, badge, permissions, _, _, _) = rsc.args;

                let Ok(permissions) = MintPermissions::try_from(permissions) else {
                    return SyscallResult::Continue(Err(
                        ErrorCode::cap_permissions_unsupported.into()
                    ));
                };

                let Ok(cap_slot) = CapabilitySlot::try_from(cap_slot) else {
                    return SyscallResult::Continue(Err(ErrorCode::cap_slot_invalid.into()));
                };

                let Some(cap) = process.capabilities.get(&cap_slot) else {
                    return SyscallResult::Continue(Err(ErrorCode::cap_slot_empty.into()));
                };

                let Object::Receiver(ref rx) = cap.object else {
                    return SyscallResult::Continue(Err(ErrorCode::cap_type_unsupported.into()));
                };

                let weak_mailbox = Arc::downgrade(rx);

                let cap_id_start = process.next_capability_id;
                process
                    .capabilities
                    .insert(process.next_capability_id, Capability {
                        permissions: match permissions {
                            MintPermissions::All => Permissions::all(),
                            MintPermissions::Transfer => Permissions::TRANSFER,
                            MintPermissions::TransferOnce => Permissions::TRANSFER_ONCE,
                            MintPermissions::None => Permissions::empty(),
                        },
                        object: Object::Sender {
                            target: weak_mailbox,
                            badge,
                        },
                    });
                process.next_capability_id = process.next_capability_id.strict_add(1);
                SyscallResult::Continue(Ok((cap_id_start as u64, 0, 0)))
            },
            SC::ipc_send => {
                let (dst_cap_slot, flags_and_lengths, data_ptr, send_caps_ptr, _, _) = rsc.args;

                let Ok(dst_cap_slot) = CapabilitySlot::try_from(dst_cap_slot) else {
                    return SyscallResult::Continue(Err(ErrorCode::cap_slot_invalid.into()));
                };

                let Some(dst_cap) = process.capabilities.get(&dst_cap_slot) else {
                    return SyscallResult::Continue(Err(ErrorCode::cap_slot_empty.into()));
                };

                let Object::Sender {
                    target: ref tx,
                    badge,
                } = dst_cap.object
                else {
                    return SyscallResult::Continue(Err(ErrorCode::cap_type_unsupported.into()));
                };

                let blocking = (flags_and_lengths >> 63) != 0;
                let len_caps = ((flags_and_lengths << 1) >> 33) as usize;
                let len_data = flags_and_lengths as u32 as usize;

                if len_caps > MAX_CAPABILITIES_PER_SEND {
                    return SyscallResult::Continue(Err(ErrorCode::ipc_too_many_caps.into()));
                }
                if len_data > MAX_BYTES_PER_SEND {
                    return SyscallResult::Continue(Err(ErrorCode::too_large.into()));
                }

                // Release the borrow of the process capability table
                let tx = tx.clone();

                // Read the message data
                let mut data = Vec::with_capacity(len_data);
                if len_data > 0 {
                    let data_ptr = VirtAddr::new(data_ptr);
                    let Some((_area, slice)) =
                        (unsafe { process.memory_slice(data_ptr, len_data) })
                    else {
                        return SyscallResult::Terminate(process::ProcessResult::Failed(
                            process::Error::Pointer(data_ptr),
                        ));
                    };
                    data.extend_from_slice(slice);
                }

                // Read the capability list: each entry is a u64, with
                // the slot in the low 32 bits and the mode in the high 32 bits
                let mut to_send: Vec<(CapabilitySlot, bool)> = Vec::with_capacity(len_caps);
                if len_caps > 0 {
                    let send_caps_ptr = VirtAddr::new(send_caps_ptr);
                    let Some((_area, slice)) = (unsafe {
                        process.memory_slice(send_caps_ptr, mem::size_of::<u64>() * len_caps)
                    }) else {
                        return SyscallResult::Terminate(process::ProcessResult::Failed(
                            process::Error::Pointer(send_caps_ptr),
                        ));
                    };
                    for chunk in slice.chunks_exact(mem::size_of::<u64>()) {
                        let entry = u64::from_le_bytes(chunk.try_into().unwrap());
                        let slot = entry as CapabilitySlot;
                        let is_copy = match entry >> 32 {
                            0 => false,
                            1 => true,
                            _ => {
                                return SyscallResult::Continue(Err(ErrorCode::unsupported.into()));
                            },
                        };
                        to_send.push((slot, is_copy));
                    }
                }

                // Validate all capabilities before modifying anything, so that the
                // transfer is atomic. A moved slot cannot appear in the list again.
                let mut moved: HashSet<CapabilitySlot> = HashSet::new();
                let mut capabilities = Vec::with_capacity(len_caps);
                for &(slot, is_copy) in &to_send {
                    if moved.contains(&slot) {
                        return SyscallResult::Continue(Err(ErrorCode::cap_slot_empty.into()));
                    }
                    let Some(cap) = process.capabilities.get(&slot) else {
                        return SyscallResult::Continue(Err(ErrorCode::cap_slot_empty.into()));
                    };
                    if (is_copy && !cap.permissions.contains(Permissions::DUPLICATE))
                        || !(cap.permissions.contains(Permissions::TRANSFER)
                            | cap.permissions.contains(Permissions::TRANSFER))
                    {
                        log::warn!(
                            "Rejected sending token copy={is_copy} {:?}",
                            cap.permissions
                        );
                        return SyscallResult::Continue(
                            Err(ErrorCode::cap_permission_error.into()),
                        );
                    }
                    if !is_copy {
                        moved.insert(slot);
                    }
                    let mut clone = cap.clone();
                    clone.permissions -= Permissions::TRANSFER_ONCE;
                    capabilities.push(clone);
                }

                let Some(mailbox) = tx.upgrade() else {
                    return SyscallResult::Continue(Err(ErrorCode::ipc_delivery_no_target.into()));
                };

                let push_result = mailbox.lock().push_reliable(ipc::Message {
                    data,
                    capabilities,
                    badge,
                });
                match push_result {
                    Ok(event) => {
                        // Delivered, remove moved capabilities from the sender
                        for slot in moved {
                            process.remove_capability(slot);
                        }
                        if let Some(ipc::TriggerEvent(event)) = event {
                            sched.on_explicit_event(event);
                        }
                        SyscallResult::Continue(Ok((0, 0, 0)))
                    },
                    Err(_) if blocking => {
                        todo!("Queue full and backpressure waiting not implemented");
                    },
                    Err(_) => {
                        SyscallResult::Continue(Err(ErrorCode::ipc_delivery_target_full.into()))
                    },
                }
            },
            SC::ipc_receive => {
                let (cap_slot, data_buf_ptr, data_buf_len, recv_caps_buf_ptr, _, _) = rsc.args;
                let Ok(cap_slot) = CapabilitySlot::try_from(cap_slot) else {
                    return SyscallResult::Continue(Err(ErrorCode::cap_slot_invalid.into()));
                };
                let data_buf_len = try_len!(data_buf_len);

                let Some(cap) = process.capabilities.get(&cap_slot) else {
                    return SyscallResult::Continue(Err(ErrorCode::cap_slot_empty.into()));
                };

                let Object::Receiver(ref rx) = cap.object else {
                    return SyscallResult::Continue(Err(ErrorCode::cap_type_unsupported.into()));
                };

                // Release the borrow of the process capability table
                let rx = rx.clone();

                // Only consume the message if it fits into the buffer
                let msg = {
                    let mut mailbox = rx.lock();
                    match mailbox.front_or_event() {
                        Ok(msg) if msg.data.len() > data_buf_len => {
                            return SyscallResult::Continue(Err(
                                ErrorCode::ipc_buffer_too_small.into()
                            ));
                        },
                        Ok(_) => mailbox.pop().unwrap(),
                        Err(event) => {
                            return SyscallResult::RepeatAfter(WaitFor::Event(event));
                        },
                    }
                };

                let data_len = msg.data.len();
                let num_recv_caps = msg.capabilities.len();
                debug_assert!(data_len <= MAX_BYTES_PER_SEND);
                debug_assert!(num_recv_caps <= MAX_CAPABILITIES_PER_SEND);

                // Copy data
                if data_len > 0 {
                    let data_buf_ptr = VirtAddr::new(data_buf_ptr);
                    let Some((_area, slice)) =
                        (unsafe { process.memory_slice_mut(data_buf_ptr, data_len) })
                    else {
                        return SyscallResult::Terminate(process::ProcessResult::Failed(
                            process::Error::Pointer(data_buf_ptr),
                        ));
                    };
                    slice.copy_from_slice(&msg.data);
                }

                // Insert capabilities, and write their slots
                if num_recv_caps > 0 {
                    let mut slots = Vec::with_capacity(num_recv_caps);
                    for cap in msg.capabilities {
                        let slot = process.next_capability_id;
                        process.capabilities.insert(slot, cap);
                        // TODO: reuse old ids on overflow?
                        process.next_capability_id = process.next_capability_id.strict_add(1);
                        slots.push(slot);
                    }

                    let recv_caps_buf_ptr = VirtAddr::new(recv_caps_buf_ptr);
                    let Some((_area, slice)) = (unsafe {
                        process.memory_slice_mut(
                            recv_caps_buf_ptr,
                            mem::size_of::<CapabilitySlot>() * num_recv_caps,
                        )
                    }) else {
                        return SyscallResult::Terminate(process::ProcessResult::Failed(
                            process::Error::Pointer(recv_caps_buf_ptr),
                        ));
                    };
                    for (w, slot) in slice
                        .chunks_exact_mut(mem::size_of::<CapabilitySlot>())
                        .zip(slots)
                    {
                        w.copy_from_slice(&slot.to_le_bytes());
                    }
                }

                SyscallResult::Continue(Ok((data_len as u64, num_recv_caps as u64, msg.badge)))
            },
            SC::cap_select => {
                let (caps_len, caps_ptr, nonblocking, _, _, _) = rsc.args;

                if caps_len == 0 {
                    return SyscallResult::Continue(Err(ErrorCode::empty_list_argument.into()));
                }

                if caps_len > MAX_CAPABILITIES_PER_SELECT as u64 {
                    return SyscallResult::Continue(Err(ErrorCode::ipc_too_many_caps.into()));
                }

                let caps_ptr = VirtAddr::new(caps_ptr);
                let size = mem::size_of::<CapabilitySlot>() as u64;

                let blocking = nonblocking == 0;

                log::trace!("cap_select n={} blocking={}", caps_len, blocking);

                let mut caps_in = [CapabilitySlot::MAX; MAX_CAPABILITIES_PER_SELECT]; // dummy value
                if let Some((_area, caps_slice)) =
                    unsafe { process.memory_slice(caps_ptr, try_len!(caps_len * size)) }
                {
                    for (index, cap_bytes) in caps_slice
                        .chunks_exact(mem::size_of::<CapabilitySlot>())
                        .enumerate()
                    {
                        caps_in[index] =
                            CapabilitySlot::from_le_bytes(cap_bytes.try_into().unwrap());
                    }
                } else {
                    return SyscallResult::Terminate(process::ProcessResult::Failed(
                        process::Error::Pointer(caps_ptr),
                    ));
                }

                let mut conditions = Vec::new();
                for (index, cap_slot) in caps_in.into_iter().take(caps_len as usize).enumerate() {
                    let Some(cap) = process.capabilities.get(&cap_slot) else {
                        panic!("{index} {cap_slot} {}", caps_len);
                        return SyscallResult::Continue(Err(ErrorCode::cap_slot_empty.into()));
                    };

                    let condition = match &cap.object {
                        Object::Process { id, permissions } => {
                            todo!("Wait for process termination");
                        },
                        Object::Receiver(mutex) => {
                            let mut mailbox = mutex.try_lock().expect("Mailbox locked?");
                            mailbox.wait_for()
                        },
                        Object::Sender { target, badge } => {
                            todo!("Wait for space in the buffer");
                        },
                        Object::Irq { number } => {
                            todo!("Wait for IRQ");
                        },
                        other => {
                            return SyscallResult::Continue(Err(
                                ErrorCode::cap_type_unsupported.into()
                            ));
                        },
                    };

                    log::trace!("* {:?} condition = {:?}", cap_slot, condition);

                    if condition == WaitFor::None {
                        return SyscallResult::Continue(Ok((index as u64, 0, 0)));
                    }

                    conditions.push(condition);
                }

                if !blocking {
                    return SyscallResult::Continue(Err(ErrorCode::would_block.into()));
                }

                SyscallResult::RepeatAfter(WaitFor::FirstOf(conditions))
            },
            SC::kernel_log_read => {
                let (buf_len, buf_ptr, _, _, _, _) = rsc.args;
                let buf_len = try_len!(buf_len);
                let buf_ptr = VirtAddr::new(buf_ptr);
                if let Some((_area, slice)) = unsafe { process.memory_slice_mut(buf_ptr, buf_len) }
                {
                    let count = crate::syslog::syscall_read(slice);
                    SyscallResult::Continue(Ok((count as u64, 0, 0)))
                } else {
                    SyscallResult::Terminate(process::ProcessResult::Failed(
                        process::Error::Pointer(buf_ptr),
                    ))
                }
            },
            SC::irq_set_handler => {
                let (_irq, _image_len, _image_ptr, _, _, _) = rsc.args;
                todo!();
                // let image_len = try_len!(image_len);
                // let image_ptr = VirtAddr::new(image_ptr);
                // if let Some((_area, slice)) =
                //     unsafe { process.memory_slice( image_len, image_ptr) }
                // {
                //     log::debug!("[pid={:2}] exec len={:?}", pid, slice.len());

                //     let elfimage = crate::multitasking::process::load_elf(m, slice);
                //     let pid = sched.spawn(m, elfimage);

                //     unsafe { m.unmap_area(area) };
                //     m.free_virtual_area(area);

                //     SyscallResult::Continue(Ok((unsafe { pid.as_u64() }, 0, 0)))
                // } else {
                //     SyscallResult::Terminate(process::ProcessResult::Failed(
                //         process::Error::Pointer(image_ptr),
                //     ))
                // }
            },
            SC::irq_subscribe => {
                let (irq_number, _, _, _, _, _) = rsc.args;
                let number = irq_number.try_into().expect("TODO: error handling");
                let cap_slot = process.next_capability_id;
                process.capabilities.insert(cap_slot, Capability {
                    permissions: Permissions::empty(),
                    object: Object::Irq { number },
                });
                process.next_capability_id = process.next_capability_id.strict_add(1);
                SyscallResult::Continue(Ok((cap_slot as u64, 0, 0)))
            },
            SC::mmap_physical => {
                use d7abi::MemoryProtectionFlags as PFlags;
                use x86_64::structures::paging::page_table::PageTableFlags;

                let (len, phys_addr, virt_addr, flags, _, _) = rsc.args;
                let phys_addr = PhysAddr::new(phys_addr);
                let virt_addr = VirtAddr::new(virt_addr);

                // Read flags
                let writable = if let Some(flags) = PFlags::from_bits(flags as u8) {
                    if flags == PFlags::READ {
                        false
                    } else if flags == (PFlags::READ | PFlags::WRITE) {
                        true
                    } else {
                        return SyscallResult::Continue(Err(
                            ErrorCode::mmap_invalid_protection_flags.into(),
                        ));
                    }
                } else {
                    return SyscallResult::Continue(Err(
                        ErrorCode::mmap_invalid_protection_flags.into()
                    ));
                };

                log::debug!(
                    "[pid={:2}] mmap_physical {:?} -> {:?} len={:#x} writable={}",
                    pid,
                    phys_addr,
                    virt_addr,
                    len,
                    writable
                );

                let flags = if writable {
                    PageTableFlags::PRESENT | PageTableFlags::NO_EXECUTE | PageTableFlags::WRITABLE
                } else {
                    PageTableFlags::PRESENT | PageTableFlags::NO_EXECUTE
                };

                // Check pointers for page-alignment
                if !virt_addr.is_aligned(PAGE_SIZE_BYTES) {
                    log::warn!("mmap_phyiscal: virt_addr is not page-aligned");
                    return SyscallResult::Continue(Err(ErrorCode::ptr_unaligned.into()));
                }
                if !phys_addr.is_aligned(PAGE_SIZE_BYTES) {
                    log::warn!("mmap_phyiscal: phys_addr is not page-aligned");
                    return SyscallResult::Continue(Err(ErrorCode::ptr_unaligned.into()));
                }

                let frames = PhysFrameRangeInclusive {
                    start: PhysFrame::containing_address(phys_addr),
                    end: PhysFrame::containing_address(phys_addr + len),
                };

                unsafe {
                    let proc_pt = phys_to_virt(process.page_table.phys_addr);

                    for (i, frame) in frames.into_iter().enumerate() {
                        process
                            .page_table
                            .map_to(
                                proc_pt,
                                Page::from_start_address(virt_addr + (i as u64) * PAGE_SIZE_BYTES)
                                    .unwrap(),
                                frame,
                                flags,
                            )
                            .ignore();
                    }
                }

                SyscallResult::Continue(Ok((0, 0, 0)))
            },
            SC::dma_allocate => {
                let (len, _, _, _, _, _) = rsc.args;
                assert!(len != 0); // TODO: client error
                log::debug!("[pid={:2}] dma_allocate len={}", pid, len);
                let mut dma_a = memory::dma_allocator::DMA_ALLOCATOR.lock();
                let region = dma_a.allocate(len as usize);
                SyscallResult::Continue(Ok((region.start.as_u64(), 0, 0)))
            },
            SC::dma_free => {
                log::warn!("Ignoring syscall dma_free");
                // TODO
                SyscallResult::Continue(Ok((0, 0, 0)))
            },
            SC::mem_alloc => {
                let (len, _, _, _, _, _) = rsc.args;
                let len = try_len!(len);

                log::debug!("[pid={:2}] mem_alloc len={:x}", pid, len);

                match process.memory_alloc(len) {
                    Ok(slot) => SyscallResult::Continue(Ok((slot as u64, 0, 0))),
                    Err(code) => SyscallResult::Continue(Err(code.into())),
                }
            },
            SC::mem_map => {
                use d7abi::MemoryProtectionFlags as PFlags;

                let (cap_slot, area_ptr, flags, _, _, _) = rsc.args;
                let Ok(cap_slot) = CapabilitySlot::try_from(cap_slot) else {
                    return SyscallResult::Continue(Err(ErrorCode::cap_slot_invalid.into()));
                };
                let Ok(area_ptr) = VirtAddr::try_new(area_ptr) else {
                    return SyscallResult::Continue(Err(ErrorCode::mmap_permission_error.into()));
                };
                let Some(flags) = u8::try_from(flags).ok().and_then(PFlags::from_bits) else {
                    return SyscallResult::Continue(Err(
                        ErrorCode::mmap_invalid_protection_flags.into()
                    ));
                };

                log::debug!(
                    "[pid={:2}] mem_map slot={} ptr={:p} flags={:?}",
                    pid,
                    cap_slot,
                    area_ptr,
                    flags
                );

                match process.memory_map(cap_slot, area_ptr, flags) {
                    Ok(()) => SyscallResult::Continue(Ok((0, 0, 0))),
                    Err(code) => SyscallResult::Continue(Err(code.into())),
                }
            },
            SC::mem_unmap => {
                let (cap_slot, _, _, _, _, _) = rsc.args;
                let Ok(cap_slot) = CapabilitySlot::try_from(cap_slot) else {
                    return SyscallResult::Continue(Err(ErrorCode::cap_slot_invalid.into()));
                };

                log::debug!("[pid={:2}] mem_unmap slot={}", pid, cap_slot);

                match process.memory_unmap(cap_slot) {
                    Ok(()) => SyscallResult::Continue(Ok((0, 0, 0))),
                    Err(code) => SyscallResult::Continue(Err(code.into())),
                }
            },
        }
    } else {
        SyscallResult::Terminate(process::ProcessResult::Failed(
            process::Error::SyscallNumber(rsc.routine),
        ))
    }
}

/// Action that the interrupt handler takes
#[derive(Debug, Clone)]
pub enum SyscallResultAction {
    /// Terminate current process, and switch to the next one
    Terminate(process::ProcessResult),
    /// Continue running the current process
    Continue,
    /// Switch to the next process
    Switch(WaitFor),
}

#[must_use]
pub fn handle_syscall(pid: ProcessId) -> SyscallResultAction {
    if !crate::smp::is_bsp() {
        todo!("Cannot do syscalls with non-BSP cores yet");
    };

    let mut sched = SCHEDULER
        .try_lock()
        .expect("SCHEDULER LOCKED at start of handle_syscall");

    // Take process from the scheduler
    // Safety: we must give this back before returning
    let mut process = unsafe { sched.take_process_by_id(pid).expect("Process not found") };

    // Read process stack
    let reg_rax: u64 = unsafe { process.read_stack_u64(0) };
    let reg_rdi: u64 = unsafe { process.read_stack_u64(5) };
    let reg_rsi: u64 = unsafe { process.read_stack_u64(4) };
    let reg_rdx: u64 = unsafe { process.read_stack_u64(3) };
    let reg_r8: u64 = unsafe { process.read_stack_u64(6) };
    let reg_r9: u64 = unsafe { process.read_stack_u64(7) };
    let reg_r10: u64 = unsafe { process.read_stack_u64(8) };

    let rsc = RawSyscall {
        routine: reg_rax,
        args: (reg_rdi, reg_rsi, reg_rdx, reg_r8, reg_r9, reg_r10),
    };
    log::trace!(
        "[pid={:2}] <- {:?} ",
        pid,
        d7abi::SyscallNumber::try_from(rsc.routine).ok()
    );
    let res = syscall(&mut sched, &mut process, rsc);
    log::trace!("[pid={:2}] -> {:?} ", pid, res);

    // Write result register values into the process stack.
    // rax: success flag, rdi/rsi/rdx: return values.
    // On error the error code is in rdi, and rsi and rdx are zeroed
    // so that the argument values passed in them don't leak back as results.
    if let SyscallResult::Continue(r) | SyscallResult::Switch(r, _) = res {
        let (success, values) = match r {
            Ok(v) => (1, v),
            Err(e) => (0, (e, 0, 0)),
        };
        unsafe {
            process.write_stack_u64(0, success); // rax
            process.write_stack_u64(5, values.0); // rdi
            process.write_stack_u64(4, values.1); // rsi
            process.write_stack_u64(3, values.2); // rdx
        }
    }

    process.repeat_syscall = false;
    let action = match res {
        SyscallResult::Continue(_) => SyscallResultAction::Continue,
        SyscallResult::Switch(_, s) => SyscallResultAction::Switch(s),
        SyscallResult::Terminate(r) => SyscallResultAction::Terminate(r),
        SyscallResult::RepeatAfter(s) => {
            process.repeat_syscall = true;
            SyscallResultAction::Switch(s)
        },
    };

    // Give the process back to the scheduler
    // Safety: we got this from the scheduler, as required
    unsafe {
        sched.give_back_process(process);
    }

    action
}
