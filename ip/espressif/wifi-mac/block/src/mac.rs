//! The MAC's one owner.

use oer_portable_machine_mmio::Placement;

use crate::registers;

mod antenna_init;
mod beacon_filter;
mod beamforming_report;
mod coex_init;
mod cold_start;
mod enable;
mod he_association;
mod he_init;
mod he_init_suffix;
mod interface_address;
mod interrupts;
mod keys;
mod last_rx_buffer;
mod promiscuous;
mod receive_agreements;
mod receive_policy;
mod receive_statistics;
mod stop;
mod tail;
mod taken_back;
mod transmit;
mod transmit_power;
mod transmit_statistics;
mod trigger;
mod trigger_queue;
mod txrx_init;
mod values;

pub use beamforming_report::MacBeamformingReportRate;
pub use coex_init::{ColdPriorities, Priorities, Pti};
pub(crate) use cold_start::ColdStart;
pub use he_association::{
    MacAssociationId, MacBssidSet, MacHeAssociation, MacHeDefaultPacketExtension, MacHeNetwork,
    MacHePacketPadding, MacHePacketPaddings, MacHePeerConfig, MacMaxCoHostedBssidIndicator,
    MacMinimumMpduStartSpacing,
};
pub use he_init_suffix::{MINIMUM_TX_POWER, MINIMUM_TX_POWER_HIGH, MINIMUM_TX_POWER_LOW};
pub use interface_address::interface_index;
pub use keys::{MacCcmpKeyIdentity, MacCryptoInterface, MacInterfaceCipher};
pub use last_rx_buffer::{LastBufferRule, LastBufferRules};
pub use receive_agreements::{
    MacInternalTxBlockAck, MacRxAgreement, MacRxAgreementIndex, MacRxAgreementWindow,
};
pub use receive_policy::{ReceivePolicy, StationAccessPointPlan, StationPolicyMode};
pub use receive_statistics::{
    CHANNEL_BUSY_RATE, ChannelBusy, DecodeErrorStatistics, HangStatistics, PrimaryStatistics,
    ReceiveStatistics,
};
pub use stop::{MAC_STOP_HOLD, MacActivity};
pub use taken_back::{MacTakenBackBit, MacTakenBackWords};
pub use transmit::{
    AIR, ARMED, CCMP_MIC_BYTES, CONTENDS, FCS_BYTES, FREE, LINKED, MAC_TX_ABORT_SETTLE,
    MacAckLevel, MacAifsn, MacBackoff, MacDsssPreamble, MacHeApepLength, MacHeControl, MacHeDcm,
    MacHeMcs, MacHeRate, MacHeSpatialReuse, MacHeTxFormat, MacHeTxParameters, MacHeTxProgram,
    MacHtLength, MacHtMcs, MacHtRate, MacHtTxFormat, MacHtTxParameters, MacHtTxProgram,
    MacLegacyLength, MacLegacyRate, MacLegacyTxParameters, MacLegacyTxProgram, MacLegacyTxResponse,
    MacMinimumMpduLength, MacOrdinaryTxQueueSnapshot, MacTriggerBasedPackets, MacTxAbortOutcome,
    MacTxBlockAck, MacTxBlockAckCompletion, MacTxCollided, MacTxCompleted,
    MacTxCompletionObservation, MacTxCompletionStatus, MacTxControlFrame, MacTxDescriptorCount,
    MacTxDetail, MacTxEnd, MacTxEnds, MacTxFlow, MacTxKey, MacTxPowerCodes, MacTxProgram,
    MacTxProtection, MacTxPtiProgram, MacTxQueueAborted, MacTxQueueOwnership, MacTxQueuePending,
    MacTxQueueSettings, MacTxTimedOut, MacTxTimeout, NDP, PLACE, SHAPE, TX_TAIL_BYTES, TxMic,
    TxPsdu, WEAKER, WORD,
};
pub use transmit_power::{
    LEAST, PartialRu, TX_POWER_ENTRY_COUNT, TxPowerEntry, TxPowerIndex, TxPowerPair, TxPowerTable,
};
pub use transmit_statistics::TransmitStatistics;
pub use trigger::{MacHeTbStatistics, MacHeTbTxDiagnostics, MacHeTid};
pub use trigger_queue::{
    MacHeMpduLength, MacHeTbProgram, MacHeTbProgramError, MacHeTbQueue, MacHeTbTidLimit,
};
pub use txrx_init::DelaySlot;
pub use values::{
    MacAddress, MacBssid, MacHeBssColor, MacKeyEntryIndex, MacTxPtiCount, MacTxQueueIndex,
};

/// The MAC: every word of its block but the receive walker's
/// ([`registers::RxDma`]) and the three its
/// reset shares with the PHY's owner. Each of those has an owner of its
/// own.
///
/// Its operations are its methods, and no other code writes a word of it: a chip gives its words
/// away as the MAC is put together.
///
/// ```compile_fail,E0616
/// use oer_ip_espressif_wifi_mac_block::Mac;
/// use oer_portable_machine_mmio::Placement;
/// fn word<P: Placement>(mac: &mut Mac<P>) {
///     let _ = mac.words.read_control();
/// }
/// ```
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct Mac<P: Placement> {
    pub(crate) words: registers::MacWords<P>,
    /// The first interrupt bank's events, which its handler has too.
    pub(crate) interrupt_events: registers::InterruptEvents<P>,
    /// The second bank's, which nobody serves.
    pub(crate) second_interrupt_events: registers::SecondInterruptEvents<P>,
}

impl<P: Placement> Mac<P> {
    /// The MAC of its words, their clock on ([`Off::clocked`](crate::Off::clocked)).
    pub(crate) const fn of(
        words: registers::MacWords<P>,
        interrupt_events: registers::InterruptEvents<P>,
        second_interrupt_events: registers::SecondInterruptEvents<P>,
    ) -> Self {
        Self {
            words,
            interrupt_events,
            second_interrupt_events,
        }
    }
}

#[cfg(any(test, feature = "test-support"))]
impl<'a, H: oer_portable_machine_mmio::hook::Hook, I: oer_portable_machine_mmio::Instance>
    Mac<oer_portable_machine_mmio::hook::Hooked<'a, H, I>>
{
    /// The MAC over a test's hook.
    pub fn hooked(hook: &'a H) -> Self {
        use oer_portable_machine_mmio::Block;
        Self::of(
            registers::MacWords::new(Block::hooked(hook)),
            registers::InterruptEvents::new(Block::hooked(hook)),
            registers::SecondInterruptEvents::new(Block::hooked(hook)),
        )
    }
}

#[cfg(test)]
mod tests;
