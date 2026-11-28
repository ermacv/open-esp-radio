//! The radio's members, as types of the split: each with its modem clock
//! module and its coexistence name.
//!
//! No owner of common power exists: Wi-Fi's power-up is Wi-Fi's own (its
//! power gate, its low-power clock, its block's reset), and everything the
//! radio's modules share is the modem clock accounting's
//! ([`crate::power::clock`]).

/// Protocol clients that can share the powered radio.
pub use oer_protocols_radio_coex::RadioClient;

mod sealed {
    pub trait RadioMember {}
}

/// One member of the shared radio, as a type of the split: the split hands
/// it its partition and its coexistence state. A second radio is a second
/// member type, with its module and its name; the build's bounds count it.
pub trait RadioMember: sealed::RadioMember + 'static {
    /// The coexistence arbiter's name of the member.
    const CLIENT: RadioClient;
    /// The modem clock module the member holds while it is clocked.
    const MODULE: crate::power::clock::ModemClockModule;
}

/// The IEEE 802.11 member.
#[derive(Debug)]
pub enum WifiMember {}

impl sealed::RadioMember for WifiMember {}
impl RadioMember for WifiMember {
    const CLIENT: RadioClient = RadioClient::Wifi;
    const MODULE: crate::power::clock::ModemClockModule =
        crate::power::clock::ModemClockModule::Wifi;
}
