//! Hardware ownership, capabilities, and affine lifecycle transitions.

use crate::{
    radio::ieee80211::{mac as wifi_mac, station_wake::StationWakeState},
    radio::phy::i2c::PhyAdcRate,
    types::{
        MacInterruptMask, MacInterruptRawSnapshot, MacInterruptSnapshot, MacPowerInterruptSnapshot,
    },
};

use crate::{
    Future, PacMacInterruptEnableRegisters, PacMacInterruptEventRegisters,
    PacMacPowerInterruptRegisters, RadioPhyRegisters, types,
};

use crate::radio::ieee80211::registers::{Chip, MacPlacement, WifiRadioRegisters};
use crate::radio::phy::registers::{RadioPhyParts, RadioPlacement};
use crate::radio::phy::{baseband::ops as bb_ops, route::PhyRouteState};
use crate::types::TxIqMismatchPolarity;

pub use crate::radio::phy::registration::{PhyRegistrationEpoch, PhyRegistrationGrant};

use crate::radio::domain::PhyHardware;

pub(crate) mod sealed {

    use crate::radio::phy::route::PhyRouteState;

    use super::RadioPhyRegisters;

    pub trait SharedPhyAccess {
        /// Where the registers live: the chip's blocks, or a test's memory.
        type Placement: crate::radio::phy::registers::RadioPlacement;
        fn pac(&self) -> &RadioPhyRegisters<Self::Placement>;
        /// The route PHY software state lent together with the registers.
        fn route_state(&self) -> &PhyRouteState;
        /// Borrow the shared PHY registers together with the route's state
        /// (the PHY's registration epoch).
        fn parts_mut(&mut self) -> (&mut RadioPhyRegisters<Self::Placement>, &mut PhyRouteState);
        /// The analog bus the PHY is lent with its registers.
        fn bus(
            &self,
        ) -> &oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::AnalogBus<
            <Self::Placement as crate::radio::phy::registers::RadioPlacement>::I2c,
            <Self::Placement as crate::radio::phy::registers::RadioPlacement>::I2cRam,
        >;
        /// The analog bus the PHY is lent with its registers.
        fn bus_mut(
            &mut self,
        ) -> &mut oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::AnalogBus<
            <Self::Placement as crate::radio::phy::registers::RadioPlacement>::I2c,
            <Self::Placement as crate::radio::phy::registers::RadioPlacement>::I2cRam,
        >;
    }

    pub trait SharedPhyContext {}

    pub trait PhyInitializationAccess {}
}

/// Sealed protocol-neutral port accepted by named PHY HAL operations.
///
/// External crates can borrow a lent [`PhyHardware`] or channel HAL but cannot implement this trait for an arbitrary owner or recover
/// the underlying PAC.
pub trait SharedPhyAccess: sealed::SharedPhyAccess {
    /// The registration that currently describes this PHY partition.
    ///
    /// A registration result held apart from its hardware is valid for this
    /// borrow only while its recorded epoch equals this value.
    fn registration_epoch(&self) -> Option<PhyRegistrationEpoch> {
        sealed::SharedPhyAccess::route_state(self).registration_epoch()
    }

    fn enable_phy_calibration_clock(&mut self) {
        crate::radio::phy::clock::ops::enable_calibration_clock(
            &mut phy_blocks_mut(self).phy_clock_oracle,
        );
    }

    fn disable_phy_calibration_clock(&mut self) {
        crate::radio::phy::clock::ops::disable_calibration_clock(
            &mut phy_blocks_mut(self).phy_clock_oracle,
        );
    }

    fn set_rx_gain_dc_calibration(&mut self, calibration: crate::types::PhyRxGainDcCalibration) {
        bb_ops::set_rx_gain_dc_calibration(
            &mut phy_blocks_mut(self).phy_baseband_config_oracle,
            calibration,
        );
    }

    fn configure_power_control_tone(&mut self, selector: u16, step: u8) {
        bb_ops::configure_power_control_tone(
            &mut phy_blocks_mut(self).phy_baseband_config_oracle,
            selector,
            step,
        );
    }

