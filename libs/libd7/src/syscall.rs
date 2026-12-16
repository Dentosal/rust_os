use alloc::vec::Vec;
use core::convert::TryInto;
use core::mem::MaybeUninit;
use d7abi::MintPermissions;
use x86_64::{PhysAddr, VirtAddr};

use d7abi::{SyscallNumber, process::ProcessId};

pub use d7abi::{MemoryProtectionFlags, SyscallErrorCode};

use super::{
    capability::{Capability, RawCapability},
    ipc::{MAX_BYTES_PER_SEND, MAX_CAPABILITIES_PER_SEND, Receiver, SendCap, SendError, Sender},
    process::Process,
};

macro_rules! syscall {
    ($n:expr; $a0:expr, $a1:expr, $a2:expr, $a3:expr, $a4:expr, $a5:expr) => {
        syscall($n as u64, ($a0, $a1, $a2, $a3, $a4, $a5))
    };
    ($n:expr; $a0:expr, $a1:expr, $a2:expr, $a3:expr, $a4:expr) => {syscall!($n; $a0, $a1, $a2, $a3, $a4, 0)};
    ($n:expr; $a0:expr, $a1:expr, $a2:expr, $a3:expr) => {syscall!($n; $a0, $a1, $a2, $a3, 0, 0)};
    ($n:expr; $a0:expr, $a1:expr, $a2:expr) => {syscall!($n; $a0, $a1, $a2, 0, 0, 0)};
    ($n:expr; $a0:expr, $a1:expr) => {syscall!($n; $a0, $a1, 0, 0, 0, 0)};
    ($n:expr; $a0:expr) => {syscall!($n; $a0, 0, 0, 0, 0, 0)};
    ($n:expr) => {syscall!($n; 0, 0, 0, 0, 0, 0)};
}

pub type SyscallResult<T> = Result<T, SyscallErrorCode>;

/// # Safety
/// Allows any unsafe system call to be called, and doesn't protect from invalid arguments.
#[cfg(target_arch = "x86_64")]
pub unsafe fn syscall(
    number: u64, args: (u64, u64, u64, u64, u64, u64),
) -> SyscallResult<(u64, u64, u64)> {
    use core::convert::TryFrom;

    let mut success: u64;

    let (r0, r1, r2): (u64, u64, u64);

    core::arch::asm!("int 0xd7",
        inout("rax") number => success,
        inout("rdi") args.0 => r0,
        inout("rsi") args.1 => r1,
        inout("rdx") args.2 => r2,
        in("r8") args.3,
        in("r9") args.4,
        in("r10") args.5,
    );
    let result: (u64, u64, u64) = (r0, r1, r2);

    if success == 1 {
        Ok(result)
    } else if success == 0 {
        let errcode = result.0;
        Err(SyscallErrorCode::try_from(errcode)
            .unwrap_or_else(|_| panic!("System call: invalid error code {}", errcode)))
    } else {
        panic!("System call: invalid boolean for success {}", success);
    }
}

/// Not supported on this platform
///
/// # Safety
/// Allows any unsafe system call to be called, and doesn't protect from invalid arguments.
#[cfg(not(any(target_arch = "x86_64")))]
pub unsafe fn syscall(
    _number: u64, _args: (u64, u64, u64, u64, u64, u64),
) -> SyscallResult<(u64, u64, u64)> {
    todo!("Not supported on this platform");
}

#[cfg(target_arch = "x86_64")]
pub fn exit(return_code: u64) -> ! {
    unsafe {
        core::arch::asm!("int 0xd7",
            in("rax") SyscallNumber::exit as u64,
            in("rdi") return_code,
            options(nomem, nostack, noreturn)
        )
    }
}
#[cfg(not(any(target_arch = "x86_64")))]
pub fn exit(_return_code: u64) -> ! {
    todo!("Not supported on this platform");
}

/// Get pid of a process by capability
pub fn get_pid(process: &Process) -> SyscallResult<ProcessId> {
    Ok(ProcessId::from_u64(unsafe {
        syscall!(SyscallNumber::get_pid; process.cap_slot() as u64)?.0
    }))
}

