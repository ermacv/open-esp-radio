//! The registration's TX calibration chain: the places its procedures
//! write, which the PHY's state holds and lends the chain whole, and the
//! proof that the chain ran to its end.
//!
//! The chain is one program (`crate::target_port`'s driver): TX DC, the
//! power detector's reference codes, the TX capacitance, a temperature
//! read, the TX power, the power detector's revision of the TX DC, the
//! D-codes and the TX IQ, in the vendor's order. Each later procedure
//! takes the earlier ones' results by reference or, of two machine words
//! or fewer, by value; the order is the proofs'.

use crate::analog::dcode::{ChannelDcodes, DcodePair};
use crate::tx::calibration::PhyTxCapOutcome;
use crate::tx::dc_offset::TxDc;
use crate::tx::iq::{PhyTxIqInitOutcome, TxIqWritten};
use crate::tx::power::PhyTxPowerOutcome;

/// The chain's places: each written whole by its procedure, each read
/// after the chain by the channel, the tracking and the diagnostic
/// snapshot.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TxResults {
    pub(crate) dc: TxDc,
    pub(crate) capacitance: PhyTxCapOutcome,
    pub(crate) power: PhyTxPowerOutcome,
    /// None until the D-codes were read.
    pub(crate) dcode: Option<ChannelDcodes>,
    pub(crate) iq: PhyTxIqInitOutcome,
}

impl TxResults {
    /// Every place before its calibration: the vendor's initial data.
    pub const UNMEASURED: Self = Self {
        dc: TxDc::UNMEASURED,
        capacitance: PhyTxCapOutcome {
            capacitance: crate::tx::calibration::TxCapacitances::ZERO,
            attenuation: crate::tx::calibration::INITIAL_ATTENUATION,
        },
        power: PhyTxPowerOutcome::UNMEASURED,
        dcode: None,
        iq: PhyTxIqInitOutcome::UNMEASURED,
    };

    /// The TX DC's place.
    pub const fn dc(&self) -> &TxDc {
        &self.dc
    }

    /// The TX capacitance's result.
    pub const fn capacitance(&self) -> &PhyTxCapOutcome {
        &self.capacitance
    }

    /// The TX power's place.
    pub const fn power(&self) -> &PhyTxPowerOutcome {
        &self.power
    }

    /// The D-codes, none until they were read.
    pub const fn dcode(&self) -> Option<ChannelDcodes> {
        self.dcode
    }

    /// The D-codes the IQ calibrations write at channel six, none until they were read.
    pub const fn channel_6_dcode(&self) -> Option<DcodePair> {
        match self.dcode {
            Some(codes) => Some(codes.channel_5),
            None => None,
        }
    }

    /// The TX IQ's place.
    pub const fn iq(&self) -> &PhyTxIqInitOutcome {
        &self.iq
    }
}

/// The proof that the chain ran to its end: made from the last
/// procedure's proof, so only a chain that wrote every place gives one.
/// The registration's Bluetooth step takes it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TxChainDone(());

impl TxChainDone {
    /// The chain's end, from the TX IQ's proof.
    pub(crate) const fn after(_iq: &TxIqWritten<'_>) -> Self {
        Self(())
    }

    /// A chain's end, for the tests of the registration's later steps.
    #[cfg(test)]
    pub(crate) const fn for_tests() -> Self {
        Self(())
    }
}