    /// The ROM power-control tone's stop before its 5 µs wait.
    fn disarm_power_control_tone(&mut self, selector: u16, step: u8) {
        bb_ops::disarm_power_control_tone(
            &mut phy_blocks_mut(self).phy_baseband_config_oracle,
            selector,
            step,
        );
    }

    /// The ROM power-control tone's stop after its 5 µs wait.
    fn release_power_control_tone(&mut self) {
        bb_ops::release_power_control_tone(&mut phy_blocks_mut(self).phy_baseband_config_oracle);
    }

    fn start_calibration_tone(&mut self, selector: u16, step: u8) {
        bb_ops::start_calibration_tone(
            &mut phy_blocks_mut(self).phy_baseband_config_oracle,
            selector,
            step,
        );
    }

    fn stop_calibration_tone(&mut self, selector: u16, step: u8) {
        bb_ops::stop_calibration_tone(
            &mut phy_blocks_mut(self).phy_baseband_config_oracle,
            selector,
            step,
        );
    }

    fn begin_tx_iq_correction(&mut self) {
        bb_ops::begin_tx_iq_correction(&mut phy_blocks_mut(self).phy_baseband_config_oracle);
    }

    fn end_tx_iq_correction(&mut self) {
        bb_ops::end_tx_iq_correction(&mut phy_blocks_mut(self).phy_baseband_config_oracle);
    }

    fn configure_txiq_mismatch_power_first(
        &mut self,
        polarity: TxIqMismatchPolarity,
        attenuation: u8,
        selector: u16,
    ) {
        bb_ops::configure_txiq_mismatch_power_first(
            &mut phy_blocks_mut(self).phy_baseband_config_oracle,
            polarity,
            attenuation,
            selector,
        );
    }

    fn configure_txiq_mismatch_power_second(&mut self, polarity: TxIqMismatchPolarity) {
        bb_ops::configure_txiq_mismatch_power_second(
            &mut phy_blocks_mut(self).phy_baseband_config_oracle,
            polarity,
        );
    }

    fn set_tx_iq_gain_coefficient(&mut self, coefficient: i8) {
        bb_ops::set_tx_iq_gain_coefficient(
            &mut phy_blocks_mut(self).phy_baseband_config_oracle,
            coefficient,
        );
    }

    fn set_tx_iq_phase_coefficient(&mut self, coefficient: i8) {
        bb_ops::set_tx_iq_phase_coefficient(
            &mut phy_blocks_mut(self).phy_baseband_config_oracle,
            coefficient,
        );
    }

    fn set_rx_iq_gain_coefficient(&mut self, coefficient: i8) {
        bb_ops::set_rx_iq_gain_coefficient(
            &mut phy_blocks_mut(self).phy_baseband_config_oracle,
            coefficient,
        );
    }

    fn set_rx_iq_phase_coefficient(&mut self, coefficient: i8) {
        bb_ops::set_rx_iq_phase_coefficient(
            &mut phy_blocks_mut(self).phy_baseband_config_oracle,
            coefficient,
        );
    }

    fn configure_rx_iq_calibration_mode(&mut self) {
        bb_ops::configure_rx_iq_calibration_mode(
            &mut phy_blocks_mut(self).phy_baseband_config_oracle,
        );
    }

    fn configure_adc_rate(&mut self, rate: PhyAdcRate) {
        bb_ops::configure_adc_rate(&mut phy_blocks_mut(self).phy_baseband_config_oracle, rate);
    }

    fn set_power_detector_tone(&mut self, tone: crate::types::PhyTone) {
        bb_ops::set_power_detector_tone(&mut phy_blocks_mut(self).phy_baseband_config_oracle, tone);
    }

    fn stop_power_detector_tone(&mut self) {
        bb_ops::stop_power_detector_tone(&mut phy_blocks_mut(self).phy_baseband_config_oracle);
    }

    /// The complete pinned libphy `phy_stop_tx_tone_new` leaf: both tone
    /// paths off, the DAC scale and the TX gain compensation untouched.
    fn stop_calibration_tone_paths(&mut self) {
        bb_ops::stop_calibration_tone_paths(&mut phy_blocks_mut(self).phy_baseband_config_oracle);
    }