/// This system call never fails
pub fn debug_print(s: &str) {
    let len = s.len() as u64;
    let slice = s.as_ptr() as u64;
    unsafe {
        syscall!(SyscallNumber::debug_print; len, slice).unwrap();
    }
}

/// Start a new process from an ELF image
pub fn exec(image: &[u8], args: &[&str]) -> SyscallResult<(Process, Sender)> {
    let len = image.len() as u64;
    let slice = image.as_ptr() as u64;

    // TODO: maybe figure out how to do this without allocation?
    let mut args_raw: alloc::vec::Vec<u8> = alloc::vec::Vec::new();
    args_raw.extend(&(args.len() as u64).to_le_bytes());
    for arg in args {
        args_raw.extend(&(arg.len() as u64).to_le_bytes());
    }
    for arg in args {
        args_raw.extend(arg.as_bytes().iter());
    }

    unsafe {
        let cap_slot = syscall!(SyscallNumber::exec; len, slice, args_raw.len() as u64, args_raw.as_ptr() as u64)?
        .0
        .try_into().expect("Invalid returned cap slot");
        Ok((
            Process::from_cap_slot(cap_slot),
            Sender::from_cap_slot(cap_slot.strict_add(1)),
        ))
    }
}

/// Access kernel entropy pool
pub fn random(seed: u64) -> u64 {
    unsafe {
        syscall!(SyscallNumber::random; seed)
            .expect("random returned an error")
            .0
    }
}

/// This system call never fails, and does not return anything
pub fn sched_yield() {
    let _ = unsafe { syscall!(SyscallNumber::sched_yield) };
}

/// Max sleep time is 2**64 ns, about 584 years.
pub fn sched_sleep_ns(ns: u64) -> SyscallResult<()> {
    unsafe { syscall!(SyscallNumber::sched_sleep_ns; ns).map(|_| ()) }
}

/// Create a new IPC channel pair
pub fn ipc_make_mailbox() -> SyscallResult<Receiver> {
    unsafe {
        let slot: u64 = syscall!(SyscallNumber::ipc_make_mailbox)?.0;
        let slot: u32 = slot.try_into().expect("Invalid capability slot");
        Ok(Receiver::from_cap_slot(slot))
    }
}

/// Mint a new sender with a badge
pub fn ipc_mint(rx: &Receiver, badge: u64, permissions: MintPermissions) -> SyscallResult<Sender> {
    unsafe {
        let slot: u64 =
            syscall!(SyscallNumber::ipc_mint; rx.cap_slot() as u64, badge, permissions as u64)?.0;
        let slot: u32 = slot.try_into().expect("Invalid capability slot");
        Ok(Sender::from_cap_slot(slot))
    }
}

/// Send a message without capabilities
pub fn ipc_send_nocaps(to: &Sender, data: &[u8], blocking: bool) -> SyscallResult<()> {
    ipc_send(to, data, [], blocking).map_err(|e| e.code)
}

/// Send a message and possibly capabilities.
///
/// The capability transfer is atomic: on success all moved capabilities
/// are given to the receiver, on failure none are, and they're returned
/// in the error. The receiver gets the capabilities in the given order.
pub fn ipc_send<'a>(
    to: &Sender, data: &[u8], capabilities: impl IntoIterator<Item = SendCap<'a>>, blocking: bool,
) -> Result<(), SendError> {
    assert!(data.len() <= MAX_BYTES_PER_SEND);
    let mut caps = [u64::MAX; MAX_CAPABILITIES_PER_SEND]; // Invalid slot as placeholder
    let mut count = 0;
    let mut moved = Vec::new();
    for cap in capabilities {
        assert!(count < MAX_CAPABILITIES_PER_SEND, "Too many capabilities");
        caps[count] = match cap {
            SendCap::Move(raw) => {
                let entry = raw.cap_slot() as u64; // mode 0
                moved.push(raw);
                entry
            },
            SendCap::Copy(cap) => cap.cap_slot() as u64 | (1 << 32),
        };
        count += 1;
    }
    let packed = (data.len() as u64) | ((count as u64) << 32) | ((blocking as u64) << 63);
    let result = unsafe {
        syscall!(
            SyscallNumber::ipc_send;
            to.cap_slot() as u64,
            packed,
            data.as_ptr() as u64,
            caps.as_ptr() as u64
        )
    };
    match result {
        Ok(_) => {
            // The kernel removed the moved capabilities from this process
            for raw in moved {
                raw.into_slot();
            }
            Ok(())
        },
        Err(code) => Err(SendError {
            code,
            returned: moved,
        }),
    }
}

