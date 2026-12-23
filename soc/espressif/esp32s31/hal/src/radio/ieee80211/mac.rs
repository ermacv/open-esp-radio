//! Wi-Fi-specific MAC operations reached from the vendor PHY ABI.
//!
//! These leaves are deliberately separate from the shared PHY modules: their
//! physical registers belong to the 802.11 MAC and are not reusable by
//! Bluetooth, BLE or IEEE 802.15.4 PHY paths.

use crate::layouts::{DmaRef, WifiTxDmaDescriptor};

pub use crate::types::{
    MacCoexPrioritySnapshot, MacInterface, MacItwtClearIndex, MacKeyInstallOutcome, MacPti,
    MacRoleReceivePolicy, MacRxDecodeErrorStatistics, MacRxDecodeErrorStatisticsDelta,
    MacRxHangStatistics, MacRxHangStatisticsDelta, MacRxPrimaryStatistics,
    MacRxPrimaryStatisticsDelta, MacRxStatisticsSnapshot, MacStaApReceivePlan, MacStaPolicyMode,
    MacTxPowerTable, MacTxPtiCount, MacTxPtiProgram, MacTxQueueIndex, MacTxStatisticsSnapshot,
    RxBlockAckEntrySnapshot,
};

pub use crate::radio::ieee80211::registers::channel::MacActivity;

use crate::types::{
    MacExtraSoftApRxBlockAckEntryIndex, MacHeAssociation, MacHeBeamformingReportProfile,
    MacHeMpduLength, MacHeTbLinkReservation, MacHeTbProgramError, MacHeTbTidLimit, MacHeTid,
    MacHeTriggerTxQueueSnapshot, MacHtAmpduCompletionObservation, MacKeyEntryIndex,
    MacOrdinaryTxQueueSnapshot, MacRxBlockAckEntryIndex, MacRxBlockAckStartingSequence,
    MacRxBlockAckTid, MacRxBlockAckWindow, MacTxAbortOutcome, MacTxCompleted,
    MacTxCompletionObservation, MacTxEnds, MacTxQueueAborted, MacTxTimedOut,
};

use oer_portable_time_contracts_settle::SettleLimit;

use crate::radio::ieee80211::registers::{
    Chip, MacPlacement, MacTxDetachStuck, MacTxProgram, WifiRadioRegisters, WifiRxDmaRegisters,
};

/// Complete identity of one hardware MAC interface.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MacInterfaceIdentity {
    pub interface: MacInterface,
    pub address: [u8; 6],
    pub bssid: [u8; 6],
}

/// The owners one cold MAC transaction borrows: a clocked Wi-Fi client's MAC
/// and RX walker, the Wi-Fi partition alone. The words of the `WIFI_MAC`
/// block that are the PHY's and the shared radio's are the radio system's
/// MAC reset's (`RadioDomain::reset_wifi_mac_block`). The MAC's interrupt
/// banks are the radio interrupt handler's and stay masked through the cold
/// transition.
struct ColdRegisters<'registers> {
    mac: &'registers mut WifiRadioRegisters,
    rx_dma: &'registers mut WifiRxDmaRegisters,
}

/// Closed HAL authority for the one-way cold Wi-Fi MAC transition.
///
/// The capability is borrowed from a clocked Wi-Fi client and cannot be
/// stored beyond it; the preparation it serves takes the proof of the MAC's
/// reset (`MacBlockReset`). It exposes reviewed cold transactions only;
/// neither the PAC owner nor arbitrary register access is available.
pub struct WifiMacColdHal<'registers> {
    registers: ColdRegisters<'registers>,
}

impl<'registers> WifiMacColdHal<'registers> {
    pub(crate) fn from_partition(
        mac: &'registers mut WifiRadioRegisters,
        rx_dma: &'registers mut WifiRxDmaRegisters,
    ) -> Self {
        Self {
            registers: ColdRegisters { mac, rx_dma },
        }
    }

    fn mac(&mut self) -> &mut WifiRadioRegisters {
        self.registers.mac
    }

    pub fn initialize_antenna(&mut self) {
        self.mac().initialize_mac_antenna();
    }

