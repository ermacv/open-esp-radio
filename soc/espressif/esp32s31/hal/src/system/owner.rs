//! Hardware ownership, capabilities, and affine lifecycle transitions.

use crate::radio::phy::i2c::PhyAdcRate;
use crate::{Future, RadioPhyRegisters};

use crate::radio::ieee80211::registers::{MacInterruptEventRegisters, MacPowerInterruptRegisters};
use crate::radio::phy::registers::{RadioPhyParts, RadioPlacement};
use crate::radio::phy::{baseband::ops as bb_ops, route::PhyRouteState};
use crate::types::TxIqMismatchPolarity;

pub use crate::radio::phy::registration::{PhyRegistrationEpoch, PhyRegistrationGrant};

use crate::radio::domain::{PhyHardware, WithCalibration, WithoutCalibration};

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

    pub trait CalibrationAccess {}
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

/// What the PHY calibration module's guard lends
/// ([`Calibrating`](crate::radio::domain::Calibrating)), its clocks held for the length of the loan:
/// an operation that reaches a block which needs them, the baseband's receive block
/// (HW_S31_WIFI_BB_BRX_NEEDS_WIFI_APB_20261226), is asked of it alone.
pub trait CalibrationAccess: PhyInitializationAccess + sealed::CalibrationAccess {}

impl<P: RadioPlacement> sealed::CalibrationAccess for PhyHardware<'_, P, WithCalibration> {}
impl<P: RadioPlacement> CalibrationAccess for PhyHardware<'_, P, WithCalibration> {}
impl<P: RadioPlacement> sealed::CalibrationAccess for SensedHardware<'_, P, WithCalibration> {}
impl<P: RadioPlacement> CalibrationAccess for SensedHardware<'_, P, WithCalibration> {}

impl<P: RadioPlacement, C> sealed::SharedPhyAccess for PhyHardware<'_, P, C> {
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

impl<P: RadioPlacement, C> sealed::SharedPhyContext for PhyHardware<'_, P, C> {}

impl<P: RadioPlacement, C> SharedPhyAccess for PhyHardware<'_, P, C> {}
impl<P: RadioPlacement, C> SharedPhyContext for PhyHardware<'_, P, C> {}

impl<P: RadioPlacement, C> sealed::PhyInitializationAccess for PhyHardware<'_, P, C> {}

impl<P: RadioPlacement, C> PhyInitializationAccess for PhyHardware<'_, P, C> {}

/// The PHY's registers lent with the powered temperature sensor beside
/// them: what an operation that reads the sensor is lent.
pub struct SensedHardware<
    'a,
    P: RadioPlacement = crate::radio::phy::registers::ChipPlacement,
    C = WithoutCalibration,
> {
    pub(crate) hardware: PhyHardware<'a, P, C>,
    pub(crate) sensor: crate::peripherals::temperature_sensor::TemperatureReader<'a, P>,
}

impl<'a, P: RadioPlacement, C> SensedHardware<'a, P, C> {
    /// The registers alone.
    pub fn hardware_mut(&mut self) -> &mut PhyHardware<'a, P, C> {
        &mut self.hardware
    }

    /// `hardware` with the powered sensor's reader beside it.
    pub fn new(
        hardware: PhyHardware<'a, P, C>,
        sensor: crate::peripherals::temperature_sensor::TemperatureReader<'a, P>,
    ) -> Self {
        Self { hardware, sensor }
    }
}

impl<P: RadioPlacement, C> sealed::SharedPhyAccess for SensedHardware<'_, P, C> {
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

impl<P: RadioPlacement, C> sealed::SharedPhyContext for SensedHardware<'_, P, C> {}
impl<P: RadioPlacement, C> SharedPhyAccess for SensedHardware<'_, P, C> {}
impl<P: RadioPlacement, C> SharedPhyContext for SensedHardware<'_, P, C> {}
impl<P: RadioPlacement, C> sealed::PhyInitializationAccess for SensedHardware<'_, P, C> {}
impl<P: RadioPlacement, C> PhyInitializationAccess for SensedHardware<'_, P, C> {}

/// An access that is lent the powered temperature sensor: the sensor's
/// atoms over the access's analog bus.
pub trait SensorAccess: SharedPhyAccess {
    /// The sensor's code: one read of its control word.
    fn temperature_code(&self) -> crate::peripherals::temperature_sensor::Code;

    /// The sensor's DAC field read over the access's bus, its wait `wait`.
    ///
    /// # Errors
    ///
    /// The transaction's fault: its wait ran out.
    fn read_temperature_dac<W: oer_portable_time_contracts_settle::Wait>(
        &mut self,
        wait: W,
    ) -> Result<u8, oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::Fault<W::Exhausted>>;

    /// `range` written over the access's bus,
    /// its wait `wait`.
    ///
    /// # Errors
    ///
    /// The transaction's fault: its wait ran out.
    fn write_temperature_range<W: oer_portable_time_contracts_settle::Wait>(
        &mut self,
        range: crate::peripherals::temperature_sensor::Range,
        wait: W,
    ) -> Result<(), oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::Fault<W::Exhausted>>;
}

impl<P: RadioPlacement, C> SensorAccess for SensedHardware<'_, P, C> {
    fn temperature_code(&self) -> crate::peripherals::temperature_sensor::Code {
        self.sensor.code()
    }

    fn read_temperature_dac<W: oer_portable_time_contracts_settle::Wait>(
        &mut self,
        wait: W,
    ) -> Result<u8, oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::Fault<W::Exhausted>> {
        self.sensor.read_dac(self.hardware.bus.master(), wait)
    }

    fn write_temperature_range<W: oer_portable_time_contracts_settle::Wait>(
        &mut self,
        range: crate::peripherals::temperature_sensor::Range,
        wait: W,
    ) -> Result<(), oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::Fault<W::Exhausted>> {
        self.sensor
            .write_range(self.hardware.bus.master(), range, wait)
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

/// What the root hands out of the Wi-Fi MAC's interrupts beside the MAC: its handler's words,
/// and the WDEVPWR bank. The enables of the MAC's two banks are the MAC's own.
#[must_use = "the Wi-Fi interrupt words are the MAC handler's and the receive port's"]
pub struct WifiInterruptBanks {
    /// The MAC bank's events (`MODEM_WIFI_MAC`): the MAC handler's.
    pub mac_events: MacInterruptEventRegisters,
    /// The WDEVPWR bank (`MODEM_WIFI_PWR`).
    pub power: MacPowerInterruptRegisters,
}

impl WifiInterruptBanks {
    /// Take the WDEVPWR bank from the root's partition, and the handler's copy of the MAC bank's
    /// event words. This performs no MMIO.
    pub(crate) const fn new(
        partition: oer_soc_espressif_esp32s31_pac::ownership::WifiInterruptPeripherals,
        events: oer_ip_espressif_wifi_mac_block::registers::InterruptEvents<
            oer_portable_machine_mmio::At<oer_soc_espressif_esp32s31_pac::instances::WifiMac>,
        >,
    ) -> Self {
        Self {
            mac_events: <MacInterruptEventRegisters>::new(events),
            power: crate::radio::ieee80211::registers::power_interrupt_bank(partition),
        }
    }
}

/// Executor-neutral interrupt/event edge.
pub trait AsyncEvent {
    type Event;
    type Error;

    fn wait(&mut self) -> impl Future<Output = Result<Self::Event, Self::Error>> + '_;
}
