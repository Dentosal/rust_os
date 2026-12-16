// Only x86_64 is supported. Elsewhere the crate is empty, e.g. for clippy on the host.
#![cfg(target_arch = "x86_64")]
#![no_std]
#![deny(unused_must_use)]

extern crate alloc;
extern crate libd7;

use d7_daemon_console_api::{KEYBOARD_PORT, KeyboardInputClient};
use libd7::{bootstrap, select, syscall};

mod keyboard;
mod state;

/// Disable interrupts
#[cfg(target_arch = "x86_64")]
unsafe fn cli() {
    core::arch::asm!("cli", options(nomem, nostack));
}
#[cfg(not(any(target_arch = "x86_64")))]
unsafe fn cli() {
    todo!("Not supported on this platform");
}

/// Enable interrupts
#[cfg(target_arch = "x86_64")]
unsafe fn sti() {
    core::arch::asm!("sti", options(nomem, nostack));
}
#[cfg(not(any(target_arch = "x86_64")))]
unsafe fn sti() {
    todo!("Not supported on this platform");
}

use self::keyboard::Keyboard;

/// consoled's keyboard input, through the service directory.
/// Waits until consoled has registered it.
fn connect_input() -> Option<KeyboardInputClient> {
    let Some(srv_dir) = bootstrap::srv_dir() else {
        log::warn!("ps2: no service directory");
        return None;
    };
    let tx = match srv_dir.lookup(KEYBOARD_PORT) {
        Ok(Some(tx)) => tx,
        Ok(None) => {
            log::warn!("ps2: keyboard input not found");
            return None;
        },
        Err(err) => {
            log::warn!("ps2: keyboard input lookup failed: {:?}", err);
            return None;
        },
    };
    match KeyboardInputClient::connect_public(&tx) {
        Ok(input) => Some(input),
        Err(err) => {
            log::warn!("ps2: connecting to keyboard input failed: {:?}", err);
            None
        },
    }
}

/// Send events to consoled
fn deliver(input: &Option<KeyboardInputClient>, keyboard: &mut Keyboard) {
    let events = unsafe { keyboard.poll() };
    for event in events {
        let Some(input) = input else {
            log::trace!("ps2: no keyboard input, dropping an event");
            continue;
        };
        if let Err(err) = input.event(event.keycode, event.release) {
            log::warn!("ps2: delivering a keyboard event failed: {:?}", err);
        }
    }
}

#[unsafe(no_mangle)]
fn main() -> ! {
    syscall::debug_print("PS/2 driver starting");

    // Subscribe to hardware events before initialization,
    // so that no IRQs are missed after it.
    let irq = syscall::irq_subscribe(1).unwrap();

    // Interrupts must be disabled during initialization,
    // so this wont deadlock on not-terribly-slow computers, including Qemu
    let mut keyboard = unsafe {
        cli();
        let mut k = Keyboard::new();
        k.init();
        sti();
        k
    };

    syscall::debug_print("PS/2 keyboard initialization complete");

    let input = connect_input();

    // Bytes that arrived before the subscription, if any
    deliver(&input, &mut keyboard);

    loop {
        select! {
            one(irq) => {
                let _ = irq.receive();
                deliver(&input, &mut keyboard);
            }
        }
    }
}
