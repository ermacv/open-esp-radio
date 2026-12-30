#![no_std]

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

    /// MEASURE: the words of a sounding, whole: the reports, their failures, the switches, the rates, the association, the
    /// hand's own setting, the answers' cares and the mode.
    pub fn sounding<P: oer_portable_machine_mmio::Placement>(words: &MacWords<P>) -> [u32; 8] {
        [
            words.read_rx_trigger().0,
            words.read_frequency_hop_error().0,
            words.read_bf_timing_control().0,
            words.read_bf_report_rate().0,
            words
                .read_bssid_high(oer_portable_values_bounded::Index::FIRST)
                .0,
            words.read_configuration().0,
            words.read_ersu_and_vht_control().0,
            words.read_bf_mode_control().0,
        ]
    }
}

pub mod events;
mod mac;
mod phy_words;
pub mod receive;
mod state;
pub mod transmit;

#[cfg(any(test, feature = "test-support"))]
pub use state::with_open;
pub use state::{
    Addresses, AtReset, Beside, Halted, Look, MacBusy, Off, Open, Prepared, Ready, ShowsItsBus,
    Starting, Unreset,
};

pub use registers::rx_csi_control::RxUnitsPerInterrupt;

pub use mac::{
    CCMP_MIC_BYTES, CHANNEL_BUSY_RATE, ChannelBusy, ColdPriorities, DecodeErrorStatistics,
    DelaySlot, FCS_BYTES, HangStatistics, LastBufferRule, LastBufferRules, MAC_STOP_HOLD,
    MAC_TX_ABORT_SETTLE, MINIMUM_TX_POWER, MINIMUM_TX_POWER_HIGH, MINIMUM_TX_POWER_LOW, Mac,
    MacAckLevel, MacActivity, MacAddress, MacAifsn, MacAssociationId, MacBackoff,
    MacBeamformingReportRate, MacBssid, MacBssidSet, MacCcmpKeyIdentity, MacCryptoInterface,
    MacDsssPreamble, MacHeApepLength, MacHeAssociation, MacHeBssColor, MacHeControl, MacHeDcm,
    MacHeDefaultPacketExtension, MacHeMcs, MacHeMpduLength, MacHeNetwork, MacHePacketPadding,
    MacHePacketPaddings, MacHePeerConfig, MacHeRate, MacHeSpatialReuse, MacHeTbProgram,
    MacHeTbProgramError, MacHeTbQueue, MacHeTbStatistics, MacHeTbTidLimit, MacHeTbTxDiagnostics,
    MacHeTid, MacHeTxFormat, MacHeTxParameters, MacHeTxProgram, MacHtLength, MacHtMcs, MacHtRate,
    MacHtTxFormat, MacHtTxParameters, MacHtTxProgram, MacInterfaceCipher, MacInternalTxBlockAck,
    MacKeyEntryIndex, MacLegacyLength, MacLegacyRate, MacLegacyTxParameters, MacLegacyTxProgram,
    MacLegacyTxResponse, MacMaxCoHostedBssidIndicator, MacMinimumMpduLength,
    MacMinimumMpduStartSpacing, MacOrdinaryTxQueueSnapshot, MacRxAgreement, MacRxAgreementIndex,
    MacRxAgreementWindow, MacTakenBackBit, MacTakenBackWords, MacTriggerBasedPackets,
    MacTxAbortOutcome, MacTxBlockAck, MacTxBlockAckCompletion, MacTxCollided, MacTxCompleted,
    MacTxCompletionObservation, MacTxCompletionStatus, MacTxControlFrame, MacTxDescriptorCount,
    MacTxDetail, MacTxEnd, MacTxEnds, MacTxFlow, MacTxKey, MacTxPowerCodes, MacTxProgram,
    MacTxProtection, MacTxPtiCount, MacTxPtiProgram, MacTxQueueAborted, MacTxQueueIndex,
    MacTxQueueOwnership, MacTxQueuePending, MacTxQueueSettings, MacTxTimedOut, MacTxTimeout,
    PartialRu, PrimaryStatistics, Priorities, Pti, ReceivePolicy, ReceiveStatistics,
    StationAccessPointPlan, StationPolicyMode, TX_POWER_ENTRY_COUNT, TX_TAIL_BYTES,
    TransmitStatistics, TxMic, TxPowerEntry, TxPowerIndex, TxPowerPair, TxPowerTable, TxPsdu,
    interface_index,
};
