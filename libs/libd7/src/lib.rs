// Lints
#![forbid(bare_trait_objects)]
#![deny(unused_must_use)]
#![deny(unused_assignments)]
#![deny(clippy::missing_safety_doc)]
// no_std
#![no_std]
// Unstable features
#![feature(alloc_error_handler)]
#![feature(slice_ptr_get)]
#![feature(impl_trait_in_assoc_type)]
#![feature(negative_impls)]

mod allocator;

pub mod bootstrap;

// pub mod console;
pub mod capability;
pub mod env;
pub mod fs;
pub mod ipc;
pub mod net;
pub mod process;
pub mod random;
pub mod syscall;
pub mod time;

use core::alloc::Layout;
use core::panic::PanicInfo;

pub use d7abi;
pub use d7rpc;
pub use log;
pub use pinecone;
pub use x86_64::{self, PhysAddr, VirtAddr};

pub mod collections {
    pub use hashbrown::*;
}

// Needed by proc macros
extern crate self as libd7;

#[macro_use]
extern crate alloc;

extern "Rust" {
    fn main() -> u64;
}

use log::{Level, Metadata, Record};

struct SimpleLogger;

const LOG_LEVEL: Level = Level::Info;

impl log::Log for SimpleLogger {
    fn enabled(&self, metadata: &Metadata) -> bool {
        metadata.level() <= LOG_LEVEL
    }

    fn log(&self, record: &Record) {
        if self.enabled(record.metadata()) {
            let t = record.target();
            let target_module = t.split_once("::").map(|(a, _)| a).unwrap_or(t);

            println!(
                "{:20} {} - {}",
                target_module,
                record.level(),
                record.args()
            );
        }
    }

    fn flush(&self) {}
}

static LOGGER: SimpleLogger = SimpleLogger;

#[unsafe(no_mangle)]
pub extern "C" fn _start() {
    log::set_logger(&LOGGER).expect("Logger error");
    log::set_max_level(LOG_LEVEL.to_level_filter());

    #[cfg(not(feature = "custom-bootstrap-channel"))]
    bootstrap::bootstrap();

    let return_code = unsafe { main() };
    syscall::exit(return_code);
}

#[panic_handler]
fn panic(info: &PanicInfo) -> ! {
    use syscall::debug_print;

    debug_print("Panic! (attempting allocation to show error the message)");

    let location = info
        .location()
        .map(|l| format!("file '{}', line {}", l.file(), l.line()))
        .unwrap_or_else(|| "(location unavailable)".into());

    let message = format!("  {:?}", info.message());

    debug_print(&format!("Error: {}\n  {}", location, message));

    syscall::exit(1)
}

#[global_allocator]
static HEAP_ALLOCATOR: allocator::GlobAlloc =
    allocator::GlobAlloc::new(allocator::BlockAllocator::new());

#[alloc_error_handler]
#[cfg(target_arch = "x86_64")]
fn out_of_memory(_: Layout) -> ! {
    unsafe {
        core::arch::asm!("xchg bx, bx");
        loop {
            core::arch::asm!("cli; hlt");
        }
    }
}
#[alloc_error_handler]
#[cfg(not(any(target_arch = "x86_64")))]
fn out_of_memory(_: Layout) -> ! {
    todo!("Not supported on this platform");
}

// Output macros
// TODO: print to stdout and not debug_print

#[macro_export]
macro_rules! println {
    ($($arg:tt)*) => ({
        $crate::syscall::debug_print(&format!("{}", &format_args!($($arg)*)));
    });
}

// #[macro_export]
// macro_rules! print {
//     ($($arg:tt)*) => ({
//         $crate::syscall::debug_print(&format!("{}", &format_args!($($arg)*)));
//     });
// }

// #[macro_export]
// macro_rules! println {
//     ($fmt:expr) => ($crate::print!(concat!($fmt, "\n")));
//     ($fmt:expr, $($arg:tt)*) => ($crate::print!(concat!($fmt, "\n"), $($arg)*));
// }