    pub fn initialize_coex(
        &mut self,
        rx_ack: MacPti,
        wifi_default: MacPti,
        tb: [MacPti; 7],
        beamforming: [MacPti; 3],
        multi_target_0: u8,
        multi_target_1: MacPti,
    ) {
        self.mac().initialize_mac_coex(
            rx_ack,
            wifi_default,
            tb,
            beamforming,
            multi_target_0,
            multi_target_1,
        );
    }

    pub fn initialize_crypto_bypass(&mut self) {
        self.mac().initialize_mac_crypto_bypass();
    }

    pub fn hold_mac_runtime(&mut self) {
        self.mac().hold_mac_runtime();
    }

    pub fn initialize_hal_tail(&mut self, slow_clock_calibration: crate::types::MacRtcCalibration) {
        let ColdRegisters { mac, rx_dma } = &mut self.registers;
        mac.initialize_mac_hal_tail(rx_dma, slow_clock_calibration)
    }

    /// Request the cold MAC start.
    ///
    /// SOURCE: complete pinned `libpp[hal_mac.o]::hal_init`, offsets
    /// `0x00..0x3a`. The vendor then waits forever for the ready edge; the
    /// caller samples it with [`Self::sample_handshake_ready`] under its own
    /// deadline.
    pub fn request_handshake(&mut self) {
        self.mac().request_mac_cold_start();
    }

    /// Sample whether the cold MAC start is ready.
    pub fn sample_handshake_ready(&mut self) -> bool {
        self.mac().sample_mac_cold_start_ready()
    }

    pub fn initialize_he_prefix(&mut self) {
        self.mac().initialize_mac_he_prefix();
    }

    pub fn initialize_tx_power(&mut self, table: &MacTxPowerTable) {
        self.mac().initialize_mac_tx_power(table);
    }

    pub fn initialize_he_suffix(&mut self) {
        self.mac().initialize_mac_he_suffix();
    }

    pub fn initialize_last_rx_buffer_table(&mut self) {
        self.mac().initialize_mac_last_rx_buffer();
    }

    pub fn initialize_receive_policy(&mut self) {
        self.mac().initialize_cold_receive_policy();
    }

    pub fn initialize_txrx_prefix(&mut self) {
        self.mac().initialize_mac_txrx_prefix();
    }

    pub fn initialize_txrx_callbacks(&mut self, delay_slot: crate::types::MacDelaySlot) {
        self.mac().initialize_mac_txrx_callbacks(delay_slot)
    }

    pub fn initialize_txrx_suffix(&mut self) {
        let ColdRegisters { mac, rx_dma } = &mut self.registers;
        mac.initialize_mac_txrx_suffix(rx_dma);
    }

    pub fn program_interface_address(&mut self, interface: MacInterface, address: [u8; 6]) {
        self.mac()
            .program_receive_interface_address(interface, address);
    }

    pub fn disable_phy_low_rate(&mut self) {
        self.mac()
            .configure_phy_low_rate(crate::types::PhyLowRate::Disabled);
    }

    pub fn configure_open_promiscuous_receive(&mut self) {
        self.mac().configure_open_mac_promiscuous_receive();
    }

    pub fn disable_open_mac_promiscuous_receive(&mut self) {
        self.mac().disable_open_mac_promiscuous_receive();
    }
}

/// How long the MAC's stop request is held before the block's reset, or
/// before its activity is read.
///
/// SOURCE: complete pinned `libpp.a[hal_mac.o]::hal_mac_deinit`, its wait
/// after the stop request; run 230/3a (the vendor's order: the walker's
/// edge, the stop request and 20 µs, then `RST_WIFIMAC`).
pub const MAC_STOP_HOLD: SettleLimit = SettleLimit::constant::<20>();

/// The proof that [`WifiMacHal::open_core`] was called: the core clocked
/// with its runtime stop held at that call. The receive ring's cold
/// publication takes it before its one BASE. It is not one a cold
/// preparation: a proof made before a reset opens a publication after it.
///
/// ```compile_fail,E0451
/// use oer_soc_espressif_esp32s31_hal::radio::ieee80211::mac::MacCoreOpen;
/// let _made = MacCoreOpen { _private: () };
/// ```
#[must_use = "the receive ring's cold publication takes it"]
pub struct MacCoreOpen {
    pub(crate) _private: (),
}

