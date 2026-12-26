//! Wi-Fi-specific MAC operations reached from the vendor PHY ABI.
//!
//! These leaves are deliberately separate from the shared PHY modules: their
//! physical registers belong to the 802.11 MAC and are not reusable by
//! Bluetooth, BLE or IEEE 802.15.4 PHY paths.

pub use crate::types::MacInterface;
use oer_ip_espressif_wifi_mac_block::{
    MacBeamformingReportRate, MacCcmpKeyIdentity, MacCryptoInterface, MacHeAssociation,
    MacHeBssColor, MacHeTbProgram, MacHeTbStatistics, MacHeTbTxDiagnostics, MacHeTid,
    MacInterfaceCipher, MacKeyEntryIndex, MacOrdinaryTxQueueSnapshot, MacRxAgreement,
    MacRxAgreementIndex, MacRxAgreementWindow, MacTxPtiProgram, MacTxQueueIndex, Pti,
};

pub use crate::radio::ieee80211::registers::channel::MacActivity;

use oer_ip_espressif_wifi_mac_block::registers::{
    dictionaries::{SppAmsdu, TriggerBasedTid},
    multi_bssid_control::{BssColorEnable, PartialBssColorEnable},
    rx_block_ack_entry_control, rx_block_ack_entry_current_sequence,
};
use oer_ip_espressif_wifi_mac_block::{
    ReceivePolicy, ReceiveStatistics, StationAccessPointPlan, StationPolicyMode, TransmitStatistics,
};

use oer_portable_time_contracts_settle::SettleLimit;
use oer_portable_values_bounded::bits::U32;

use crate::radio::ieee80211::registers::{Chip, MacPlacement, StaTbttSchedule, WifiRadioRegisters};

/// Complete identity of one hardware MAC interface.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MacInterfaceIdentity {
    pub interface: MacInterface,
    pub address: [u8; 6],
    pub bssid: [u8; 6],
}

