//! The radio's clients, as types: the coexistence arbiter's names of
//! them.
//!
//! No owner of common power exists: Wi-Fi's power-up is Wi-Fi's own (its
//! power gate, its low-power clock, its block's reset), and everything the
//! radio's modules share is the modem clock accounting's
//! ([`crate::power::clock`]).

/// Protocol clients that can share the powered radio.
pub use oer_protocols_radio_coex::RadioClient;

mod sealed {
    pub trait RadioClientKind {}
}

/// One protocol client of the shared radio, as a type.
pub trait RadioClientKind: sealed::RadioClientKind + 'static {
    const CLIENT: RadioClient;
}

/// The IEEE 802.11 client.
#[derive(Debug)]
pub enum WifiClient {}

impl sealed::RadioClientKind for WifiClient {}
impl RadioClientKind for WifiClient {
    const CLIENT: RadioClient = RadioClient::Wifi;
}