/// How long the MAC's activity is read for the MAC to go idle, after the
/// request's own hold: several times the longest seen.
const MAC_IDLE_WAIT: SettleLimit = SettleLimit::constant::<20>();

/// The wait after the MAC read idle.
///
/// SOURCE: complete pinned `libpp.a[hal_mac.o]::hal_mac_deinit`, its last wait.
const MAC_IDLE_HOLD: SettleLimit = SettleLimit::constant::<5>();

/// The MAC did not go idle after its stop request: its request stands, and
/// only a stop, whose end is the block's reset, leaves it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MacBusy {
    /// The activity read last.
    pub activity: MacActivity,
}

/// Closed HAL authority for reviewed runtime Wi-Fi MAC transactions.
///
/// It borrows the Wi-Fi MAC registers alone and exposes neither them nor
/// `Deref`. LMAC code can request only the finite operations defined here;
/// shared radio registers are reached through the radio domain instead.
pub struct WifiMacHal<'registers, M: MacPlacement = Chip> {
    registers: &'registers mut WifiRadioRegisters<M>,
}

impl<'registers, M: MacPlacement> WifiMacHal<'registers, M> {
    pub(crate) fn from_mac(registers: &'registers mut WifiRadioRegisters<M>) -> Self {
        Self { registers }
    }

    /// The transactions over `registers` a host test lends, as over the
    /// journal of register accesses
    /// ([`with_mac`](crate::radio::ieee80211::registers::journal::with_mac)).
    #[cfg(any(test, feature = "test-support"))]
    pub fn over(registers: &'registers mut WifiRadioRegisters<M>) -> Self {
        Self { registers }
    }

    /// Clock the MAC core with its runtime stop held, after a completed cold
    /// preparation (`prepared`, one an opening) and before the receive ring's
    /// cold publication writes BASE. The opening makes the four transmit
    /// queues' idle rights, which the reset after its stop takes back.
    pub fn open_core(
        &mut self,
        prepared: crate::radio::ieee80211::init::MacPrepared,
    ) -> (MacCoreOpen, crate::radio::ieee80211::tx_queue::TxQueues) {
        let crate::radio::ieee80211::init::MacPrepared { _private: () } = prepared;
        self.registers.prepare_mac_runtime();
        (
            MacCoreOpen { _private: () },
            crate::radio::ieee80211::tx_queue::TxQueues::opened(),
        )
    }

    /// Release the MAC's receive with the walker started on a published
    /// ring: [`Self::resume`]'s writes.
    pub fn start_receive(
        &mut self,
        _walker: &crate::radio::ieee80211::dma::receive::WalkerEnabled,
    ) {
        self.resume();
    }

    /// Ask the MAC to stop and wait until it is idle: the request, the
    /// vendor's 20 µs, the activity read until idle, the vendor's 5 µs. The
    /// walker, the ring and the interrupt banks stay as they are, as the
    /// vendor leaves them. The request stays until [`Self::resume`] or a stop.
    ///
    /// The request cuts a chain on the air (`HW_WIFIMAC_STOP_CUTS_TX_20261118`):
    /// that there is none is the caller's proof.
    ///
    /// It spins for at most 45 µs (20, 20 and 5) and masks nothing. SOURCE:
    /// the activity reads idle 0.5 to 3 µs after the request
    /// (`HW_WIFIMAC_STOP_THEN_WALKER_EDGE_20261119`), or as the first 20 µs
    /// end (`HW_WIFIMAC_STOP_WALKER_FIRST_20261119`); the vendor polls with
    /// no bound.
    ///
    /// SOURCE: complete pinned `libpp[hal_mac.o]::hal_mac_deinit`
    /// (`BLOB_LIBPP_MAC_CHANNEL_SWITCH`).
    ///
    /// # Errors
    ///
    /// [`MacBusy`]: the MAC did not go idle, which the hardware must not do.
    pub fn quiet<K: oer_portable_time_contracts_settle::SettleCounter + ?Sized>(
        &mut self,
        counter: &K,
    ) -> Result<(), MacBusy> {
        use oer_portable_time_contracts_settle::{Settle, hold, settle};
        self.registers.request_mac_channel_stop_without_power_save();
        hold(Settle::new(MAC_STOP_HOLD, counter));
        let mut last = self.registers.mac_activity();
        if !last.is_idle() {
            settle(Settle::new(MAC_IDLE_WAIT, counter), || {
                last = self.registers.mac_activity();
                last.is_idle().then_some(())
            })
            .map_err(|_| MacBusy { activity: last })?;
        }
        hold(Settle::new(MAC_IDLE_HOLD, counter));
        Ok(())
    }