    fn trigger_tx_dc_measurement(&mut self) {
        bb_ops::trigger_tx_dc_measurement(&mut phy_blocks_mut(self).phy_baseband_config_oracle);
    }

    fn tx_dc_measurement_is_ready(&mut self) -> bool {
        bb_ops::tx_dc_measurement_is_ready(&phy_blocks(self).phy_baseband_config_oracle)
    }

    fn sample_tx_dc_comparators(&mut self) -> [bool; 2] {
        bb_ops::sample_tx_dc_comparators(&phy_blocks(self).phy_baseband_config_oracle)
    }

    fn clear_tx_dc_measurement(&mut self) {
        bb_ops::clear_tx_dc_measurement(&mut phy_blocks_mut(self).phy_baseband_config_oracle);
    }

    fn open_frontend_baseband_internal_clocks(&mut self) {
        crate::radio::phy::clock::ops::open_frontend_baseband_internal_clocks(
            &mut phy_blocks_mut(self).phy_clock_oracle,
        );
    }

    fn power_on_rf_circuits(&mut self) {
        phy_pac_mut(self).power_on_rf_circuits();
    }

    fn power_off_rf_circuits(&mut self) {
        phy_pac_mut(self).power_off_rf_circuits();
    }

    fn tie_baseband_i2c_power(&mut self) {
        phy_pac_mut(self).tie_baseband_i2c_power();
    }

    fn clear_immediate_clock_power(&mut self) {
        phy_pac_mut(self).clear_immediate_clock_power();
    }

    fn enable_frontend_baseband_power(&mut self) {
        phy_pac_mut(self).enable_frontend_baseband_power();
    }
}

/// Shared PHY access of the PHY's lifecycle owner: the PBus work-mode settle
/// decision and the leaves bounded by it take this owner, and a channel
/// transaction, which has [`SharedPhyAccess`] alone, cannot reach them.
pub trait SharedPhyContext: SharedPhyAccess + sealed::SharedPhyContext {}

/// Common PHY-initialization port that tracks temporary Wi-Fi-BB edges.
///
/// `register_chipv7_phy` temporarily drives the physical Wi-Fi-BB enable state
/// even when entered by a concurrent Bluetooth or IEEE 802.15.4 client. Implementations
/// sample it through the retained PAC owner; this capability conveys no Wi-Fi
/// MAC or protocol-role ownership.
pub trait PhyInitializationAccess: SharedPhyContext + sealed::PhyInitializationAccess {
    /// Begin a registration, retire every earlier epoch of this partition and
    /// give the registration's one grant.
    ///
    /// Registration calls this before its first hardware edge. Any other call
    /// only invalidates existing registration results; it cannot mint one.
    fn begin_registration(&mut self) -> PhyRegistrationGrant {
        PhyRegistrationGrant::new(
            sealed::SharedPhyAccess::parts_mut(self)
                .1
                .begin_registration_epoch(),
        )
    }
}

impl<P: RadioPlacement> sealed::SharedPhyAccess for PhyHardware<'_, P> {
    type Placement = P;

    fn pac(&self) -> &RadioPhyRegisters<P> {
        self.registers
    }

    fn route_state(&self) -> &PhyRouteState {
        self.restore
    }

    fn parts_mut(&mut self) -> (&mut RadioPhyRegisters<P>, &mut PhyRouteState) {
        (self.registers, self.restore)
    }

    fn bus(
        &self,
    ) -> &oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::AnalogBus<P::I2c, P::I2cRam> {
        self.bus
    }

    fn bus_mut(
        &mut self,
    ) -> &mut oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::AnalogBus<P::I2c, P::I2cRam> {
        self.bus
    }
}

impl<P: RadioPlacement> sealed::SharedPhyContext for PhyHardware<'_, P> {}

impl<P: RadioPlacement> SharedPhyAccess for PhyHardware<'_, P> {}
impl<P: RadioPlacement> SharedPhyContext for PhyHardware<'_, P> {}

