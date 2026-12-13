//! Capability bootstrap
//!
//! Every process (unless built with `custom-bootstrap-channel`) receives
//! exactly one message on its bootstrap channel (capability slot 0) before `main`
//! runs. The selector of that message is a [`BootstrapCapabilities`] bitmask, and
//! the attached capabilities are the corresponding handles, in the order of the
//! bits, lowest bit first.

use alloc::vec::Vec;

use crate::{
    capability::{Capability, RawCapability},
    ipc::{SendCapability, Sender},
    syscall::{self, SyscallResult},
};

bitflags::bitflags! {
    /// Bootstrap capabilites used by libd7 spawning APIs
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct BootstrapCapabilities: u64 {
        // stdio
        const STDIN             = (1 << 0);
        const STDOUT            = (1 << 1);
        const STDERR            = (1 << 2);
        // process self handle
        const THIS_PROCESS      = (1 << 3);
        // service directory
        const SRVDIR            = (1 << 4);
    }
}

#[cfg(not(feature = "custom-bootstrap-channel"))]
pub use self::receive::*;

/// Receiving side, replaced by custom handling with `custom-bootstrap-channel`
#[cfg(not(feature = "custom-bootstrap-channel"))]
mod receive {
    use super::BootstrapCapabilities;
    use crate::{
        capability::{Capability, RawCapability},
        ipc::{Receiver, Sender},
        process::Process,
    };

    /// Handles received through the bootstrap channel
    pub struct Handles {
        pub stdin: Option<Receiver>,
        pub stdout: Option<Sender>,
        pub stderr: Option<Sender>,
        pub this_process: Option<Process>,
        pub srv_dir: Option<RawCapability>,
    }

    /// Capability slots received through the bootstrap channel and not yet claimed.
    ///
    /// Only the raw slot numbers are stored here: slots are process-wide, so they can
    /// be shared between threads. The typed handles are `!Send`, so ownership of each
    /// one is handed out exactly once, to whichever thread claims it.
    struct Slots {
        stdin: Option<u32>,
        stdout: Option<u32>,
        stderr: Option<u32>,
        this_process: Option<u32>,
        srv_dir: Option<u32>,
    }

    static SLOTS: spin::Mutex<Slots> = spin::Mutex::new(Slots {
        stdin: None,
        stdout: None,
        stderr: None,
        this_process: None,
        srv_dir: None,
    });

    // Safety (all `take_*` functions): slots are stored in `bootstrap` only with the type
    // the sender declared for them, and each one is removed when claimed, so there is
    // never more than one handle for a slot.

    pub fn take_stdin() -> Option<Receiver> {
        let slot = SLOTS.lock().stdin.take()?;
        Some(unsafe { Receiver::from_cap_slot(slot) })
    }
    pub fn take_stdout() -> Option<Sender> {
        let slot = SLOTS.lock().stdout.take()?;
        Some(unsafe { Sender::from_cap_slot(slot) })
    }
    pub fn take_stderr() -> Option<Sender> {
        let slot = SLOTS.lock().stderr.take()?;
        Some(unsafe { Sender::from_cap_slot(slot) })
    }
    pub fn take_this_process() -> Option<Process> {
        let slot = SLOTS.lock().this_process.take()?;
        Some(unsafe { Process::from_cap_slot(slot) })
    }
    pub fn take_srv_dir() -> Option<RawCapability> {
        let slot = SLOTS.lock().srv_dir.take()?;
        Some(unsafe { RawCapability::from_cap_slot(slot) })
    }

    /// Claim all remaining bootstrap handles at once
    pub fn take_all() -> Handles {
        Handles {
            stdin: take_stdin(),
            stdout: take_stdout(),
            stderr: take_stderr(),
            this_process: take_this_process(),
            srv_dir: take_srv_dir(),
        }
    }

    /// Receive and store the bootstrap message. Called from `_start` before `main`.
    pub(crate) fn bootstrap() {
        let bootstrap_channel = unsafe { Receiver::from_cap_slot(0) };
        let (selector, caps) = bootstrap_channel
            .receive()
            .expect("Failed to read bootstrap channel message");

        let flags = BootstrapCapabilities::from_bits(selector)
            .unwrap_or_else(|| panic!("Unknown bootstrap capability flags: {:#x}", selector));

        assert_eq!(
            caps.len(),
            flags.bits().count_ones() as usize,
            "Bootstrap capability count does not match flags {:?}",
            flags
        );

        let mut caps = caps.into_iter();
        let mut take = |flag: BootstrapCapabilities| -> Option<u32> {
            flags
                .contains(flag)
                .then(|| caps.next().expect("count checked above").cap_slot())
        };

        // The order of these must match the bit order of the flags
        let mut slots = SLOTS.lock();
        slots.stdin = take(BootstrapCapabilities::STDIN);
        slots.stdout = take(BootstrapCapabilities::STDOUT);
        slots.stderr = take(BootstrapCapabilities::STDERR);
        slots.this_process = take(BootstrapCapabilities::THIS_PROCESS);
        slots.srv_dir = take(BootstrapCapabilities::SRVDIR);
    }
}

/// Capabilities to be sent to a new process over its bootstrap channel.
/// Each capability is either moved or copied to the new process.
#[derive(Default)]
pub struct BootstrapSend<'a> {
    pub stdin: Option<(SendCapability, &'a crate::ipc::Receiver)>,
    pub stdout: Option<(SendCapability, &'a Sender)>,
    pub stderr: Option<(SendCapability, &'a Sender)>,
    pub this_process: Option<(SendCapability, &'a crate::process::Process)>,
    pub srv_dir: Option<(SendCapability, &'a Sender)>,
}

impl BootstrapSend<'_> {
    /// Send the bootstrap message to a new process.
    /// `channel` is the bootstrap channel sender returned by [`syscall::exec`].
    pub fn send(self, channel: &Sender) -> SyscallResult<()> {
        fn entry<C: Capability>(
            flags: &mut BootstrapCapabilities, caps: &mut Vec<(SendCapability, RawCapability)>,
            flag: BootstrapCapabilities, item: Option<(SendCapability, &C)>,
        ) {
            if let Some((mode, cap)) = item {
                flags.insert(flag);
                // Safety: a temporary alias of a valid capability, only used for sending
                caps.push((mode, unsafe {
                    RawCapability::from_cap_slot(cap.cap_slot())
                }));
            }
        }

        let mut flags = BootstrapCapabilities::empty();
        let mut caps = Vec::new();
        // Must be in the bit order of the flags
        entry(
            &mut flags,
            &mut caps,
            BootstrapCapabilities::STDIN,
            self.stdin,
        );
        entry(
            &mut flags,
            &mut caps,
            BootstrapCapabilities::STDOUT,
            self.stdout,
        );
        entry(
            &mut flags,
            &mut caps,
            BootstrapCapabilities::STDERR,
            self.stderr,
        );
        entry(
            &mut flags,
            &mut caps,
            BootstrapCapabilities::THIS_PROCESS,
            self.this_process,
        );
        entry(
            &mut flags,
            &mut caps,
            BootstrapCapabilities::SRVDIR,
            self.srv_dir,
        );

        let refs: Vec<(SendCapability, &RawCapability)> =
            caps.iter().map(|(mode, cap)| (*mode, cap)).collect();
        syscall::ipc_send(channel, flags.bits(), &refs, true)
    }
}