/// How long the MAC's stop request is held before the block's reset, or
/// before its activity is read.
///
/// SOURCE: complete pinned `libpp.a[hal_mac.o]::hal_mac_deinit`, its wait
/// after the stop request; run 230/3a (the vendor's order: the walker's
/// edge, the stop request and 20 µs, then `RST_WIFIMAC`).
pub const MAC_STOP_HOLD: SettleLimit = SettleLimit::constant::<20>();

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
/// shared radio registers are reached through the radio domain instead. What
/// needs the MAC open is the open MAC's own
/// ([`OpenMac`](crate::radio::ieee80211::client::OpenMac)): its receive, its
/// quiet and its queues.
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
    pub(crate) fn quiet<K: oer_portable_time_contracts_settle::SettleCounter + ?Sized>(
        &mut self,
        counter: &K,
    ) -> Result<(), MacBusy> {
        use oer_portable_time_contracts_settle::{Settle, hold, settle};
        self.registers.mac.request_stop_without_power_save();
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
    pub(crate) fn resume(&mut self) {
        self.registers.mac.release_stop_without_power_save();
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
        self.registers.mac.request_stop_without_power_save();
        oer_portable_time_contracts_settle::hold(oer_portable_time_contracts_settle::Settle::new(
            MAC_STOP_HOLD,
            counter,
        ));
    }

    /// Start the station's TBTT schedule, as the vendor's power manager does at each beacon that
    /// moves it. Its event is the power bank's. It ends by [`Self::stop_station_tbtt`], or with the
    /// MAC's halt.
    pub fn start_station_tbtt(&mut self, schedule: StaTbttSchedule) {
        self.registers.start_station_tbtt(schedule);
    }

    /// Replace the station's TBTT interval, which a schedule that runs goes on with. The next
    /// start writes it again, so without one nothing holds it.
    pub fn set_station_tbtt_interval(&mut self, interval_tu: u16) {
        self.registers.set_station_tbtt_interval(interval_tu);
    }

    /// Replace the station's TBTT lead and the wake lead beside it.
    pub fn set_station_tbtt_ahead(&mut self, ahead_micros: u16, wake_ahead_micros: u16) {
        self.registers
            .set_station_tbtt_ahead(ahead_micros, wake_ahead_micros);
    }

    /// Stop the station's TBTT schedule, whether one runs or not.
    pub fn stop_station_tbtt(&mut self) {
        self.registers.stop_station_tbtt();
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
}

impl<M: MacPlacement> WifiMacHal<'_, M> {
    fn pac(&self) -> &WifiRadioRegisters<M> {
        self.registers
    }

    fn pac_mut(&mut self) -> &mut WifiRadioRegisters<M> {
        self.registers
    }

    pub fn configure_open_promiscuous_receive(&mut self) {
        self.pac_mut().mac.open_promiscuous_receive();
    }

    pub fn disable_open_mac_promiscuous_receive(&mut self) {
        self.pac_mut().mac.close_promiscuous_receive();
    }

    /// MEASURE.
    pub fn read_noise_floor_quarters(&self) -> i32 {
        self.pac().read_noise_floor_quarter_db()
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
        self.pac_mut().mac.publish_address(interface, address);
    }

    /// Publish one interface BSSID through the complete register transaction.
    pub fn program_interface_bssid(&mut self, interface: MacInterface, bssid: [u8; 6]) {
        self.pac_mut().mac.publish_bssid(interface, bssid);
    }

    /// Publish the receive address and BSSID using two complete vendor leaves.
    pub fn program_interface_identity(&mut self, identity: MacInterfaceIdentity) {
        self.program_interface_address(identity.interface, identity.address);
        self.program_interface_bssid(identity.interface, identity.bssid);
    }

    /// Apply one exact reviewed role-policy transaction.
    pub fn configure_role_receive_policy(&mut self, policy: ReceivePolicy) {
        self.pac_mut().mac.set_receive_policy(policy);
    }

    pub fn configure_station_receive_policy(&mut self, bssid: [u8; 6]) {
        self.pac_mut().mac.receive_as_station(bssid);
    }

    /// Apply only the exact vendor policy-six register transaction.
    /// Connected-STA entry normally uses [`Self::configure_station_receive_policy`]
    /// so the open scan/sniffer frontier is closed first.
    pub fn configure_station_policy_six(&mut self, bssid: [u8; 6], mode: StationPolicyMode) {
        self.configure_role_receive_policy(ReceivePolicy::Station { bssid, mode });
    }

    /// Apply the scan's station policy: Mode2 without the unicast BSSID check.
    pub fn configure_station_scan_policy(&mut self, bssid: [u8; 6]) {
        self.pac_mut().mac.receive_as_scanning_station(bssid);
    }

    pub fn configure_access_point_receive_policy(&mut self, address: [u8; 6]) {
        self.configure_role_receive_policy(ReceivePolicy::AccessPoint { address });
    }

    pub fn disable_access_point_receive_policy(&mut self) {
        self.configure_role_receive_policy(ReceivePolicy::AccessPointDisabled);
    }

    pub fn disable_station_receive_policy(&mut self) {
        self.configure_role_receive_policy(ReceivePolicy::StationDisabled);
    }

    /// Disable both receive contexts in the order of the role-neutral suffix
    /// of vendor `wifi_set_rx_policy(0)`.
    pub fn disable_all_role_receive_policies(&mut self) {
        self.pac_mut().mac.disable_receive_policies();
    }

    /// Program both reviewed receive contexts as one register composition.
    ///
    /// This does not claim simultaneous runtime ownership or select a channel.
    pub fn configure_sta_ap_receive_plan(&mut self, plan: StationAccessPointPlan) {
        self.pac_mut().mac.receive_as_station_and_access_point(plan);
    }

    pub fn receive_statistics_snapshot(&self) -> ReceiveStatistics {
        self.pac().mac.receive_statistics()
    }

    pub fn transmit_statistics_snapshot(&self) -> TransmitStatistics {
        self.pac().mac.transmit_statistics()
    }

    pub fn coex_priority_snapshot(&self) -> oer_ip_espressif_wifi_mac_block::Priorities {
        self.pac().mac.priorities()
    }

    /// Apply the interface's association mode before its first key installation.
    pub fn configure_ccmp_association(&mut self, interface: MacCryptoInterface, mode: SppAmsdu) {
        self.pac_mut()
            .mac
            .configure_ccmp_association(interface, mode);
    }

    /// Write one CCMP key into its entry, which holds none. Which entry a key has and how long it
    /// is there are the driver's.
    pub fn install_ccmp_entry(
        &mut self,
        interface: MacCryptoInterface,
        index: MacKeyEntryIndex,
        identity: MacCcmpKeyIdentity,
        temporal_key: &[u8; 16],
        cipher: MacInterfaceCipher,
    ) {
        self.pac_mut()
            .mac
            .install_ccmp_entry(interface, index, identity, temporal_key, cipher);
    }

    /// End the interface's cipher, its last key gone.
    pub fn bypass_crypto(&mut self, interface: MacCryptoInterface) {
        self.pac_mut().mac.bypass_crypto(interface);
    }

    /// Clear one key-table entry.
    pub fn clear_ccmp_entry(&mut self, index: MacKeyEntryIndex) {
        self.pac_mut().mac.clear_ccmp_entry(index);
    }

    /// Observe one key-table entry's validity without exposing the table
    /// owner. The entry's index lies in the table by its type.
    pub fn ccmp_entry_is_valid(&self, index: MacKeyEntryIndex) -> bool {
        self.pac().mac.ccmp_entry_is_valid(index)
    }

    /// Start a new access-point TSF epoch through the reviewed selector-zero
    /// transaction. No raw timestamp word or register image crosses the HAL.
    pub fn reset_and_start_access_point_tsf(&mut self) {
        self.pac_mut().reset_and_start_softap_tsf();
    }

    /// Publish the complete two-edge receive-beacon PTI transaction.
    pub fn set_rx_beacon_pti(&mut self, beacon: Pti, shared: Pti) {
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

    /// Publish the complete scheduler and queue-vector PTI transaction.
    pub fn set_tx_pti(&mut self, queue: MacTxQueueIndex, program: MacTxPtiProgram) {
        self.pac_mut().mac.set_tx_pti(queue, program);
    }

    /// Begin an HE BSS's connection before authentication.
    pub fn connect_he_bss(
        &mut self,
        color: MacHeBssColor,
        enabled: BssColorEnable,
        partial: PartialBssColorEnable,
    ) {
        self.pac_mut().mac.connect_he_bss(color, enabled, partial)
    }

    /// Install the interface-zero HE20 association in the vendor's order.
    pub fn install_he_association(&mut self, association: MacHeAssociation) {
        self.pac_mut().mac.install_he_association(association)
    }

    /// Remove the interface-zero HE association.
    pub fn clear_he_association(&mut self) {
        self.pac_mut().mac.clear_he_association()
    }

    /// The MAC's received Trigger frames and its trigger-based
    /// transmissions, as the hardware counts them.
    pub fn he_trigger_based_statistics(&self) -> MacHeTbStatistics {
        self.pac().mac.he_trigger_based_statistics()
    }

    /// The MAC's last answer to a Trigger, as it calculated it.
    pub fn he_trigger_based_tx_diagnostics(&self) -> MacHeTbTxDiagnostics {
        self.pac().mac.he_trigger_based_tx_diagnostics()
    }

    /// Initialize the reviewed HE buffer-status-report register state.
    pub fn initialize_he_buffer_status_report(&mut self) {
        self.pac_mut().mac.init_buffer_status_report();
    }

    /// Set the rate of the beamforming reports and of the answers that go with
    /// it.
    pub fn set_beamforming_report_rate(&mut self, rate: MacBeamformingReportRate) {
        self.pac_mut().mac.set_beamforming_report_rate(rate);
    }

    pub fn ordinary_tx_queue_snapshot(&self, queue: MacTxQueueIndex) -> MacOrdinaryTxQueueSnapshot {
        self.pac().mac.ordinary_tx_queue_snapshot(queue)
    }

    /// Let a queue's chain go as the answer to a Trigger.
    pub fn prepare_he_trigger_based_queue(&mut self, program: MacHeTbProgram<'_>) {
        self.pac_mut().mac.prepare_he_trigger_based_queue(program);
    }

    /// The queue has returned to software: no Trigger takes it any more.
    pub fn clear_he_trigger_based_queue(&mut self, queue: MacTxQueueIndex) {
        self.pac_mut().mac.clear_he_trigger_based_queue(queue);
    }

    pub fn rx_buffer_full_count(&mut self) -> u16 {
        self.pac_mut().mac.receive_buffer_full_count()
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
        index: MacRxAgreementIndex,
        interface: MacInterface,
        peer: [u8; 6],
        tid: U32<{ rx_block_ack_entry_control::TID_WIDTH }>,
        starting_sequence: U32<{ rx_block_ack_entry_current_sequence::SEQUENCE_WIDTH }>,
        window: MacRxAgreementWindow,
    ) {
        self.pac_mut().mac.program_rx_block_ack_entry(
            index,
            interface,
            peer,
            tid,
            starting_sequence,
            window,
        );
    }

    pub fn delete_rx_block_ack_entry(&mut self, index: MacRxAgreementIndex) {
        self.pac_mut().mac.delete_rx_block_ack_entry(index);
    }

    pub fn rx_block_ack_entry_snapshot(&self, index: MacRxAgreementIndex) -> MacRxAgreement {
        self.pac().mac.rx_block_ack_entry_snapshot(index)
    }

    pub fn program_extra_softap_rx_block_ack_entry(
        &mut self,
        index: MacRxAgreementIndex,
        interface: MacInterface,
        peer: [u8; 6],
        tid: U32<{ rx_block_ack_entry_control::TID_WIDTH }>,
        starting_sequence: U32<{ rx_block_ack_entry_current_sequence::SEQUENCE_WIDTH }>,
        window: MacRxAgreementWindow,
    ) {
        self.pac_mut().mac.program_extra_softap_rx_block_ack_entry(
            index,
            interface,
            peer,
            tid,
            starting_sequence,
            window,
        );
    }

    pub fn delete_extra_softap_rx_block_ack_entry(&mut self, index: MacRxAgreementIndex) {
        self.pac_mut()
            .mac
            .delete_extra_softap_rx_block_ack_entry(index);
    }

    /// Whether the buffer status report and an answer to a Trigger count one
    /// traffic identifier's frames.
    pub fn set_he_trigger_based_tid(&mut self, tid: MacHeTid, state: TriggerBasedTid) {
        self.pac_mut().mac.set_he_trigger_based_tid(tid, state);
    }
}

#[cfg(test)]
mod tests;