impl<P: RadioPlacement> sealed::PhyInitializationAccess for PhyHardware<'_, P> {}

impl<P: RadioPlacement> PhyInitializationAccess for PhyHardware<'_, P> {}

/// The PHY's registers lent with the powered temperature sensor beside
/// them: what an operation that reads the sensor is lent.
pub struct SensedHardware<'a, P: RadioPlacement = crate::radio::phy::registers::ChipPlacement> {
    pub(crate) hardware: PhyHardware<'a, P>,
    pub(crate) sensor: crate::peripherals::temperature_sensor::TemperatureReader<'a, P>,
}

impl<'a, P: RadioPlacement> SensedHardware<'a, P> {
    /// The registers alone.
    pub fn hardware_mut(&mut self) -> &mut PhyHardware<'a, P> {
        &mut self.hardware
    }

    /// `hardware` with the powered sensor's reader beside it.
    pub fn new(
        hardware: PhyHardware<'a, P>,
        sensor: crate::peripherals::temperature_sensor::TemperatureReader<'a, P>,
    ) -> Self {
        Self { hardware, sensor }
    }
}

impl<P: RadioPlacement> sealed::SharedPhyAccess for SensedHardware<'_, P> {
    type Placement = P;

    fn pac(&self) -> &RadioPhyRegisters<P> {
        sealed::SharedPhyAccess::pac(&self.hardware)
    }

    fn route_state(&self) -> &PhyRouteState {
        sealed::SharedPhyAccess::route_state(&self.hardware)
    }

    fn parts_mut(&mut self) -> (&mut RadioPhyRegisters<P>, &mut PhyRouteState) {
        sealed::SharedPhyAccess::parts_mut(&mut self.hardware)
    }

    fn bus(
        &self,
    ) -> &oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::AnalogBus<P::I2c, P::I2cRam> {
        sealed::SharedPhyAccess::bus(&self.hardware)
    }

    fn bus_mut(
        &mut self,
    ) -> &mut oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::AnalogBus<P::I2c, P::I2cRam> {
        sealed::SharedPhyAccess::bus_mut(&mut self.hardware)
    }
}

impl<P: RadioPlacement> sealed::SharedPhyContext for SensedHardware<'_, P> {}
impl<P: RadioPlacement> SharedPhyAccess for SensedHardware<'_, P> {}
impl<P: RadioPlacement> SharedPhyContext for SensedHardware<'_, P> {}
impl<P: RadioPlacement> sealed::PhyInitializationAccess for SensedHardware<'_, P> {}
impl<P: RadioPlacement> PhyInitializationAccess for SensedHardware<'_, P> {}

/// An access that is lent the powered temperature sensor: the sensor's
/// atoms over the access's analog bus.
pub trait SensorAccess: SharedPhyAccess {
    /// The sensor's code: one read of its control word.
    fn temperature_code(&self) -> u8;

    /// The sensor's DAC field read over the access's bus, its wait `wait`.
    ///
    /// # Errors
    ///
    /// The transaction's fault: its wait ran out.
    fn read_temperature_dac<W: oer_portable_time_contracts_settle::Wait>(
        &mut self,
        wait: W,
    ) -> Result<u8, oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::Fault<W::Exhausted>>;

    /// `dac` written into the sensor's DAC field over the access's bus,
    /// its wait `wait`.
    ///
    /// # Errors
    ///
    /// The transaction's fault: its wait ran out.
    fn write_temperature_dac<W: oer_portable_time_contracts_settle::Wait>(
        &mut self,
        dac: crate::peripherals::temperature_sensor::SensorDac,
        wait: W,
    ) -> Result<(), oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::Fault<W::Exhausted>>;
}

impl<P: RadioPlacement> SensorAccess for SensedHardware<'_, P> {
    fn temperature_code(&self) -> u8 {
        self.sensor.code()
    }

    fn read_temperature_dac<W: oer_portable_time_contracts_settle::Wait>(
        &mut self,
        wait: W,
    ) -> Result<u8, oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::Fault<W::Exhausted>> {
        self.sensor.read_dac(self.hardware.bus.master(), wait)
    }

    fn write_temperature_dac<W: oer_portable_time_contracts_settle::Wait>(
        &mut self,
        dac: crate::peripherals::temperature_sensor::SensorDac,
        wait: W,
    ) -> Result<(), oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::Fault<W::Exhausted>> {
        self.sensor.write_dac(self.hardware.bus.master(), dac, wait)
    }
}

