#![no_std]
#![deny(unused_must_use)]

extern crate alloc;

/// Service directory path of the console output port
pub const CONSOLE_PORT: &str = "consoled/console";
/// Service directory path of the keyboard input port
pub const KEYBOARD_PORT: &str = "consoled/keyboard";

/// Index of the kernel log console
pub const CONSOLE_KERNEL_LOG: u8 = 0;
/// Number of consoles: the kernel log, and ttys 1-9
pub const CONSOLE_COUNT: u8 = 10;

/// Served by consoled, used by syslogd and other writers
#[libd7::ipc::service]
pub trait Console {
    /// Write text to a console: [`CONSOLE_KERNEL_LOG`], or a tty 1-9.
    /// Out of range consoles are ignored.
    fn write(console: u8, text: &str);
}

/// Served by consoled, used by keyboard drivers
#[libd7::ipc::service]
pub trait KeyboardInput {
    /// A key was pressed or released
    fn event(keycode: u16, release: bool);
}
