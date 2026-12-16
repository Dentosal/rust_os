//! Console driver.
//! Manages VGA buffer and the keyboard.
//!
//! Has normal tty-consoles in 1-9 and kerenl log in 0.
//! The active console can be switched with `ctrl-alt-number`.
//!
//! TODO: color support

#![no_std]
#![deny(unused_must_use)]
#![allow(clippy::needless_range_loop)]

#[macro_use]
extern crate alloc;

#[macro_use]
extern crate libd7;

use alloc::boxed::Box;
use alloc::vec::Vec;
use core::cell::RefCell;
use core::ptr::NonNull;
use core::slice;
use hashbrown::HashSet;

use d7_daemon_console_api::{
    CONSOLE_COUNT, CONSOLE_KERNEL_LOG, ConsoleServerBuilder, KeyboardInputServerBuilder,
};
use d7_daemon_service_api::{ROUTING_LOOKUP, RoutingClient};
use libd7::{
    VirtAddr, bootstrap, d7abi::MemoryProtectionFlags,
    d7abi::ipc::protocol::keyboard::KeyboardEvent, select, syscall,
};

mod keyboard;
mod vga;
mod virtual_console;

use self::keyboard::Keyboard;
use self::virtual_console::VirtualConsole;

/// Read a file from the initrd, through init
fn fetch_initrd_file(path: &str) -> Option<Vec<u8>> {
    let srv_dir = bootstrap::srv_dir().unwrap();
    let initrd = srv_dir
        .lookup("init/initrd")
        .expect("call to lookup failed")
        .expect("initrd service not found");
    let client =
        d7_init_api::InitRDClient::connect_public(&initrd).expect("initrd connection failed");

    let (len, cap) = client.read(path).expect("initrd messaging failed")?;
    let len = len as usize;

    let vp = VirtAddr::new(0x3000_0000_0000); // HACK
    unsafe {
        syscall::mem_map(&cap, vp, MemoryProtectionFlags::READ).unwrap();
        let contents = slice::from_raw_parts(vp.as_ptr::<u8>(), len).to_vec();
        syscall::mem_unmap(&cap).unwrap();
        Some(contents)
    }
}

struct State {
    consoles: Vec<VirtualConsole>,
    active_index: usize,
    keyboard: Keyboard,
    vga_buffer: NonNull<vga::Buffer>,
}
impl State {
    fn write(&mut self, console: u8, text: &str) {
        let index = console as usize;
        let Some(console) = self.consoles.get_mut(index) else {
            log::warn!("Write to unknown console {}", index);
            return;
        };
        console.output.write_str(text.as_bytes());
        if index == self.active_index {
            console.render(&mut self.vga_buffer);
        }
    }

    fn keyboard_event(&mut self, event: KeyboardEvent) {
        let action = self.keyboard.process_event(event);

        let mut mods_ctrl = HashSet::new();
        mods_ctrl.insert(d7keymap::KeySymbol::new("LeftCtrl"));
        if let self::keyboard::EventAction::Unmatched(k, mods) = &action {
            if mods == &mods_ctrl {
                if let Ok(number) = k.as_str().parse::<usize>() {
                    if number < self.consoles.len() {
                        self.active_index = number;
                    }
                }
            }
        }

        if self.active_index != CONSOLE_KERNEL_LOG as usize {
            self.consoles[self.active_index]
                .input
                .keyboard_event(action);
        }

        self.consoles[self.active_index].render(&mut self.vga_buffer);
    }
}

#[unsafe(no_mangle)]
fn main() -> ! {
    println!("Console daemon starting");

    let keycodes_json = fetch_initrd_file("keycodes.json").expect("keycodes.json missing");
    let keymap_json = fetch_initrd_file("keymap.json").expect("keymap.json missing");

    let state = RefCell::new(State {
        consoles: (0..CONSOLE_COUNT).map(|_| VirtualConsole::new()).collect(),
        active_index: CONSOLE_KERNEL_LOG as usize, // Kernel log active by default
        keyboard: Keyboard::new(&keycodes_json, &keymap_json),
        vga_buffer: unsafe { vga::get_hardware_buffer() },
    });

    {
        let mut s = state.borrow_mut();
        let s = &mut *s;
        s.consoles[s.active_index].render(&mut s.vga_buffer);
    }

    // Writers, e.g. syslogd
    let console = ConsoleServerBuilder {
        write: Box::new(|console: u8, text: &str| state.borrow_mut().write(console, text)),
    }
    .start();

    // Keyboard drivers
    let keyboard = KeyboardInputServerBuilder {
        event: Box::new(|keycode: u16, release: bool| {
            state
                .borrow_mut()
                .keyboard_event(KeyboardEvent { release, keycode })
        }),
    }
    .start();

    // Ports "consoled/console" and "consoled/keyboard".
    // Public senders, as each user connects with them for a sender of its own.
    let routing = bootstrap::srv_dir()
        .expect("No service directory")
        .lookup(ROUTING_LOOKUP)
        .expect("call to lookup failed")
        .expect("Routing sender not available");
    let routing = RoutingClient::connect(routing).expect("Connecting to routing failed");
    for (name, tx) in [
        ("console", console.make_public_client()),
        ("keyboard", keyboard.make_public_client()),
    ] {
        routing
            .register_port(name, tx)
            .expect("call to register_port failed")
            .unwrap_or_else(|err| panic!("Registering port {} failed: {:?}", name, err));
    }

    println!("consoled running");

    loop {
        select! {
            one(console.receiver()) => match console.receiver().receive() {
                Ok((data, caps, badge)) => console.on_message(data, caps, badge),
                Err(err) => log::warn!("Receiving from writers failed: {:?}", err),
            },
            one(keyboard.receiver()) => match keyboard.receiver().receive() {
                Ok((data, caps, badge)) => keyboard.on_message(data, caps, badge),
                Err(err) => log::warn!("Receiving from keyboard failed: {:?}", err),
            }
        }
    }
}