/// The placement of the registers an access holds.
type PlacementOf<A> = <A as sealed::SharedPhyAccess>::Placement;

pub(crate) fn phy_pac<A: SharedPhyAccess + ?Sized>(
    access: &A,
) -> &RadioPhyRegisters<PlacementOf<A>> {
    sealed::SharedPhyAccess::pac(access)
}

pub(crate) fn phy_pac_mut<A: SharedPhyAccess + ?Sized>(
    access: &mut A,
) -> &mut RadioPhyRegisters<PlacementOf<A>> {
    sealed::SharedPhyAccess::parts_mut(access).0
}

/// The generated blocks of the radio-PHY partition the access holds.
pub(crate) fn phy_blocks<A: SharedPhyAccess + ?Sized>(
    access: &A,
) -> &RadioPhyParts<PlacementOf<A>> {
    &phy_pac(access).peripherals
}

/// The generated blocks of the radio-PHY partition the access holds.
pub(crate) fn phy_blocks_mut<A: SharedPhyAccess + ?Sized>(
    access: &mut A,
) -> &mut RadioPhyParts<PlacementOf<A>> {
    &mut phy_pac_mut(access).peripherals
}

/// The analog bus the access is lent.
pub(crate) fn analog_bus<A: SharedPhyAccess + ?Sized>(
    access: &A,
) -> &oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::AnalogBus<
    <PlacementOf<A> as crate::radio::phy::registers::RadioPlacement>::I2c,
    <PlacementOf<A> as crate::radio::phy::registers::RadioPlacement>::I2cRam,
> {
    sealed::SharedPhyAccess::bus(access)
}

/// The analog bus the access is lent.
pub(crate) fn analog_bus_mut<A: SharedPhyAccess + ?Sized>(
    access: &mut A,
) -> &mut oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::AnalogBus<
    <PlacementOf<A> as crate::radio::phy::registers::RadioPlacement>::I2c,
    <PlacementOf<A> as crate::radio::phy::registers::RadioPlacement>::I2cRam,
> {
    sealed::SharedPhyAccess::bus_mut(access)
}

/// Opaque task-side owner of the running Wi-Fi MAC partition.
///
/// A prepared MAC becomes this owner as its core opens
/// ([`PreparedMac::open`](crate::radio::ieee80211::client::PreparedMac::open)). It holds the Wi-Fi MAC registers only:
/// the Wi-Fi hot path needs no radio domain, and every operation that
/// touches shared radio registers borrows them from the radio domain. It can move
/// between lifecycle owners and the driver, but exposes no PAC owner,
/// dereference operation, or generic register callback.
///
/// Moving the owner transfers its authority rather than copying access:
///
/// ```compile_fail,E0382
/// use oer_soc_espressif_esp32s31_hal::system::owner::RadioAccess;
/// fn duplicate(owner: RadioAccess) -> (RadioAccess, RadioAccess) {
///     (owner, owner)
/// }
/// ```
///
/// A live MAC transaction excludes a second mutable transaction:
///
/// ```compile_fail,E0499
/// use oer_soc_espressif_esp32s31_hal::system::owner::RadioAccess;
/// fn overlap(owner: &mut RadioAccess) {
///     let first = owner.wifi_mac_hal();
///     let second = owner.wifi_mac_hal();
///     drop((first, second));
/// }
/// ```
pub struct RadioAccess<M: MacPlacement = Chip> {
    pub(crate) registers: WifiRadioRegisters<M>,
    station_wake: StationWakeState,
}

impl<M: MacPlacement> RadioAccess<M> {
    pub(crate) fn from_clocked(
        registers: WifiRadioRegisters<M>,
        station_wake: StationWakeState,
    ) -> Self {
        Self {
            registers,
            station_wake,
        }
    }

