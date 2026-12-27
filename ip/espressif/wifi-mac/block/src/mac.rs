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
    MacAssociationId, MacHeAssociation, MacHeDefaultPacketExtension, MacHePacketPadding,
    MacHePacketPaddings, MacHePeerConfig, MacMaxCoHostedBssidIndicator, MacMinimumMpduStartSpacing,
};
pub use he_init_suffix::{MINIMUM_TX_POWER_DBM, MINIMUM_TX_POWER_HIGH, MINIMUM_TX_POWER_LOW};
pub use interface_address::interface_index;
pub use keys::{MacCcmpKeyIdentity, MacCryptoInterface, MacInterfaceCipher};
pub use receive_agreements::{
    MacInternalTxBlockAck, MacRxAgreement, MacRxAgreementIndex, MacRxAgreementWindow,
};
pub use receive_policy::{ReceivePolicy, StationAccessPointPlan, StationPolicyMode};
pub use receive_statistics::{
    DecodeErrorStatistics, HangStatistics, PrimaryStatistics, ReceiveStatistics,
};
pub use stop::{MAC_STOP_HOLD, MacActivity};
pub use taken_back::{MacTakenBackBit, MacTakenBackWords};
pub use transmit::{
    MAC_TX_ABORT_SETTLE, MacAckLevel, MacAifsn, MacBackoff, MacDsssPreamble, MacHeApepLength,
    MacHeDcm, MacHeMcs, MacHeRate, MacHeSpatialReuse, MacHeTxFormat, MacHeTxParameters,
    MacHeTxProgram, MacHtLength, MacHtMcs, MacHtRate, MacHtTxFormat, MacHtTxParameters,
    MacHtTxProgram, MacLegacyLength, MacLegacyRate, MacLegacyTxParameters, MacLegacyTxProgram,
    MacLegacyTxResponse, MacMinimumMpduLength, MacOrdinaryTxQueueSnapshot, MacTxAbortOutcome,
    MacTxBlockAck, MacTxBlockAckCompletion, MacTxCollided, MacTxCompleted,
    MacTxCompletionObservation, MacTxCompletionStatus, MacTxControlFrame, MacTxDescriptorCount,
    MacTxDetail, MacTxEnd, MacTxEnds, MacTxFlow, MacTxKey, MacTxPowerCodes, MacTxProgram,
    MacTxProtection, MacTxPtiProgram, MacTxQueueAborted, MacTxQueueOwnership, MacTxQueuePending,
    MacTxQueueSettings, MacTxTimedOut, MacTxTimeout, TX_CCMP_MIC_BYTES, TX_FCS_BYTES,
    TX_TAIL_BYTES, TxMic, TxPsdu,
};
pub use transmit_power::{
    PartialRu, TX_POWER_ENTRY_COUNT, TxPowerEntry, TxPowerIndex, TxPowerPair, TxPowerTable,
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

macro_rules! divisions {
    ($($(#[$held:meta])* $name:ident: $division:ident,)*) => {
        /// The MAC: every division of its block but the receive walker's
        /// ([`registers::RxDma`]) and the three its
        /// reset shares with the PHY's owner. Each of those has an owner of its
        /// own.
        ///
        /// Its operations are its methods, and no other code writes a word of it: a chip gives its
        /// divisions away as the MAC is put together.
        ///
        /// ```compile_fail,E0616
        /// use oer_ip_espressif_wifi_mac_block::Mac;
        /// use oer_portable_machine_mmio::Placement;
        /// fn word<P: Placement>(mac: &mut Mac<P>) {
        ///     let _ = mac.control.read_control();
        /// }
        /// ```
        #[must_use = "dropping a register owner permanently loses its register authority"]
        pub struct Mac<P: Placement> {
            $($(#[$held])* pub(crate) $name: registers::$division<P>,)*
        }

        /// The divisions that a [`Mac`] is made of, as a chip has them of its registers.
        #[must_use = "dropping a register owner permanently loses its register authority"]
        pub struct Divisions<P: Placement> {
            $(
                #[doc = concat!("`", stringify!($division), "`.")]
                pub $name: registers::$division<P>,
            )*
        }

        impl<P: Placement> Mac<P> {
            /// The MAC of its divisions.
            pub fn of(divisions: Divisions<P>) -> Self {
                let Divisions { $($name,)* } = divisions;
                Self { $($name,)* }
            }
        }

        #[cfg(any(test, feature = "test-support"))]
        impl<'a, H: oer_portable_machine_mmio::hook::Hook>
            Mac<oer_portable_machine_mmio::hook::Hooked<'a, H>>
        {
            /// The MAC over `memory` of a test's hook.
            ///
            /// # Errors
            ///
            /// A memory shorter than the block.
            pub fn hooked(
                hook: &'a H,
                memory: H::Memory,
            ) -> Result<Self, oer_portable_machine_mmio::HostTooSmall> {
                Ok(Self {
                    $($name: registers::$division::new(
                        oer_portable_machine_mmio::Block::hooked(hook, memory)?,
                    ),)*
                })
            }
        }
    };
}

divisions! {
    antenna_init: AntennaInit,
    #[expect(dead_code, reason = "no operation reaches its words; they lie with the MAC's others")]
    beacon_ie_crc: BeaconIeCrc,
    #[expect(dead_code, reason = "no operation reaches its words; they lie with the MAC's others")]
    beamforming_feedback_test: BeamformingFeedbackTest,
    #[expect(dead_code, reason = "no operation reaches its words; they lie with the MAC's others")]
    beamforming_report: BeamformingReport,
    block_ack: BlockAck,
    bssid_policy: BssidPolicy,
    coex_init: CoexInit,
    cold_handshake: ColdHandshake,
    control: Control,
    core_enable: CoreEnable,
    crypto_control: CryptoControl,
    #[expect(dead_code, reason = "no operation reaches its words; they lie with the MAC's others")]
    csi_dump: CsiDump,
    #[expect(dead_code, reason = "no operation reaches its words; they lie with the MAC's others")]
    diagnostic_statistics: DiagnosticStatistics,
    he_buffer_status: HeBufferStatus,
    #[expect(dead_code, reason = "no operation reaches its words; they lie with the MAC's others")]
    he_color_collision: HeColorCollision,
    he_init_prefix: HeInitPrefix,
    he_init_suffix: HeInitSuffix,
    he_mu_edca_timer: HeMuEdcaTimer,
    he_obss_narrow_band_ru: HeObssNarrowBandRu,
    he_tb_diagnostics: HeTbDiagnostics,
    he_tb_statistics: HeTbStatistics,
    #[expect(dead_code, reason = "no operation reaches its words; they lie with the MAC's others")]
    he_trigger_rx_diagnostics: HeTriggerRxDiagnostics,
    interface_address: InterfaceAddress,
    interrupt_enable: InterruptEnable,
    interrupt_events: InterruptEvents,
    internal_tx_block_ack: InternalTxBlockAck,
    key_table: KeyTable,
    last_rx_buffer: LastRxBuffer,
    rx_bssid_list: RxBssidList,
    rx_csi_control: RxCsiControl,
    #[expect(dead_code, reason = "no operation reaches its words; they lie with the MAC's others")]
    rx_custom_type: RxCustomType,
    #[expect(dead_code, reason = "no operation reaches its words; they lie with the MAC's others")]
    rx_end_state: RxEndState,
    rx_filter: RxFilter,
    rx_hang_statistics: RxHangStatistics,
    rx_power_save: RxPowerSave,
    #[expect(dead_code, reason = "no operation reaches its words; they lie with the MAC's others")]
    rx_runtime_results: RxRuntimeResults,
    rx_statistics: RxStatistics,
    second_interrupt_enable: SecondInterruptEnable,
    second_interrupt_events: SecondInterruptEvents,
    sta_beacon_filter: StaBeaconFilter,
    tx_common: TxCommon,
    tx_completion: TxCompletion,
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
