#![no_std]
#![forbid(unsafe_code)]

//! The power block of Espressif's modem: Wi-Fi's timers with their interrupt bank, and the
//! low-power timer, which is Bluetooth's. The unit names no chip: a chip's register model makes
//! the instance a type, binds what the block asks for, and says which divisions have an owner.
//!
//! - [`WifiPowerWords`]: the four TSFs' words, the station's TBTT, the slow clock's calibration, the
//!   register DMA's link and the beacon's priorities, with the life of the timers that run in them;
//! - [`MacPowerInterruptRegisters`]: Wi-Fi's interrupt bank;
//! - [`MacLocalTime`]: the read of the free-running counter.
//!
//! No operation waits. When one may be called is its caller's: the words answer behind the block's
//! open clock alone.
//!
//! [`registers`] is rendered from the unit's facts (`../facts/`): each register's fields, and
//! each division's type with its accessors.

#[cfg(test)]
extern crate std;

/// What the unit's facts say of each word, for a test's journal.
#[cfg(test)]
pub mod facts {
    include!(concat!(env!("OUT_DIR"), "/words.rs"));
}

/// The registers and the divisions, rendered from the unit's facts.
#[expect(
    clippy::fn_params_excessive_bools,
    reason = "generated, for good: the value form of a one-bit field (`assign_`) takes the bit's value, one fact and not a choice of behaviour; a literal has the pair without an argument"
)]
pub mod registers {
    include!(concat!(env!("OUT_DIR"), "/registers.rs"));
}

mod beacon;
mod interrupt;
mod local_time;
mod regdma;
mod slow_clock;
mod softap_tsf;
#[cfg(test)]
mod tests;
mod tsf;
mod wifi;

pub use beacon::{RxBeaconPriority, RxBeaconSpan};
pub use interrupt::{
    MacPowerInterruptCause, MacPowerInterruptObservation, MacPowerInterruptRegisters,
    MacPowerInterruptSnapshot,
};
pub use local_time::{MAC_TIME_RATE, MacLocalTime, MacTime};
pub use slow_clock::SlowClockPeriod;
pub use tsf::{
    AccessPointTsf, AccessPointTsfInstant, StaTbttInterval, StaTbttLead, StaTbttLeads,
    StaTbttSchedule, StationTsf, StationTsfInstant,
};
pub use wifi::WifiPowerWords;