    /// The registers alone: the station's schedule is the run's, and ends with
    /// it.
    pub(crate) fn into_registers(self) -> WifiRadioRegisters<M> {
        self.registers
    }

    pub fn wifi_mac_hal(&mut self) -> wifi_mac::WifiMacHal<'_, M> {
        wifi_mac::WifiMacHal::from_mac(&mut self.registers)
    }

    /// The words the vendor's `hal_deinit` takes back, as they read now.
    pub fn taken_back_words(
        &self,
    ) -> crate::radio::ieee80211::registers::channel::MacTakenBackWords {
        self.registers.taken_back_words()
    }

    /// Stop the station's TBTT, whether a schedule runs or not.
    pub fn stop_station_tbtt(&mut self) {
        self.registers.stop_station_tbtt();
        self.station_wake = StationWakeState::default();
    }
}

impl RadioAccess {
    /// Construct the running register owner inside an isolated validation
    /// image without exposing the underlying PAC owner.
    #[cfg(test)]
    #[doc(hidden)]
    pub fn claim_for_host_test() -> Self {
        let (_shared, partitions) = crate::system::root::RadioHardware::for_host_test()
            .split(crate::system::root::host_place());
        let (mac, _rx_dma) = partitions.wifi.into_parts();
        Self::from_clocked(WifiRadioRegisters::new(mac), StationWakeState::default())
    }

    /// Replace the station TSF through this unique owner. A live HAL borrow
    /// prevents this transaction at compile time.
    pub fn set_station_tsf(&mut self, value: u64) {
        self.wifi_mac_hal().set_station_tsf(value);
    }

    /// Read the calibrated baseband observation without exposing the PAC
    /// owner or its register encoding.
    pub fn read_noise_floor_dbm(&self) -> i8 {
        self.registers.read_noise_floor_dbm()
    }

    pub fn receive_statistics_snapshot(&self) -> wifi_mac::MacRxStatisticsSnapshot {
        self.registers.rx_statistics_snapshot()
    }

    pub fn transmit_statistics_snapshot(&self) -> wifi_mac::MacTxStatisticsSnapshot {
        self.registers.tx_statistics_snapshot()
    }

    pub fn coex_priority_snapshot(&self) -> wifi_mac::MacCoexPrioritySnapshot {
        self.registers.mac_coex_priority_snapshot()
    }

    /// Sample one ordinary direct receive-BA bank without exposing its PAC
    /// owner.
    pub fn rx_block_ack_entry_snapshot(
        &mut self,
        index: u8,
    ) -> Option<wifi_mac::RxBlockAckEntrySnapshot> {
        let index = types::MacRxBlockAckEntryIndex::new(u32::from(index))?;
        self.wifi_mac_hal().rx_block_ack_entry_snapshot(index)
    }

    /// Copy the reviewed Trigger-queue readback for one reservation.
    pub fn he_trigger_based_queue_snapshot(
        &self,
        reservation: types::MacHeTbLinkReservation,
    ) -> types::MacHeTriggerTxQueueSnapshot {
        self.registers.he_trigger_based_queue_snapshot(reservation)
    }

    /// Borrow the Wi-Fi MAC together with the station wake state.
    pub(crate) fn station_wake_parts_mut(
        &mut self,
    ) -> (&mut WifiRadioRegisters, &mut StationWakeState) {
        (&mut self.registers, &mut self.station_wake)
    }

    /// Borrow the station TBTT and modem-wakeup capability. Both wake banks
    /// are Wi-Fi MAC registers, so this needs no radio domain.
    pub fn station_wake_hal(
        &mut self,
    ) -> crate::radio::ieee80211::station_wake::StationWakeHal<'_> {
        let (registers, state) = self.station_wake_parts_mut();
        crate::radio::ieee80211::station_wake::StationWakeHal::from_owned(registers, state)
    }
}

#[cfg(test)]
mod access_tests;

/// Proof that the connected-STA beacon-filter policy was applied.
pub struct ConnectedStaInterruptPrepared {
    pub(crate) _private: (),
}

