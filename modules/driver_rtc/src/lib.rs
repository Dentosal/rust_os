//! CMOS RTC support

// Only x86_64 is supported. Elsewhere the crate is empty, e.g. for clippy on the host.
#![cfg(target_arch = "x86_64")]
#![no_std]
#![deny(unused_must_use)]

extern crate alloc;
extern crate libd7;

use alloc::boxed::Box;
use cpuio::UnsafePort;

use d7_daemon_service_api::{ROUTING_LOOKUP, RoutingClient};
use d7_driver_rtc_api::{RtcDateTime, RtcServerBuilder};
use libd7::{bootstrap, select};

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

const NMI_DISABLE_BIT: u8 = 1 << 7;
const PORT_REGSEL: u16 = 0x70;
const PORT_VALUE: u16 = 0x71;

fn read_register(register_number: u8) -> u8 {
    assert!(register_number < !NMI_DISABLE_BIT);
    // Safety: register numbers checked by the above asserts
    unsafe {
        // Select port
        UnsafePort::<u8>::new(PORT_REGSEL).write(NMI_DISABLE_BIT | register_number);
        UnsafePort::<u8>::new(PORT_VALUE).read()
    }
}

#[derive(Debug, Clone, Copy)]
enum Mode {
    Binary,
    Bcd,
}
impl Mode {
    /// https://wiki.osdev.org/CMOS#Format_of_Bytes
    fn to_bin(self, v: u8) -> u8 {
        match self {
            Self::Binary => v,
            Self::Bcd => ((v & 0xf0) >> 1) + ((v & 0xf0) >> 3) + (v & 0xf),
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum HoursMode {
    _12,
    _24,
}
impl HoursMode {
    fn to_24h(self, v: u8) -> u8 {
        match self {
            Self::_24 => v,
            Self::_12 => {
                let pm = v & (1 << 7) != 0;
                let m = v & !(1 << 7);
                assert!(m != 0); // 12h clock has no zero
                assert!(m <= 12);
                if pm {
                    if m == 12 { 12 } else { m + 12 }
                } else {
                    if m == 12 { 0 } else { m }
                }
            },
        }
    }
}

/// https://wiki.osdev.org/CMOS#Format_of_Bytes
fn read_config() -> (Mode, HoursMode) {
    let b = read_register(0x0b);
    (
        if b & (1 << 2) != 0 {
            Mode::Binary
        } else {
            Mode::Bcd
        },
        if b & (1 << 1) != 0 {
            HoursMode::_24
        } else {
            HoursMode::_12
        },
    )
}

/// https://wiki.osdev.org/CMOS#RTC_Update_In_Progress
fn is_update_in_progress() -> bool {
    read_register(0x0a) & (1 << 7) != 0
}

#[derive(Clone, Copy, PartialEq)]
struct TimeRegisterSnapshot {
    seconds: u8,
    minutes: u8,
    hours: u8,
    day: u8,
    month: u8,
    year_last_digits: u8,
    maybe_century: u8,
}
impl TimeRegisterSnapshot {
    fn read((mode, hoursf): (Mode, HoursMode)) -> Self {
        Self {
            seconds: mode.to_bin(read_register(0x00)),
            minutes: mode.to_bin(read_register(0x02)),
            hours: hoursf.to_24h(mode.to_bin(read_register(0x04))),
            day: mode.to_bin(read_register(0x07)),
            month: mode.to_bin(read_register(0x08)),
            year_last_digits: mode.to_bin(read_register(0x09)),
            maybe_century: mode.to_bin(read_register(0x32)),
        }
    }
}

/// https://wiki.osdev.org/CMOS#Getting_Current_Date_and_Time_from_RTC
/// Timezone of RTC is not known, so the result is naive.
/// On some platforms (notably emulators) it is knwon, so...
/// TODO: if timezone is known, include it in the result
fn get_current_time(config: (Mode, HoursMode)) -> RtcDateTime {
    log::debug!("Reading RTC value");
    // Do the reading in a tight loop with interrupts disabled,
    // to make sure we read the value consistently, even when
    // the CMOS chip updates the value during the read
    unsafe {
        cli();
    }
    let t = loop {
        if is_update_in_progress() {
            continue;
        }
        let a = TimeRegisterSnapshot::read(config);
        if is_update_in_progress() {
            continue;
        }
        let b = TimeRegisterSnapshot::read(config);
        if a == b {
            break a;
        }
    };
    unsafe {
        sti();
    }

    assert!(t.seconds < 60); // Do not allow leap seconds
    assert!(t.minutes < 60);
    assert!(t.hours < 24);
    assert!(t.day != 0 && t.day <= 31);
    assert!(t.month != 0 && t.month <= 12);

    let year = if t.maybe_century == 0 {
        2000 + (t.year_last_digits as u16)
    } else {
        log::debug!("maybe_century = {}", t.maybe_century);
        assert!(t.maybe_century >= 20);
        100 * (t.maybe_century as u16) + (t.year_last_digits as u16)
    };

    let result = RtcDateTime {
        year,
        month: t.month,
        day: t.day,
        hours: t.hours,
        minutes: t.minutes,
        seconds: t.seconds,
    };
    assert!(result.to_chrono().is_some(), "RTC: invalid date/time");
    result
}

#[unsafe(no_mangle)]
fn main() -> ! {
    log::debug!("RTC driver starting");

    let config = read_config();

    log::trace!("RTC clock configuration {:?}", config);
    log::trace!(
        "RTC time on startup {:?}",
        get_current_time(config).to_chrono()
    );

    // Read requests
    let rtc = RtcServerBuilder {
        read: Box::new(move || get_current_time(config)),
    }
    .start();

    // Port "driver_rtc/rtc" for clients.
    // A public sender, as each user connects with it for a sender of its own.
    let routing = bootstrap::srv_dir()
        .expect("No service directory")
        .lookup(ROUTING_LOOKUP)
        .expect("call to lookup failed")
        .expect("Routing sender not available");
    let routing = RoutingClient::connect(routing).expect("Connecting to routing failed");
    routing
        .register_port("rtc", rtc.make_public_client())
        .expect("call to register_port failed")
        .expect("Registering port rtc failed");

    log::debug!("RTC driver running");

    loop {
        select! {
            one(rtc.receiver()) => match rtc.receiver().receive() {
                Ok((data, caps, badge)) => rtc.on_message(data, caps, badge),
                Err(err) => log::warn!("Receiving from clients failed: {:?}", err),
            }
        }
    }
}