/// Receive a message (blocking).
/// Returns the number of data bytes and capabilities received. The kernel
/// initializes that many items at the start of `data` and `capabilities`.
///
/// If the message doesn't fit into `data`, returns `ipc_buffer_too_small`
/// and leaves the message in the queue. A buffer of `MAX_BYTES_PER_SEND`
/// bytes always fits.
pub fn ipc_receive(
    receiver: &Receiver, data: &mut [u8],
    capabilities: &mut [MaybeUninit<RawCapability>; MAX_CAPABILITIES_PER_SEND],
) -> SyscallResult<(usize, usize, u64)> {
    unsafe {
        let (data_len, caps_len, badge) = syscall!(
            SyscallNumber::ipc_receive;
            receiver.cap_slot() as u64,
            data.as_mut_ptr() as u64,
            data.len() as u64,
            capabilities.as_mut_ptr() as u64
        )?;
        let data_len = data_len as usize;
        let caps_len = caps_len as usize;
        assert!(data_len <= data.len(), "Kernel returned too much data");
        assert!(
            caps_len <= MAX_CAPABILITIES_PER_SEND,
            "Kernel returned too many capabilities"
        );
        Ok((data_len, caps_len, badge))
    }
}

/// Select first capability that's ready from a list of capability slots.
/// Returns the index of the selected slot in `items`.
pub fn cap_select(items: &[u32], nonblocking: bool) -> SyscallResult<usize> {
    if items.is_empty() {
        panic!("Cannot cap_select from an empty list");
    }

    unsafe {
        Ok(syscall!(
            SyscallNumber::cap_select;
            items.len() as u64,
            items.as_ptr() as u64,
            nonblocking as u64
        )?
        .0 as usize)
    }
}

/// Read (and clear) kernel log buffer. Nonblocking.
pub fn kernel_log_read(buffer: &mut [u8]) -> SyscallResult<usize> {
    if buffer.is_empty() {
        panic!("Cannot read to an empty buffer");
    }

    unsafe {
        Ok(syscall!(
            SyscallNumber::kernel_log_read;
            buffer.len() as u64,
            buffer.as_ptr() as u64
        )?
        .0 as usize)
    }
}

/// Assigns code to be ran on interrupt handler.
/// Code must be an executable sequence of instructions,
/// modifies no registers except `rax`, that will be sent
/// to the device driver when publishing the event.
///
/// # Safety
///
/// Will lead to kernel crash or silent data corruption when misused.
pub unsafe fn irq_set_handler(irq: u8, code: &mut [u8]) -> SyscallResult<()> {
    let len = code.len() as u64;
    let ptr = code.as_ptr() as u64;

    syscall!(SyscallNumber::irq_set_handler; irq as u64, len, ptr)?;
    Ok(())
}

pub fn irq_subscribe(irq: u8) -> SyscallResult<Receiver> {
    unsafe {
        let slot = syscall!(SyscallNumber::irq_subscribe; irq as u64)?.0;
        Ok(Receiver::from_raw(RawCapability::from_cap_slot(
            slot.try_into().expect("TODO: err"),
        )))
    }
}