impl RadioAccess {
    /// Disable vendor hardware beacon filtering before a connected STA
    /// epoch: CONTROL bits 2:0. The matching interrupt-enable field stays
    /// clear in every image the radio interrupt handler publishes.
    pub fn prepare_connected_sta_without_power_save(&mut self) -> ConnectedStaInterruptPrepared {
        let _ = self.registers.prepare_connected_sta_without_power_save();
        ConnectedStaInterruptPrepared { _private: () }
    }
}

/// The Wi-Fi MAC's interrupt banks, as the root hands them out: the MAC
/// bank's enable word, its events and the WDEVPWR bank, each one owner.
#[must_use = "the Wi-Fi interrupt banks are the receive port's and the MAC handler's"]
pub struct WifiInterruptBanks {
    /// The MAC bank's enable word (`MODEM_WIFI_MAC`): the receive port's.
    pub mac_enable: MacInterruptEnableRegisters,
    /// The MAC bank's events (`MODEM_WIFI_MAC`): the MAC handler's.
    pub mac_events: MacInterruptEventRegisters,
    /// The WDEVPWR bank (`MODEM_WIFI_PWR`).
    pub power: MacPowerInterruptRegisters,
}

impl WifiInterruptBanks {
    /// Take the banks from the root's partition. This performs no MMIO.
    pub(crate) fn new(
        partition: oer_soc_espressif_esp32s31_pac::ownership::WifiInterruptPeripherals,
    ) -> Self {
        let (enable, events, power) =
            crate::radio::ieee80211::registers::interrupt_banks(partition);
        Self {
            mac_enable: MacInterruptEnableRegisters { inner: enable },
            mac_events: MacInterruptEventRegisters { inner: events },
            power: MacPowerInterruptRegisters { inner: power },
        }
    }
}

/// The MAC interrupt bank's enable word as the root hands it out: it masks
/// the bank, and enables causes only with the authority of its events
/// ([`Self::with_events`]).
#[must_use = "dropping a radio partition permanently loses its register authority"]
pub struct MacInterruptEnableRegisters {
    pub(crate) inner: PacMacInterruptEnableRegisters,
}

impl MacInterruptEnableRegisters {
    /// Mask every MAC source; nothing is acknowledged.
    pub fn mask_all_mac_interrupts(&mut self) {
        self.inner.mask_all_mac_interrupts();
    }

    /// The enable word with the authority of the bank's events: their part
    /// bound to its handler, or no line receiving the source.
    pub fn with_events(
        self,
        _authority: &impl oer_soc_espressif_family_interrupt_table::EventAuthority<
            MacInterruptEventRegisters,
        >,
    ) -> MacInterruptEnable {
        MacInterruptEnable { inner: self.inner }
    }
}

/// The MAC interrupt bank's enable word, its events' authority given: the
/// receive port's, which publishes the bank's mask and masks it.
#[must_use = "dropping a radio partition permanently loses its register authority"]
pub struct MacInterruptEnable<M: MacPlacement = Chip> {
    pub(crate) inner: PacMacInterruptEnableRegisters<M>,
}

impl<M: MacPlacement> MacInterruptEnable<M> {
    /// Change only RX delivery enables; preserve other lanes and acknowledge nothing.
    pub fn set_mac_rx_interrupt_enable(
        &mut self,
        enabled: crate::radio::ieee80211::registers::MacRxInterrupts,
    ) {
        self.inner.set_mac_rx_interrupt_enable(enabled);
    }

    /// Mask every MAC source; nothing is acknowledged.
    pub fn mask_all_mac_interrupts(&mut self) {
        self.inner.mask_all_mac_interrupts();
    }

    /// Publish one reviewed MAC interrupt mask.
    pub fn publish_mac_interrupt_mask(&mut self, event_mask: MacInterruptMask) {
        crate::radio::ieee80211::client::measure_put(9, &[0x2010_4c44, 0x2010_4c48]);
        let start = &crate::radio::ieee80211::client::MEASURE[0];
        let now = start.load(core::sync::atomic::Ordering::Relaxed);
        start.store((now + 1).min(4), core::sync::atomic::Ordering::Relaxed);
        self.inner.publish_mac_interrupt_mask(event_mask);
    }

