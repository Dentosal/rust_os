//! Syslog daemon.
//! Combines kernel and service logs, writes to disk and console.
//!
//! TODO: more find-grained system calls, to only remove the data when it
//! has been written on the disk.

#![no_std]
#![deny(unused_must_use)]

#[macro_use]
extern crate alloc;

#[macro_use]
extern crate libd7;

use alloc::string::String;
use alloc::vec::Vec;

use d7_daemon_console_api::{CONSOLE_KERNEL_LOG, CONSOLE_PORT, ConsoleClient};
use libd7::{bootstrap, syscall};

/// Text sent to the console in one message, at most.
/// Well under the IPC message size limit.
const SEND_CHUNK_SIZE: usize = 0x1000;

/// consoled's console port, through the service directory.
/// Waits until consoled has registered it.
fn connect_console() -> Option<ConsoleClient> {
    let Some(srv_dir) = bootstrap::srv_dir() else {
        log::warn!("syslogd: no service directory");
        return None;
    };
    let tx = match srv_dir.lookup(CONSOLE_PORT) {
        Ok(Some(tx)) => tx,
        Ok(None) => {
            log::warn!("syslogd: console not found");
            return None;
        },
        Err(err) => {
            log::warn!("syslogd: console lookup failed: {:?}", err);
            return None;
        },
    };
    match ConsoleClient::connect_public(&tx) {
        Ok(console) => Some(console),
        Err(err) => {
            log::warn!("syslogd: connecting to console failed: {:?}", err);
            None
        },
    }
}

#[unsafe(no_mangle)]
fn main() -> ! {
    println!("Syslog daemon starting");

    let mut console = connect_console();

    let mut read_buffer = [0u8; 0x1_0000];
    let mut send_buffer: String = String::new();
    let mut line_buffer: Vec<u8> = Vec::new();

    loop {
        let count = syscall::kernel_log_read(&mut read_buffer).unwrap();
        if count != 0 {
            for &byte in &read_buffer[..count] {
                if byte == b'\n' {
                    send_buffer.push_str(&String::from_utf8_lossy(&line_buffer));
                    send_buffer.push('\n');
                    line_buffer.clear();

                    if send_buffer.len() >= SEND_CHUNK_SIZE {
                        send_to_console(&mut console, &send_buffer);
                        send_buffer.clear();
                    }
                } else {
                    line_buffer.push(byte);
                }
            }

            if !send_buffer.is_empty() {
                send_to_console(&mut console, &send_buffer);
                send_buffer.clear();
            }

            assert!(line_buffer.len() < 1000, "Line buffer overflow");
        }

        // Sleep if there is no buffer left
        if count < read_buffer.len() {
            // TODO: increase poll frequency
            syscall::sched_sleep_ns(1_000_000_000).unwrap();
        }
    }
}

fn send_to_console(console: &mut Option<ConsoleClient>, text: &str) {
    // TODO: write to disk as well
    let Some(c) = console else {
        return;
    };
    if let Err(err) = c.write(CONSOLE_KERNEL_LOG, text) {
        // Stop forwarding, as the error is logged, and would end up here again
        *console = None;
        log::warn!(
            "syslogd: console write failed, not forwarding anymore: {:?}",
            err
        );
    }
}