    /// Let the MAC run again: the stop request released, then the
    /// no-power-save REGDMA link selected; nothing read.
    ///
    /// SOURCE: complete pinned `libpp[if_hwctrl.o]::ic_mac_init`:
    /// `hal_mac_init`, then `pwr_hal_select_wifimac_regdma_link`
    /// (`BLOB_LIBPP_MAC_CHANNEL_SWITCH`).
    pub fn resume(&mut self) {
        self.registers.resume_mac_channel_without_power_save();
        self.registers.select_wifi_no_power_save_regdma_link();
    }

    /// The MAC's stop request after the walker's edge, held for
    /// [`MAC_STOP_HOLD`] on `counter`. Nothing is read: no activity field
    /// decides the stop, whose end is the block's reset.
    pub(crate) fn request_stop<K: oer_portable_time_contracts_settle::SettleCounter + ?Sized>(
        &mut self,
        edge: crate::radio::ieee80211::dma::receive::WalkerEdge,
        counter: &K,
    ) {
        let crate::radio::ieee80211::dma::receive::WalkerEdge { .. } = edge;
        self.registers.request_mac_channel_stop_without_power_save();
        oer_portable_time_contracts_settle::hold(oer_portable_time_contracts_settle::Settle::new(
            MAC_STOP_HOLD,
            counter,
        ));
    }

    /// Stop the station's TSF.
    /// [`WifiRadioRegisters::stop_station_tsf`](crate::radio::ieee80211::registers::WifiRadioRegisters::stop_station_tsf).
    pub fn stop_station_tsf(&mut self) {
        self.registers.stop_station_tsf();
    }

    /// Stop the access point's TSF.
    /// [`WifiRadioRegisters::stop_softap_tsf`](crate::radio::ieee80211::registers::WifiRadioRegisters::stop_softap_tsf).
    pub fn stop_access_point_tsf(&mut self) {
        self.registers.stop_softap_tsf();
    }

    /// Program `queue` for the chain whose first descriptor is `head` and
    /// start it. The caller's own state is the proof that the queue holds no
    /// chain: nothing is read.
    /// [`WifiRadioRegisters::start_chain_mac_tx`](crate::radio::ieee80211::registers::WifiRadioRegisters::start_chain_mac_tx).
    pub fn start_chain_tx(
        &mut self,
        queue: MacTxQueueIndex,
        head: DmaRef<WifiTxDmaDescriptor>,
        program: MacTxProgram,
    ) {
        self.registers.start_chain_mac_tx(queue, head, program);
    }

    /// What ended on the four queues, each of the MAC's two words read once.
    pub fn tx_ends(&self) -> MacTxEnds {
        self.registers.mac_tx_ends()
    }

    /// The completion of a queue read completed, taken and acknowledged.
    pub fn take_tx_completion(&mut self, completed: MacTxCompleted) -> MacTxCompletionObservation {
        self.registers.take_mac_tx_completion(completed)
    }

    /// The completion of a queue read completed with the BlockAck it
    /// captured, taken and acknowledged.
    /// [`WifiRadioRegisters::take_mac_block_ack_completion`](crate::radio::ieee80211::registers::WifiRadioRegisters::take_mac_block_ack_completion).
    pub fn take_block_ack_completion(
        &mut self,
        completed: MacTxCompleted,
    ) -> MacHtAmpduCompletionObservation {
        self.registers.take_mac_block_ack_completion(completed)
    }

