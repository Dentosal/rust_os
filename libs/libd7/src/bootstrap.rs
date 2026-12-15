//! Capability bootstrap
//!
//! Every process (unless built with `custom-bootstrap-channel`) receives
//! exactly one message on its bootstrap channel (capability slot 0) before `main`
//! runs. The data of that message is a [`BootstrapCapabilities`] bitmask as a
//! little-endian `u64`, and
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
    use core::convert::TryInto;

    use super::BootstrapCapabilities;
    use crate::{
        capability::Capability,
        ipc::{Receiver, Sender},
        process::Process,
    };

    /// Handles that are shared by the whole process
    struct Shared {
        stdout: Option<Sender>,
        stderr: Option<Sender>,
        this_process: Option<Process>,
        srv_dir: Option<Sender>,
    }

    /// Set once by `bootstrap`, before `main` runs
    static SHARED: spin::Once<Shared> = spin::Once::new();

    /// Stdin has a single owner, as concurrent receivers would get
    /// messages in an unpredictable order
    static STDIN: spin::Mutex<Option<Receiver>> = spin::Mutex::new(None);

    fn shared() -> &'static Shared {
        SHARED.get().expect("Bootstrap handles not received yet")
    }

    /// Service directory, if given by the parent process
    pub fn srv_dir() -> Option<&'static Sender> {
        shared().srv_dir.as_ref()
    }

    /// Standard output, if given by the parent process
    pub fn stdout() -> Option<&'static Sender> {
        shared().stdout.as_ref()
    }

    /// Standard error, if given by the parent process
    pub fn stderr() -> Option<&'static Sender> {
        shared().stderr.as_ref()
    }

    /// Control handle of this process, if given by the parent process
    pub fn this_process() -> Option<&'static Process> {
        shared().this_process.as_ref()
    }

    /// Claim standard input. Returns `None` if it was not given or is already claimed.
    pub fn take_stdin() -> Option<Receiver> {
        STDIN.lock().take()
    }

    /// Receive and store the bootstrap message. Called from `_start` before `main`.
    pub(crate) fn bootstrap() {
        let bootstrap_channel = unsafe { Receiver::from_cap_slot(0) };
        let (data, caps) = bootstrap_channel
            .receive()
            .expect("Failed to read bootstrap channel message");

        let bits = u64::from_le_bytes(
            data.as_slice()
                .try_into()
                .unwrap_or_else(|_| panic!("Invalid bootstrap message length {}", data.len())),
        );
        let flags = BootstrapCapabilities::from_bits(bits)
            .unwrap_or_else(|| panic!("Unknown bootstrap capability flags: {:#x}", bits));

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

        // Safety: the sender declares the types of the capabilities using the flags.
        // The order of these must match the bit order of the flags.
        unsafe {
            *STDIN.lock() = take(BootstrapCapabilities::STDIN).map(|s| Receiver::from_cap_slot(s));
            SHARED.call_once(|| Shared {
                stdout: take(BootstrapCapabilities::STDOUT).map(|s| Sender::from_cap_slot(s)),
                stderr: take(BootstrapCapabilities::STDERR).map(|s| Sender::from_cap_slot(s)),
                this_process: take(BootstrapCapabilities::THIS_PROCESS)
                    .map(|s| Process::from_cap_slot(s)),
                srv_dir: take(BootstrapCapabilities::SRVDIR).map(|s| Sender::from_cap_slot(s)),
            });
        }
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
        syscall::ipc_send(channel, &flags.bits().to_le_bytes(), &refs, true)
    }
}
