//! The MAC's one owner.

use oer_portable_machine_mmio::Placement;

use crate::registers;

/// The MAC: every division of its block but the receive walker's
/// ([`registers::RxDma`]), the two interrupt banks' and the three its reset
/// shares with the PHY's owner. Each of those has an owner of its own.
///
/// Its operations are its methods. A division is reached by name for the
/// operations a chip still makes itself.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct Mac<P: Placement> {
    pub antenna_init: registers::AntennaInit<P>,
    pub beacon_ie_crc: registers::BeaconIeCrc<P>,
    pub beamforming_feedback_test: registers::BeamformingFeedbackTest<P>,
    pub beamforming_report: registers::BeamformingReport<P>,
    pub block_ack: registers::BlockAck<P>,
    pub bssid_policy: registers::BssidPolicy<P>,
    pub coex_init: registers::CoexInit<P>,
    pub cold_handshake: registers::ColdHandshake<P>,
    pub control: registers::Control<P>,
    pub core_enable: registers::CoreEnable<P>,
    pub crypto_control: registers::CryptoControl<P>,
    pub csi_dump: registers::CsiDump<P>,
    pub diagnostic_statistics: registers::DiagnosticStatistics<P>,
    pub he_buffer_status: registers::HeBufferStatus<P>,
    pub he_color_collision: registers::HeColorCollision<P>,
    pub he_init_prefix: registers::HeInitPrefix<P>,
    pub he_init_suffix: registers::HeInitSuffix<P>,
    pub he_mu_edca_timer: registers::HeMuEdcaTimer<P>,
    pub he_obss_narrow_band_ru: registers::HeObssNarrowBandRu<P>,
    pub he_tb_diagnostics: registers::HeTbDiagnostics<P>,
    pub he_tb_statistics: registers::HeTbStatistics<P>,
    pub he_trigger_rx_diagnostics: registers::HeTriggerRxDiagnostics<P>,
    pub interface_address: registers::InterfaceAddress<P>,
    pub internal_tx_block_ack: registers::InternalTxBlockAck<P>,
    pub key_table: registers::KeyTable<P>,
    pub last_rx_buffer: registers::LastRxBuffer<P>,
    pub rx_bssid_list: registers::RxBssidList<P>,
    pub rx_csi_control: registers::RxCsiControl<P>,
    pub rx_custom_type: registers::RxCustomType<P>,
    pub rx_end_state: registers::RxEndState<P>,
    pub rx_filter: registers::RxFilter<P>,
    pub rx_hang_statistics: registers::RxHangStatistics<P>,
    pub rx_power_save: registers::RxPowerSave<P>,
    pub rx_runtime_results: registers::RxRuntimeResults<P>,
    pub rx_statistics: registers::RxStatistics<P>,
    pub second_interrupt_enable: registers::SecondInterruptEnable<P>,
    pub sta_beacon_filter: registers::StaBeaconFilter<P>,
    pub tx_common: registers::TxCommon<P>,
    pub tx_completion: registers::TxCompletion<P>,
    pub tx_high_queues: registers::TxHighQueues<P>,
    pub tx_power_init: registers::TxPowerInit<P>,
    pub tx_queue_control: registers::TxQueueControl<P>,
    pub tx_queue_vector: registers::TxQueueVector<P>,
    pub tx_statistics: registers::TxStatistics<P>,
    pub txrx_callbacks: registers::TxrxCallbacks<P>,
    pub txrx_prefix: registers::TxrxPrefix<P>,
    pub txrx_suffix: registers::TxrxSuffix<P>,
}