    /// Detach `queue` after its completion was taken.
    /// [`WifiRadioRegisters::detach_completed_mac_tx`](crate::radio::ieee80211::registers::WifiRadioRegisters::detach_completed_mac_tx).
    ///
    /// # Errors
    ///
    /// [`MacTxDetachStuck`]: ENABLE or VALID still set after the disable,
    /// which the hardware must not do; the queue keeps its chain.
    pub fn detach_completed_tx(&mut self, queue: MacTxQueueIndex) -> Result<(), MacTxDetachStuck> {
        self.registers.detach_completed_mac_tx(queue)
    }

    /// [`WifiRadioRegisters::abort_mac_tx`](crate::radio::ieee80211::registers::WifiRadioRegisters::abort_mac_tx).
    pub fn abort_tx_queue<K: oer_portable_time_contracts_settle::SettleCounter + ?Sized, R>(
        &mut self,
        timed_out: MacTxTimedOut,
        counter: &K,
        aborted: impl for<'aborted> FnOnce(MacTxQueueAborted<'aborted>) -> R,
    ) -> MacTxAbortOutcome<R> {
        self.registers.abort_mac_tx(timed_out, counter, aborted)
    }
}

impl<'registers> WifiMacHal<'registers> {
    fn pac(&self) -> &WifiRadioRegisters {
        self.registers
    }

    fn pac_mut(&mut self) -> &mut WifiRadioRegisters {
        self.registers
    }

    pub fn configure_open_promiscuous_receive(&mut self) {
        self.pac_mut().configure_open_mac_promiscuous_receive();
    }

    pub fn disable_open_mac_promiscuous_receive(&mut self) {
        self.pac_mut().disable_open_mac_promiscuous_receive();
    }

    /// Read the calibrated baseband noise-floor observation used by link
    /// policy. This exposes the measured value, not the underlying register
    /// owner or encoding.
    pub fn read_noise_floor_dbm(&self) -> i8 {
        self.pac().read_noise_floor_dbm()
    }

    /// Apply the complete three-RMW ROM low-rate gate transaction.
    pub fn configure_phy_low_rate(&mut self, state: crate::types::PhyLowRate) {
        self.pac_mut().configure_phy_low_rate(state);
    }

    /// Publish one interface receive address through the complete register
    /// transaction. The typed interface selector prevents accidental bank
    /// aliasing while keeping register encoding private to the PAC.
    pub fn program_interface_address(&mut self, interface: MacInterface, address: [u8; 6]) {
        self.pac_mut()
            .program_receive_interface_address(interface, address);
    }

    /// Publish one interface BSSID through the complete register transaction.
    pub fn program_interface_bssid(&mut self, interface: MacInterface, bssid: [u8; 6]) {
        self.pac_mut().program_interface_bssid(interface, bssid);
    }

    /// Publish the receive address and BSSID using two complete vendor leaves.
    pub fn program_interface_identity(&mut self, identity: MacInterfaceIdentity) {
        self.program_interface_address(identity.interface, identity.address);
        self.program_interface_bssid(identity.interface, identity.bssid);
    }

    /// Apply one exact reviewed role-policy transaction.
    pub fn configure_role_receive_policy(&mut self, policy: MacRoleReceivePolicy) {
        self.pac_mut().apply_role_receive_policy(policy);
    }

    pub fn configure_station_receive_policy(&mut self, bssid: [u8; 6]) {
        self.pac_mut().apply_sta_link_receive_policy(bssid);
    }

    /// Apply only the exact vendor policy-six register transaction.
    /// Connected-STA entry normally uses [`Self::configure_station_receive_policy`]
    /// so the open scan/sniffer frontier is closed first.
    pub fn configure_station_policy_six(&mut self, bssid: [u8; 6], mode: MacStaPolicyMode) {
        self.configure_role_receive_policy(MacRoleReceivePolicy::Station { bssid, mode });
    }

    /// Apply the scan's station policy: Mode2 without the unicast BSSID check.
    pub fn configure_station_scan_policy(&mut self, bssid: [u8; 6]) {
        self.pac_mut().apply_sta_scan_policy(bssid);
    }

    pub fn configure_access_point_receive_policy(&mut self, address: [u8; 6]) {
        self.configure_role_receive_policy(MacRoleReceivePolicy::AccessPoint { address });
    }

