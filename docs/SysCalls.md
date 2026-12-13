System call reference
=====================

# Groups

Numbers| Description
-------|-----------------
0x0_   | Misc essentials/utilities for the current process calls
0x3_   | Process control
0x4_   | Misc kernel-provided services
0x5_   | Scheduler
0x6_   | Capabilities
0x7_   | IPC
0x8_   | Misc driver-kernel interfaces
0x9_   | Memory block control


# List

Number | Name              | Arguments (logical)   | On success  | Short description
-------|-------------------|-----------------------|-------------|-------------------
0x00   | exit              | status_code           | !           | Terminate the calling process
0x01   | get_pid           | -                     | pid         | Get pid of the pointed process
0x02   | debug_print       | **string**            | -           | Print a UTF-8 string to the kernel terminal
0x30   | exec              | **image**, **args**   | pid         | Execute a file from an elf image
0x40   | random            | seeddata              | random      | Read and seed rng
0x50   | sched_yield       | -                     | -           | Yield control to schedule next process
0x51   | sched_sleep_ns    | ns                    | -           | Sleep specified number of nanoseconds
0x60   | cap_duplicate     | old,new,mask1,mask2   | -           | Duplicate a token, bitmasking it's perms
0x61   | cap_delete        | slot                  | -           | Delete a capability slot
0x70   | ipc_make_channel  | -                     | cap_start   | Create an IPC channel
0x71   | ipc_send          | to_cap,flags,s,buf    | -           | Send IPC message and caps
0x72   | ipc_receive       | from_cap,len,buf      | -           | Receive IPC message and caps (blocking)
0x73   | ipc_select        | **caps**, noblock?    | index       | Wait until first message is available
0x80   | kernel_log_read   | **buffer**            | byte_count  | Read all new logs to **buf** (nonblocking)
0x84   | irq_set_handler   | irq_number, **code**  | -           | Assignes **code** to be ran on irq
0x90   | mmap_physical     | len,paddr,vaddr,flags | *ptr*       | Map phys memory location to process memory
0x92   | dma_allocate      | len                   | PhysAddr    | Allocate DMA-accessible physical memory
0x93   | dma_free          | PhysAddr, len         | -           | Deallocate DMA-accessible physical memory
0x94   | mem_alloc         | **area**, flags       | cap_slot    | Create virtual region backed by actual memory
0x95   | mem_dealloc       | cap_slot              | -           | Unmap the region and delete the capability
0x96   | mem_share         | **area**, flags       | CapToken    | Create a capability to share memory with

*Cursived* text implies that something is a pointer.
**Bold** text implies that something is a fixed-size slice, i.e. `len, ptr` pair.
Values like `ok?` ending with `?` represent booleans.

# Call structure

Register | Description
---------|-------------
rax      | Routine number
rdi      | Argument 1
rsi      | Argument 2
rdx      | Argument 3
r8       | Argument 4
r9       | Argument 5
r10      | Argument 6

## Return structure

Register | Description
---------|-------------
rax      | Success? Boolean
rdi      | Return value 1, or error code on failure
rsi      | Return value 2 (zero if unused)
rdx      | Return value 3 (zero if unused)
