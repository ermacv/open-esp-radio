#![no_std]
#![forbid(unsafe_code)]

//! Espressif's Wi-Fi MAC. The unit names no chip: a chip's register model
//! makes its instance a type, binds the clocks, the reset and the interrupt it
//! asks for, names the memory its descriptors lie in, and says which divisions
//! have an owner.
//!
//! [`registers`] is rendered from the unit's facts (`../facts/`): each
//! register's fields, each division's type with its accessors, and in
//! `registers::layouts` the descriptors and the words the MAC reads and writes
//! in RAM. A layout that holds an address names the memory it lies in, and so
//! does the writer of a register that takes one.

#[cfg(test)]
extern crate std;

/// The registers, the divisions and the layouts, rendered from the unit's
/// facts.
#[expect(
    clippy::fn_params_excessive_bools,
    reason = "generated, for good: the value form of a one-bit field (`assign_`) takes the bit's value, one fact and not a choice of behaviour; a literal has the pair without an argument"
)]
pub mod registers {
    include!(concat!(env!("OUT_DIR"), "/registers.rs"));
}

mod mac;

pub use mac::{
    ColdPriorities, ColdStart, DecodeErrorStatistics, DecodeErrorStatisticsDelta, DelaySlot,
    HangStatistics, HangStatisticsDelta, MINIMUM_TX_POWER_DBM, MINIMUM_TX_POWER_HIGH,
    MINIMUM_TX_POWER_LOW, Mac, PartialRu, PrimaryStatistics, PrimaryStatisticsDelta, Priorities,
    Pti, ReceivePolicy, ReceiveStatistics, StationAccessPointPlan, StationPolicyMode,
    TX_POWER_ENTRY_COUNT, TransmitStatistics, TxPowerEntry, TxPowerIndex, TxPowerPair,
    TxPowerTable, interface_index,
};