    pub fn disable_access_point_receive_policy(&mut self) {
        self.configure_role_receive_policy(MacRoleReceivePolicy::AccessPointDisabled);
    }

    pub fn disable_station_receive_policy(&mut self) {
        self.configure_role_receive_policy(MacRoleReceivePolicy::StationDisabled);
    }

    /// Disable both receive contexts in the order of the role-neutral suffix
    /// of vendor `wifi_set_rx_policy(0)`.
    pub fn disable_all_role_receive_policies(&mut self) {
        self.pac_mut().disable_all_role_receive_policies();
    }

    /// Program both reviewed receive contexts as one register composition.
    ///
    /// This does not claim simultaneous runtime ownership or select a channel.
    pub fn configure_sta_ap_receive_plan(&mut self, plan: MacStaApReceivePlan) {
        self.pac_mut().apply_sta_ap_receive_plan(plan);
    }

    pub fn receive_statistics_snapshot(&self) -> MacRxStatisticsSnapshot {
        self.pac().rx_statistics_snapshot()
    }

    pub fn transmit_statistics_snapshot(&self) -> MacTxStatisticsSnapshot {
        self.pac().tx_statistics_snapshot()
    }

    pub fn coex_priority_snapshot(&self) -> MacCoexPrioritySnapshot {
        self.pac().mac_coex_priority_snapshot()
    }

    /// Apply the interface's association mode before its first key installation.
    pub fn configure_ccmp_association(
        &mut self,
        interface: crate::radio::ieee80211::registers::MacCryptoInterface,
        mode: crate::types::MacSppMode,
    ) {
        self.pac_mut()
            .configure_mac_ccmp_association(interface, mode);
    }

    /// Install one reviewed semantic station CCMP key. Slot selection and key
    /// lifetime remain driver policy; register encoding is owned by the PAC.
    pub fn install_station_ccmp_entry(
        &mut self,
        index: u8,
        identity: crate::types::MacCcmpKeyIdentity,
        temporal_key: &[u8; 16],
        spp: crate::types::MacSppMode,
    ) -> MacKeyInstallOutcome {
        let Some(index) = MacKeyEntryIndex::new(u32::from(index)) else {
            return MacKeyInstallOutcome::Rejected;
        };
        self.pac_mut()
            .install_sta_ccmp_key_entry(index, identity, temporal_key, spp)
    }

    /// Install one reviewed semantic access-point CCMP key. Association/key-ID
    /// mapping remains driver policy; register encoding is owned by the PAC.
    pub fn install_access_point_ccmp_entry(
        &mut self,
        index: u8,
        identity: crate::types::MacCcmpKeyIdentity,
        temporal_key: &[u8; 16],
        spp: crate::types::MacSppMode,
    ) -> MacKeyInstallOutcome {
        let Some(index) = MacKeyEntryIndex::new(u32::from(index)) else {
            return MacKeyInstallOutcome::Rejected;
        };
        self.pac_mut()
            .install_ap_ccmp_key_entry(index, identity, temporal_key, spp)
    }

    /// Clear one key-table entry when its generated index is valid.
    pub fn clear_ccmp_entry(&mut self, index: u8) {
        if let Some(index) = MacKeyEntryIndex::new(u32::from(index)) {
            self.pac_mut().clear_mac_key_entry(index);
        }
    }

    /// Observe one key-table entry's validity without exposing the table
    /// owner. The entry's index lies in the table by its type.
    pub fn ccmp_entry_is_valid(&self, index: MacKeyEntryIndex) -> bool {
        self.pac().mac_key_entry_is_valid(index)
    }

    /// Start a new access-point TSF epoch through the reviewed selector-zero
    /// transaction. No raw timestamp word or register image crosses the HAL.
    pub fn reset_and_start_access_point_tsf(&mut self) {
        self.pac_mut().reset_and_start_softap_tsf();
    }

    /// Publish the complete two-edge receive-beacon PTI transaction.
    pub fn set_rx_beacon_pti(&mut self, beacon: MacPti, shared: MacPti) {
        self.pac_mut().set_rx_beacon_pti(beacon, shared);
    }

    /// Publish the complete receive-beacon PTI clear edge.
    pub fn clear_rx_beacon_pti(&mut self) {
        self.pac_mut().clear_rx_beacon_pti();
    }

