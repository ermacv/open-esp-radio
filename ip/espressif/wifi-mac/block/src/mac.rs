//! The MAC's one owner.

use oer_portable_machine_mmio::Placement;

use crate::registers;

mod antenna_init;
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
mod transmit;
mod transmit_power;
mod transmit_statistics;
mod trigger;
mod trigger_queue;
mod txrx_init;
mod values;

pub use beamforming_report::MacBeamformingReportRate;
pub use coex_init::{ColdPriorities, Priorities, Pti};
pub use cold_start::ColdStart;
pub use he_association::{
    MacAssociationId, MacHeAssociation, MacHeDefaultPacketExtension, MacHePacketPadding,
    MacHePeerConfig, MacMaxCoHostedBssidIndicator, MacMinimumMpduStartSpacing,
};
pub use he_init_suffix::{MINIMUM_TX_POWER_DBM, MINIMUM_TX_POWER_HIGH, MINIMUM_TX_POWER_LOW};
pub use interface_address::interface_index;
pub use keys::{MacCcmpKeyIdentity, MacCryptoInterface, MacInterfaceCipher};
pub use receive_agreements::{
    MacInternalTxBlockAck, MacRxAgreement, MacRxAgreementIndex, MacRxAgreementWindow,
};
pub use receive_policy::{ReceivePolicy, StationAccessPointPlan, StationPolicyMode};
pub use receive_statistics::{
    DecodeErrorStatistics, DecodeErrorStatisticsDelta, HangStatistics, HangStatisticsDelta,
    PrimaryStatistics, PrimaryStatisticsDelta, ReceiveStatistics,
};
pub use stop::MAC_STOP_HOLD;
pub use transmit::{
    MAC_TX_ABORT_SETTLE, MacAckSnr, MacAifsn, MacBackoff, MacDsssPreamble, MacHeApepLength,
    MacHeDcm, MacHeMcs, MacHeRate, MacHeSpatialReuse, MacHeTxFormat, MacHeTxParameters,
    MacHeTxProgram, MacHtLength, MacHtMcs, MacHtRate, MacHtTxFormat, MacHtTxParameters,
    MacHtTxProgram, MacLegacyLength, MacLegacyRate, MacLegacyTxParameters, MacLegacyTxProgram,
    MacLegacyTxResponse, MacMinimumMpduLength, MacOrdinaryTxQueueSnapshot, MacTxAbortOutcome,
    MacTxBlockAck, MacTxBlockAckCompletion, MacTxCollided, MacTxCompleted,
    MacTxCompletionObservation, MacTxCompletionStatus, MacTxControlFrame, MacTxDescriptorCount,
    MacTxDetachStuck, MacTxDetail, MacTxEnd, MacTxEnds, MacTxFlow, MacTxKey, MacTxPowerCodes,
    MacTxProgram, MacTxProtection, MacTxPtiProgram, MacTxQueueAborted, MacTxQueueOwnership,
    MacTxQueuePending, MacTxQueueSettings, MacTxTimedOut, MacTxTimeout, TX_CCMP_MIC_BYTES,
    TX_FCS_BYTES, TX_TAIL_BYTES, TxMic, TxPsdu,
};
pub use transmit_power::{
    PartialRu, TX_POWER_ENTRY_COUNT, TxPowerEntry, TxPowerIndex, TxPowerPair, TxPowerTable,
};
pub use transmit_statistics::TransmitStatistics;
pub use trigger::{MacHeTbStatistics, MacHeTbTxDiagnostics, MacHeTid};
pub use trigger_queue::{MacHeMpduLength, MacHeTbProgram, MacHeTbProgramError, MacHeTbTidLimit};
pub use txrx_init::DelaySlot;
pub use values::{MacHeBssColor, MacKeyEntryIndex, MacTxPtiCount, MacTxQueueIndex};

macro_rules! divisions {
    ($($name:ident: $division:ident,)*) => {
        /// The MAC: every division of its block but the receive walker's
        /// ([`registers::RxDma`]) and the three its
        /// reset shares with the PHY's owner. Each of those has an owner of its
        /// own.
        ///
        /// Its operations are its methods. A division is reached by name for the
        /// operations a chip still makes itself.
        #[must_use = "dropping a register owner permanently loses its register authority"]
        pub struct Mac<P: Placement> {
            $(pub $name: registers::$division<P>,)*
        }

        #[cfg(test)]
        impl<'a, H: oer_portable_machine_mmio::hook::Hook>
            Mac<oer_portable_machine_mmio::hook::Hooked<'a, H>>
        {
            /// The MAC over `memory` of a test's hook.
            pub(crate) fn hooked(hook: &'a H, memory: H::Memory) -> Self {
                Self {
                    $($name: registers::$division::new(
                        oer_portable_machine_mmio::Block::hooked(hook, memory)
                            .expect("the memory holds the block"),
                    ),)*
                }
            }
        }
    };
}

divisions! {
    antenna_init: AntennaInit,
    beacon_ie_crc: BeaconIeCrc,
    beamforming_feedback_test: BeamformingFeedbackTest,
    beamforming_report: BeamformingReport,
    block_ack: BlockAck,
    bssid_policy: BssidPolicy,
    coex_init: CoexInit,
    cold_handshake: ColdHandshake,
    control: Control,
    core_enable: CoreEnable,
    crypto_control: CryptoControl,
    csi_dump: CsiDump,
    diagnostic_statistics: DiagnosticStatistics,
    he_buffer_status: HeBufferStatus,
    he_color_collision: HeColorCollision,
    he_init_prefix: HeInitPrefix,
    he_init_suffix: HeInitSuffix,
    he_mu_edca_timer: HeMuEdcaTimer,
    he_obss_narrow_band_ru: HeObssNarrowBandRu,
    he_tb_diagnostics: HeTbDiagnostics,
    he_tb_statistics: HeTbStatistics,
    he_trigger_rx_diagnostics: HeTriggerRxDiagnostics,
    interface_address: InterfaceAddress,
    interrupt_enable: InterruptEnable,
    interrupt_events: InterruptEvents,
    internal_tx_block_ack: InternalTxBlockAck,
    key_table: KeyTable,
    last_rx_buffer: LastRxBuffer,
    rx_bssid_list: RxBssidList,
    rx_csi_control: RxCsiControl,
    rx_custom_type: RxCustomType,
    rx_end_state: RxEndState,
    rx_filter: RxFilter,
    rx_hang_statistics: RxHangStatistics,
    rx_power_save: RxPowerSave,
    rx_runtime_results: RxRuntimeResults,
    rx_statistics: RxStatistics,
    second_interrupt_enable: SecondInterruptEnable,
    second_interrupt_events: SecondInterruptEvents,
    sta_beacon_filter: StaBeaconFilter,
    tx_common: TxCommon,
    tx_completion: TxCompletion,
    tx_high_queues: TxHighQueues,
    tx_power_init: TxPowerInit,
    tx_queue_control: TxQueueControl,
    tx_queue_vector: TxQueueVector,
    tx_statistics: TxStatistics,
    txrx_callbacks: TxrxCallbacks,
    txrx_prefix: TxrxPrefix,
    txrx_suffix: TxrxSuffix,
}

#[cfg(test)]
mod tests;
