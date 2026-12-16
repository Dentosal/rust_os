#![no_std]
#![deny(unused_must_use)]

extern crate alloc;

use libd7::time::chrono::{NaiveDate, NaiveDateTime};

/// Service directory path of the RTC port
pub const RTC_PORT: &str = "driver_rtc/rtc";

/// Served by driver_rtc
#[libd7::ipc::service]
pub trait Rtc {
    /// Current date and time of the CMOS clock.
    /// Its timezone isn't known, so it's naive.
    fn read() -> RtcDateTime;
}

/// A date and time, as read from the RTC.
/// As chrono types can't be transferred directly.
#[derive(Debug, Clone, Copy, PartialEq, Eq, d7rpc::RpcTransferFormat)]
pub struct RtcDateTime {
    pub year: u16,
    pub month: u8,
    pub day: u8,
    pub hours: u8,
    pub minutes: u8,
    pub seconds: u8,
}
impl RtcDateTime {
    /// `None` if the fields don't form a valid date and time
    pub fn to_chrono(self) -> Option<NaiveDateTime> {
        NaiveDate::from_ymd_opt(self.year as i32, self.month as u32, self.day as u32)?.and_hms_opt(
            self.hours as u32,
            self.minutes as u32,
            self.seconds as u32,
        )
    }
}