    /// Publish the hardware beacon receive window and time.
    pub fn set_rx_beacon_time(&mut self, window_micros: u16, time_micros: u32) {
        self.pac_mut()
            .set_rx_beacon_time(window_micros, time_micros);
    }

    /// Block or unblock the TX queues for station power management.
    pub fn set_power_save_tx_block(&mut self, block: crate::types::MacPowerSaveTxBlock) {
        self.pac_mut().set_power_save_tx_block(block);
    }

    /// Publish the complete two-edge individual-TWT PTI transaction.
    pub fn set_itwt_pti(
        &mut self,
        argument: crate::radio::ieee80211::registers::MacItwtArgument,
        shared: MacPti,
    ) {
        self.pac_mut().set_itwt_pti(argument, shared);
    }

    /// Publish one bounded individual-TWT clear request.
    pub fn clear_itwt_pti(&mut self, index: MacItwtClearIndex) {
        self.pac_mut().clear_itwt_pti(index);
    }

    /// Publish the complete scheduler and queue-vector PTI transaction.
    pub fn set_tx_pti(&mut self, queue: MacTxQueueIndex, program: MacTxPtiProgram) {
        self.pac_mut().set_tx_pti(queue, program);
    }

    /// Begin an HE BSS's connection before authentication.
    pub fn connect_he_bss(
        &mut self,
        color: crate::types::MacHeBssColor,
        enabled: crate::types::MacHeBssColorEnable,
        partial: crate::types::MacHePartialBssColorEnable,
    ) {
        self.pac_mut().connect_he_bss(color, enabled, partial)
    }

    /// Install the interface-zero HE20 association in the vendor's order.
    pub fn install_he_association(&mut self, association: MacHeAssociation) {
        self.pac_mut().install_he_association(association)
    }

    /// Remove the interface-zero HE association.
    pub fn clear_he_association(&mut self) {
        self.pac_mut().clear_he_association()
    }

    /// The MAC's received Trigger frames and its trigger-based
    /// transmissions, as the hardware counts them.
    pub fn he_trigger_based_statistics(&self) -> crate::types::MacHeTbStatistics {
        self.pac().he_trigger_based_statistics()
    }

    /// Initialize the reviewed HE buffer-status-report register state.
    pub fn initialize_he_buffer_status_report(&mut self) {
        self.pac_mut().initialize_he_buffer_status_report();
    }

    /// Publish the reviewed HE beamforming report-rate register image.
    pub fn set_he_beamforming_report_profile(&mut self, profile: MacHeBeamformingReportProfile) {
        self.pac_mut().set_he_beamforming_report_profile(profile);
    }

    /// Publish the matching reviewed ER-SU ACK-rate register image.
    pub fn set_he_ersu_ack_rate_profile(&mut self, profile: crate::types::MacHeErsuAckRate) {
        self.pac_mut().set_he_ersu_ack_rate_profile(profile);
    }

    pub fn ordinary_tx_queue_snapshot(&self, queue: MacTxQueueIndex) -> MacOrdinaryTxQueueSnapshot {
        self.pac().ordinary_tx_queue_snapshot(queue)
    }

    pub fn prepare_he_trigger_based_queue(
        &mut self,
        policy: MacHeTbTidLimit,
        reservation: MacHeTbLinkReservation,
        tid: MacHeTid,
        mpdu_lengths: &[MacHeMpduLength],
        queued_msdu_bytes: u32,
    ) -> Result<MacHeTriggerTxQueueSnapshot, MacHeTbProgramError> {
        self.pac_mut().prepare_he_trigger_based_queue(
            policy,
            reservation,
            tid,
            mpdu_lengths,
            queued_msdu_bytes,
        )
    }

    pub fn clear_he_trigger_based_queue(&mut self, reservation: MacHeTbLinkReservation) {
        self.pac_mut().clear_he_trigger_based_queue(reservation);
    }

    pub fn he_trigger_based_queue_snapshot(
        &self,
        reservation: MacHeTbLinkReservation,
    ) -> MacHeTriggerTxQueueSnapshot {
        self.pac().he_trigger_based_queue_snapshot(reservation)
    }