    pub fn mask_rx_delivery_interrupts(&mut self) {
        self.inner.mask_rx_delivery_interrupts();
    }

    pub fn unmask_rx_delivery_interrupts(&mut self) {
        self.inner.unmask_rx_delivery_interrupts();
    }
}

/// The MAC interrupt bank's events (`MODEM_WIFI_MAC`): its raw, status and
/// clear words, which the MAC handler holds.
#[must_use = "dropping a radio partition permanently loses its register authority"]
pub struct MacInterruptEventRegisters {
    pub(crate) inner: PacMacInterruptEventRegisters,
}

impl oer_portable_machine_mmio::InterruptSource for MacInterruptEventRegisters {
    const SOURCE: oer_portable_machine_mmio::SourceNumber =
        <oer_ip_espressif_wifi_mac_block::registers::InterruptEvents<
            oer_portable_machine_mmio::At<oer_soc_espressif_esp32s31_pac::instances::WifiMac>,
        > as oer_portable_machine_mmio::InterruptSource>::SOURCE;
}

impl MacInterruptEventRegisters {
    pub fn mac_interrupt_status(&self) -> MacInterruptSnapshot {
        self.inner.mac_interrupt_status()
    }

    /// Sample unmasked MAC RAW for inspection and one acknowledgement.
    pub fn mac_interrupt_raw(&self) -> MacInterruptRawSnapshot {
        self.inner.mac_interrupt_raw()
    }

    /// Acknowledge only the sampled RAW events.
    pub fn acknowledge_mac_interrupt_raw(&mut self, snapshot: MacInterruptRawSnapshot) {
        self.inner.acknowledge_mac_interrupt_raw(snapshot);
    }

    pub fn acknowledge_mac_interrupts(&mut self, snapshot: MacInterruptSnapshot) {
        self.inner.acknowledge_mac_interrupts(snapshot);
    }
}

/// The WDEVPWR interrupt bank (`MODEM_WIFI_PWR`).
pub struct MacPowerInterruptRegisters<M: MacPlacement = Chip> {
    pub(crate) inner: PacMacPowerInterruptRegisters<M>,
}

impl oer_portable_machine_mmio::InterruptSource for MacPowerInterruptRegisters {
    const SOURCE: oer_portable_machine_mmio::SourceNumber =
        <oer_soc_espressif_esp32s31_pac::modem_pwr::WifiMacPowerInterruptEvents as oer_portable_machine_mmio::InterruptSource>::SOURCE;
}

impl<M: MacPlacement> MacPowerInterruptRegisters<M> {
    /// Mask every WDEVPWR cause; nothing is acknowledged.
    pub fn mask_all_power_interrupts(&mut self) {
        self.inner.mask_all_power_interrupts();
    }

    /// Mask the bank and acknowledge what stands in it, by one sample of its
    /// raw word.
    pub fn clear_standing_power_interrupts(&mut self) {
        self.inner.clear_standing_power_interrupts();
    }

    /// Enable the station TBTT event.
    pub fn enable_station_tbtt_interrupt(&mut self) {
        self.inner.enable_station_tbtt_interrupt();
    }

    pub fn power_interrupt_status(&self) -> MacPowerInterruptSnapshot {
        self.inner.power_interrupt_status()
    }

    pub fn acknowledge_power_interrupts(&mut self, snapshot: MacPowerInterruptSnapshot) {
        self.inner.acknowledge_power_interrupts(snapshot);
    }
}

/// Executor-neutral interrupt/event edge.
pub trait AsyncEvent {
    type Event;
    type Error;

    fn wait(&mut self) -> impl Future<Output = Result<Self::Event, Self::Error>> + '_;
}

impl RadioAccess {
    /// Native twelve-bit NF code and decoded quarter-dB observation from one read.
    pub fn noise_floor_snapshot(&self) -> (u16, i32) {
        self.registers.noise_floor_snapshot()
    }
}