/// Map a physical address block to this process.
///
/// # Safety
///
/// Extremely unsafe.
/// Can override process address mappings.
/// Can override kernel data.
pub unsafe fn mmap_physical(
    phys_addr: PhysAddr, virt_addr: VirtAddr, len: u64, flags: MemoryProtectionFlags,
) -> SyscallResult<()> {
    if len == 0 {
        panic!("Cannot mmap_physical an empty region");
    }

    syscall!(
        SyscallNumber::mmap_physical;
        len,
        phys_addr.as_u64(),
        virt_addr.as_u64(),
        flags.bits() as u64
    )?;
    Ok(())
}

/// Allocate DMA-accessible region of the physical memory.
/// Doesn't map the memory to process
pub fn dma_allocate(len: u64) -> SyscallResult<PhysAddr> {
    if len == 0 {
        panic!("Cannot dma_allocate an empty region");
    }

    Ok(PhysAddr::new(unsafe {
        syscall!(
            SyscallNumber::dma_allocate;
            len
        )?
        .0
    }))
}

/// Free a DMA region.
///
/// # Safety
/// Must be only used with a valid address.
pub unsafe fn dma_free(phys_addr: PhysAddr, len: u64) -> SyscallResult<()> {
    if len == 0 {
        panic!("Cannot dma_free an empty region");
    }

    syscall!(
        SyscallNumber::dma_free;
        len,
        phys_addr.as_u64()
    )?;
    Ok(())
}

/// Raw slot index, needed by RawCapability Drop impl.
/// # Safety
/// Deleting a capabilty invalidates it's mappings.
/// No safe delete option is provided; simply drop it and this gets called.
pub unsafe fn cap_delete_raw(cap: u32) -> SyscallResult<()> {
    unsafe {
        syscall!(SyscallNumber::cap_delete; cap as u64)?;
    }
    Ok(())
}

/// Duplicate a capability
pub fn cap_duplicate<C>(
    cap: &C, generic_permissions_mask: u64, specific_permissions_mask: u64,
) -> SyscallResult<C>
where C: Capability {
    unsafe {
        let slot = syscall!(SyscallNumber::cap_duplicate; cap.cap_slot() as u64, generic_permissions_mask, specific_permissions_mask)?.0;
        Ok(C::from_raw(RawCapability::from_cap_slot(
            slot.try_into().expect("Invalid capability slot"),
        )))
    }
}

/// Allocate a memory region of `len` bytes, without mapping it.
/// `len` must be a multiple of the page size.
/// The memory is freed once no capabilities or mappings to it remain, in any process.
pub fn mem_alloc(len: usize) -> SyscallResult<RawCapability> {
    if len == 0 {
        panic!("Cannot mem_alloc an empty region");
    }

    unsafe {
        let slot = syscall!(SyscallNumber::mem_alloc; len as u64)?.0;
        Ok(RawCapability::from_cap_slot(
            slot.try_into().expect("Invalid capability slot"),
        ))
    }
}

/// Map a whole memory region to `virt_addr`. The area must be page-aligned,
/// inside the dynamic memory range, and not mapped yet.
/// The same capability can be mapped multiple times.
///
/// Moving or deleting the capability unmaps all of its mappings.
///
/// # Safety
///
/// Can be used to confuse the memory allocator, and usually
/// should not be used outside of this library.
pub unsafe fn mem_map(
    memory: &impl Capability, virt_addr: VirtAddr, flags: MemoryProtectionFlags,
) -> SyscallResult<()> {
    unsafe {
        syscall!(
            SyscallNumber::mem_map;
            memory.cap_slot() as u64,
            virt_addr.as_u64(),
            flags.bits() as u64
        )?;
    }
    Ok(())
}

/// Unmap all mappings made through this memory capability.
/// The capability itself is kept.
///
/// # Safety
///
/// Any references to the unmapped memory become dangling.
pub unsafe fn mem_unmap(memory: &impl Capability) -> SyscallResult<()> {
    unsafe {
        syscall!(SyscallNumber::mem_unmap; memory.cap_slot() as u64)?;
    }
    Ok(())
}