    pub fn rx_buffer_full_count(&mut self) -> u16 {
        self.pac_mut().mac_rx_buffer_full_count()
    }

    pub fn order_device_accesses(&mut self) {
        self.pac_mut().order_device_accesses();
    }

    pub fn station_tsf(&mut self) -> u64 {
        self.pac_mut().station_tsf()
    }

    /// Snapshot the AP timer through the same exclusive owner as STA TSF.
    /// The complete select/read/release transaction ends before returning.
    pub fn access_point_tsf(&mut self) -> u64 {
        self.pac_mut().access_point_tsf()
    }

    /// Replace the station TSF, as the vendor does from an access point's
    /// timestamp. Outside the HAL only the unique register owner writes it
    /// ([`RadioAccess::set_station_tsf`](crate::system::owner::RadioAccess::set_station_tsf)).
    pub(crate) fn set_station_tsf(&mut self, value: u64) {
        self.pac_mut().set_station_tsf(value);
    }

    /// The Wi-Fi MAC local time: the free-running microsecond counter whose
    /// readings receive timestamps carry.
    pub fn mac_local_time(&self) -> u32 {
        self.pac().mac_local_time().now()
    }

    /// Start the station TSF, as the vendor does when the station starts.
    pub fn enable_station_tsf(&mut self) {
        self.pac_mut().enable_station_tsf();
    }

    pub fn program_rx_block_ack_entry(
        &mut self,
        index: MacRxBlockAckEntryIndex,
        interface: MacInterface,
        peer: [u8; 6],
        tid: MacRxBlockAckTid,
        starting_sequence: MacRxBlockAckStartingSequence,
        window: MacRxBlockAckWindow,
    ) {
        self.pac_mut().program_rx_block_ack_entry(
            index,
            interface,
            peer,
            tid,
            starting_sequence,
            window,
        );
    }

    pub fn delete_rx_block_ack_entry(&mut self, index: MacRxBlockAckEntryIndex) {
        self.pac_mut().delete_rx_block_ack_entry(index);
    }

    pub fn rx_block_ack_entry_snapshot(
        &self,
        index: MacRxBlockAckEntryIndex,
    ) -> Option<RxBlockAckEntrySnapshot> {
        self.pac().rx_block_ack_entry_snapshot(index)
    }

    pub fn reset_rx_block_ack_window(
        &mut self,
        index: MacRxBlockAckEntryIndex,
        tid: MacRxBlockAckTid,
        starting_sequence: MacRxBlockAckStartingSequence,
        window: MacRxBlockAckWindow,
    ) {
        self.pac_mut()
            .reset_rx_block_ack_window(index, tid, starting_sequence, window);
    }

    pub fn program_extra_softap_rx_block_ack_entry(
        &mut self,
        index: MacExtraSoftApRxBlockAckEntryIndex,
        interface: MacInterface,
        peer: [u8; 6],
        tid: MacRxBlockAckTid,
        starting_sequence: MacRxBlockAckStartingSequence,
        window: MacRxBlockAckWindow,
    ) -> bool {
        self.pac_mut().program_extra_softap_rx_block_ack_entry(
            index,
            interface,
            peer,
            tid,
            starting_sequence,
            window,
        )
    }

    pub fn delete_extra_softap_rx_block_ack_entry(
        &mut self,
        index: MacExtraSoftApRxBlockAckEntryIndex,
    ) {
        self.pac_mut().delete_extra_softap_rx_block_ack_entry(index);
    }

    pub fn reset_extra_softap_rx_block_ack_window(
        &mut self,
        index: MacExtraSoftApRxBlockAckEntryIndex,
        starting_sequence: MacRxBlockAckStartingSequence,
        window: MacRxBlockAckWindow,
    ) {
        self.pac_mut()
            .reset_extra_softap_rx_block_ack_window(index, starting_sequence, window);
    }

    pub fn set_he_trigger_based_tid_enabled(
        &mut self,
        tid: MacHeTid,
        state: crate::types::MacHeTriggerBasedTid,
    ) {
        self.pac_mut().set_he_trigger_based_tid_enabled(tid, state);
    }
}

#[cfg(test)]
mod tests;
