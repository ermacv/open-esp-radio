//! Coexistence as the radio domain holds it.
//!
//! The priority of a coexistence event is the family's vendor table
//! ([`CoexPtiTable::VENDOR`]), a constant; every protocol
//! programs its own MAC PTI fields from it. A PTI value does not report RF
//! admission or grant revocation: the hardware arbitrates by priority and
//! gives the CPU no grant acknowledgement.
//!
//! Timer 5 carries the PHY's request ([`PhyLoan`](crate::radio::domain::PhyLoan) lends it); no
//! other coexistence timer is programmed.

/// The event priority table every Espressif chip
/// shares: a constant.
pub use oer_soc_espressif_family_radio_coex::{
    COEX_EVENT_COUNT, CoexEventId, CoexPti, CoexPtiTable,
};
