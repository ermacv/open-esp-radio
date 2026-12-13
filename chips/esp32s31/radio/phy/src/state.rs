//! Typed software state retained by the ESP32-S31 PHY.
//!
//! The vendor implementation stores unrelated configuration, calibration and
//! runtime values in a version-specific `phy_param` byte image. The Rust driver
//! keeps those values in semantic fields instead.  Vendor offsets belong to
//! vendor-comparison code, never to the live radio owner.

use crate::rx::gain_calibration::FINE_CODES;
use crate::{
    analog::dcode::PhyDcodeOutcome,
    analog::i2c::PhyRfInitParameterSnapshot,
    analog::temperature::PhyTemperatureOutcome,
    calibration::baseband::PhyRxGainMemoryParameters,
    calibration::bluetooth::PhyBluetoothTxGainInitTransition,
    channel::{ChannelRequest, PhyWifiTxGainImage},
    rx::gain::PhyRxGainInitParameters,
    rx::gain_calibration::{PhyRxGainDcParameters, PhyRxGainTables},
    rx::iq::PhyRxIqInitParameters,
    rx::saturation::PhyRxSaturation,
    tracking::calibration::PhyCalibrationTrackingParameters,
    tracking::i2c::PhyWifiI2cTrackingBand,
    tracking::power::PhyTxPowerTrackingParameters,
    tx::chain::TxResults,
    tx::dc_power_detector::{PhyTxDcPwdetOutcome, PhyTxDcPwdetParameters},
};

/// Channel 14's option of the vendor's channel procedure
/// (`phy_chan14_mic_cfg_new`'s gate, the byte `phy_param+38`): with it on,
/// every channel switch writes a field of the baseband and the most power
/// for channel 14 or for any other channel.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Channel14Mic {
    /// The vendor's procedure treats channel 14 as any channel.
    Off,
    /// The switch's channel-14 branch runs: at every switch it writes
    /// channel 14's field and publishes the TX gain again, and the tuned
    /// channel 14 caps every rate's target
    /// ([`crate::PhyChannelPowerCap`]).
    On,
}

/// The application's choice for one ESP32-S31 radio instance: what the
/// PHY's vendor cells do not fix.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyConfig {
    channel_14_mic: Channel14Mic,
}

impl PhyConfig {
    /// The configuration the product registers with.
    pub const fn production() -> Self {
        Self {
            channel_14_mic: Channel14Mic::Off,
        }
    }

    /// This configuration with channel 14's option `mic`.
    #[must_use]
    pub const fn with_channel_14_mic(self, mic: Channel14Mic) -> Self {
        Self {
            channel_14_mic: mic,
        }
    }
}

// The values a registration seeds its results with, before its
// calibrations replace them.
//
// SOURCE: pinned libphy `phy_init.o`, the initial `.data` of `phy_param` at
// the offset each line names, the same in the 22 vendor calibration blobs of
// tasks/601 except where the line says otherwise
// (oer-notes/research/620-step2-2026-12-07.md, section 1).

/// SOURCE: `phy_param[7]`, read by `phy_wifi_set_tx_gain_new`.
const INITIAL_WIFI_TX_GAIN_BASE: u8 = 0;

/// The tracking reference temperatures of one registration, in °C.
///
/// Each reference changes only at its update point below, which is where
/// the vendor stores the matching `phy_param` byte; the offsets appear only
/// in the calibration cross-check, not here.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct TemperatureReferences {
    /// RFPLL capacitor tracking (`phy_param[130]`).
    rfpll: i16,
    /// Common RX calibration tracking: DCODE, RX gain tables and the channel
    /// refresh (`phy_param[400]`).
    common: i16,
    /// TX DC and power-detector tracking (`phy_param[72]`).
    transmit: i16,
    /// TX-power reference, the registration temperature before the TX-power
    /// calibration (`phy_param[302]`).
    power: i16,
    /// Temperature of the last TX-power tracking (`phy_param[4]`).
    power_tracking: i16,
}

impl TemperatureReferences {
    const ZERO: Self = Self {
        rfpll: 0,
        common: 0,
        transmit: 0,
        power: 0,
        power_tracking: 0,
    };

    pub(crate) const fn rfpll(&self) -> i16 {
        self.rfpll
    }

    pub(crate) const fn common(&self) -> i16 {
        self.common
    }

    pub(crate) const fn transmit(&self) -> i16 {
        self.transmit
    }

    pub(crate) const fn power(&self) -> i16 {
        self.power
    }

    pub(crate) const fn power_tracking(&self) -> i16 {
        self.power_tracking
    }

    /// The registration temperature step (`phy_get_temp_init`): it becomes
    /// the RFPLL reference (the vendor's guard, the frequency table's bit, is
    /// clear at every cold registration), before the TX-power calibration
    /// the TX-power and transmit references, and every registration
    /// restarts TX-power tracking from the TX-power reference.
    fn commit_registration(&mut self, temperature: i16) {
        self.rfpll = temperature;
        self.power = temperature;
        self.transmit = temperature;
        self.restart_power_tracking();
    }

    /// Restart TX-power tracking from the TX-power reference.
    const fn restart_power_tracking(&mut self) {
        self.power_tracking = self.power;
    }

    /// Freshly generated RX gain tables (`phy_set_rx_gain_table`).
    const fn commit_rx_gain_tables(&mut self, temperature: i16) {
        self.common = temperature;
    }

    /// An RFPLL tracking run that applied a correction.
    const fn commit_rfpll(&mut self, temperature: i16) {
        self.rfpll = temperature;
    }

    /// A calibration tracking run whose common branch completed.
    const fn commit_common(&mut self, temperature: i16) {
        self.common = temperature;
    }

    /// A calibration tracking run whose transmit branch completed.
    const fn commit_transmit(&mut self, temperature: i16) {
        self.transmit = temperature;
    }

    /// A TX-power tracking run that updated the gain.
    const fn commit_power_tracking(&mut self, temperature: i16) {
        self.power_tracking = temperature;
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct CommonPhyState {
    temperature: i16,
    temperature_acquisition: crate::tracking::temperature::StoredAcquisition,
    references: TemperatureReferences,
    tracking_gain_base: i8,
    sensor_index: u8,
    /// The cold calibration's results: written whole by it, from
    /// [`crate::calibration::cold::ColdResults::UNMEASURED`] at every
    /// registration.
    cold: crate::calibration::cold::ColdResults,
    temperature_debug: [u8; 2],
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct WifiPhyState {
    // Current archive's independent additive gain input. Its initial value is
    // zero; no full-calibration producer or physical unit is established yet.
    tracking_gain_base: u8,
    tx_i2c_tracking_band: PhyWifiI2cTrackingBand,
    /// The registration's saturation check: written by it, `Clear` from
    /// the profile step on; read by RX gain and the tracking's RX gain.
    rx_saturation: crate::rx::saturation::RxSaturation,
    /// The TX chain's places, lent to its program whole.
    tx: TxResults,
    /// RX IQ's coefficient, converted: written by the registration's RX
    /// IQ, read by RX gain's memory and the snapshot.
    rx_iq_coefficient: u16,
    /// The channel the last channel tuned. Before the registration's
    /// channel step it holds the registration's own channel
    /// ([`crate::channel::REGISTRATION_CHANNEL`]); no reader runs before
    /// that step (the tracking and the wake take a registration).
    channel: ChannelRequest,
    /// RX gain's place: written whole by the registration's RX gain,
    /// cleared at its profile step; the tracking replaces it whole.
    rx_gain_tables: crate::rx::gain_calibration::PhyRxGainTables,
}

/// Unique owner of all software state required after PHY registration.
///
/// The type is intentionally neither `Copy` nor `Clone`: moving it transfers
/// the authority to update the calibrated radio state.
pub struct PhyState {
    config: PhyConfig,
    common: CommonPhyState,
    wifi: WifiPhyState,
    /// The instant of the last tracking pass; none until the first. It
    /// outlives a close, as the calibration does.
    tracked_at: Option<oer_portable_time::Instant>,
    /// The PHY's diagnostic record.
    record: crate::record::PhyRecord,
}

/// The registered state's calibration results, field by field: a
/// diagnostic report a probe reads through the guard, made once a call.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyCalibrationSnapshot {
    pub common: PhyCommonCalibration,
    pub wifi: PhyWifiCalibration,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyCommonCalibration {
    /// Most recently observed temperature. This is observation state, not a
    /// calibration reference for any runtime tracking branch.
    pub temperature: i16,
    pub rfpll_reference_temperature: i16,
    pub rxcal_reference_temperature: i16,
    pub txcal_reference_temperature: i16,
    /// `phy_param[302]`, which the vendor's retained calibration restores and
    /// every registration copies into the tracking temperature.
    pub power_reference_temperature: i16,
    pub sensor_index: u8,
    pub rc_result: u8,
    pub filter_dcap: [u8; 5],
    pub dcode: [u8; 8],
    pub i2c_frequency_parameter: u8,
    pub xtal_duty: [u8; 3],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyWifiCalibration {
    pub rx_saturation: crate::rx::saturation::RxSaturation,
    pub tx_dco: [[u16; 4]; 5],
    pub tx_reference_codes: [i16; 2],
    pub tx_capacitance: [u8; 6],
    pub tx_power_curve: [i8; 3],
    pub tx_power_corrections: [i8; 3],
    pub tx_power_adjustment: i8,
    pub calibrated_attenuation: u8,
    pub tx_iq_config: u16,
    pub tx_iq_coefficient: u16,
    /// RX IQ's coefficient, converted.
    pub rx_iq_coefficient: u16,
    pub external_dcode: [u8; 2],
    pub calibration_temperature: i16,
    /// The tuned channel's number, as `phy_mhz2ieee` gives it: a word of
    /// the diagnostic record the probes send the host, not a value any
    /// module of ours reads.
    pub calibration_channel: u16,
    pub wifi_index_dc: [[u16; 2]; 8],
    pub wifi_fine_dc: [[u16; 2]; FINE_CODES],
    pub shared_index_dc: [[u16; 2]; 11],
}

/// The calibration tracking's thermal threshold, in PHY sensor units.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CalibrationThreshold {
    /// The vendor's: a branch is due when the temperature left its
    /// reference by 30 units.
    Vendor,
    /// A diagnostic threshold. Zero makes the common and the transmit
    /// branches due at every pass, the temperature unchanged.
    Diagnostic(u8),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyTemperatureTrackingDebug {
    pub first: u8,
    pub second: u8,
}

impl PhyTemperatureTrackingDebug {
    /// Optional RFPLL-cap threshold selected by the debug policy's first flag.
    pub const fn rfpll_threshold_override(self) -> Option<u8> {
        if self.first & 1 != 0 {
            Some(self.second)
        } else {
            None
        }
    }

    /// Optional calibration threshold selected independently by the second
    /// debug-policy flag. Both children intentionally share the same value.
    pub const fn calibration_threshold_override(self) -> Option<u8> {
        if self.first & 2 != 0 {
            Some(self.second)
        } else {
            None
        }
    }
}

impl PhyState {
    pub const fn new(config: PhyConfig) -> Self {
        let wifi_tracking_gain_base = INITIAL_WIFI_TX_GAIN_BASE;
        Self {
            config,
            common: CommonPhyState {
                temperature: 0,
                temperature_acquisition:
                    crate::tracking::temperature::StoredAcquisition::UNOBSERVED,
                references: TemperatureReferences::ZERO,
                tracking_gain_base: 0,
                sensor_index: 2,
                cold: crate::calibration::cold::ColdResults::UNMEASURED,
                temperature_debug: [0; 2],
            },
            wifi: WifiPhyState {
                tracking_gain_base: wifi_tracking_gain_base,
                tx_i2c_tracking_band: PhyWifiI2cTrackingBand::Nominal,
                rx_saturation: crate::rx::saturation::RxSaturation::Clear,
                tx: TxResults::UNMEASURED,
                rx_iq_coefficient: 0,
                channel: crate::channel::REGISTRATION_CHANNEL,
                rx_gain_tables: PhyRxGainTables::CLEARED,
            },
            tracked_at: None,
            record: crate::record::PhyRecord::CLEAN,
        }
    }

    /// The PHY's diagnostic record: the last wait of its hardware that ran
    /// out, and how many did since the registration began.
    pub const fn record(&self) -> &crate::record::PhyRecord {
        &self.record
    }

    /// The record, lent to a procedure that waits for its hardware.
    pub(crate) const fn record_mut(&mut self) -> &mut crate::record::PhyRecord {
        &mut self.record
    }

    /// The instant of the last tracking pass, none before the first.
    pub const fn tracked_at(&self) -> Option<oer_portable_time::Instant> {
        self.tracked_at
    }

    /// A tracking pass completed at `now`.
    pub(crate) const fn mark_tracked(&mut self, now: oer_portable_time::Instant) {
        self.tracked_at = Some(now);
    }

    pub const fn config(&self) -> &PhyConfig {
        &self.config
    }

    /// The temperature the last sample gave.
    pub(crate) const fn temperature(&self) -> i16 {
        self.common.temperature
    }

    /// The Wi-Fi PHY-I2C band the tracking last wrote.
    pub(crate) const fn wifi_i2c_band(&self) -> PhyWifiI2cTrackingBand {
        self.wifi.tx_i2c_tracking_band
    }

    /// Write the band the tracking has just written to the bus.
    pub(crate) const fn set_wifi_i2c_band(&mut self, band: PhyWifiI2cTrackingBand) {
        self.wifi.tx_i2c_tracking_band = band;
    }

    pub(crate) fn tracking_gain_generator(
        &self,
        frequency: crate::analog::rfpll::TableFrequency,
        gain_base: i8,
    ) -> crate::tx::gain::Generator {
        crate::channel::begin_wifi_tx_gain(crate::channel::wifi_tx_gain_request(
            &self.wifi.tx,
            frequency,
            gain_base,
        ))
    }

    pub(crate) const fn tracking_gain_seed(&self, gain_64: u16) -> Option<([u16; 4], u16)> {
        // These are the same quartet indices as the full concatenated view.
        // 0x20/0xa0 would read output32; neither recovered profile selects them.
        let [first, second, third] = self.wifi.tx.dc().power_detector_rows();
        let row = match gain_64 {
            0x80 => second,
            0x100 => third,
            0x20 | 0xa0 => return None,
            _ => first,
        };
        let [coefficient, _] = self.wifi.tx.iq().coefficient;
        Some((row, coefficient))
    }

    /// The Bluetooth step, after the TX chain whose places it reads.
    pub(crate) fn bluetooth_tx_gain_init_transition(
        &self,
        depth: crate::analog::pbus::PhyForceTxRxDepth,
        done: crate::tx::chain::TxChainDone,
    ) -> PhyBluetoothTxGainInitTransition {
        PhyBluetoothTxGainInitTransition::after_chain(&self.wifi.tx, done, depth)
    }

    /// The TX chain's places, lent to its program.
    pub(crate) fn tx_results_and_record(
        &mut self,
    ) -> (&mut TxResults, &mut crate::record::PhyRecord) {
        (&mut self.wifi.tx, &mut self.record)
    }

    /// The TX chain's places.
    pub const fn tx_results(&self) -> &TxResults {
        &self.wifi.tx
    }

    /// The TX chain's end: the TX IQ's temperature becomes the state's.
    pub fn apply_tx_chain_temperature(&mut self) {
        self.apply_temperature_outcome(self.wifi.tx.iq().temperature);
    }

    pub fn set_temperature_tracking_debug(&mut self, first: u8, second: u8) {
        self.common.temperature_debug = [first, second];
    }

    /// Select the calibration tracking's thermal threshold: the debug
    /// policy's second flag with its value. The RFPLL flag is kept; the two
    /// children share the value, as the policy's one byte does.
    pub fn set_calibration_threshold(&mut self, threshold: CalibrationThreshold) {
        let [first, second] = self.common.temperature_debug;
        self.common.temperature_debug = match threshold {
            CalibrationThreshold::Vendor => [first & !2, second],
            CalibrationThreshold::Diagnostic(value) => [first | 2, value],
        };
    }

    pub const fn temperature_tracking_debug(&self) -> PhyTemperatureTrackingDebug {
        PhyTemperatureTrackingDebug {
            first: self.common.temperature_debug[0],
            second: self.common.temperature_debug[1],
        }
    }

    pub const fn rx_gain_memory_parameters(&self) -> PhyRxGainMemoryParameters {
        PhyRxGainMemoryParameters {
            wifi_auxiliary: self.wifi.rx_iq_coefficient,
        }
    }

    /// The RX gain calibration's tables as they are confirmed.
    pub const fn rx_gain_tables(&self) -> PhyRxGainTables {
        self.wifi.rx_gain_tables
    }

    /// RX gain's place, lent to the registration's and the tracking's RX gain, with the
    /// record its waits write.
    pub(crate) const fn rx_gain_tables_and_record(
        &mut self,
    ) -> (&mut PhyRxGainTables, &mut crate::record::PhyRecord) {
        (&mut self.wifi.rx_gain_tables, &mut self.record)
    }

    pub const fn rx_gain_dc_parameters(&self) -> PhyRxGainDcParameters {
        PhyRxGainDcParameters {
            rx_saturation: self.wifi.rx_saturation,
        }
    }

    pub const fn rx_gain_init_parameters(&self) -> PhyRxGainInitParameters {
        PhyRxGainInitParameters {
            dc: self.rx_gain_dc_parameters(),
            memory: self.rx_gain_memory_parameters(),
        }
    }

    /// The registration's RX gain wrote its tables: the latest temperature
    /// becomes the common calibration reference, as `phy_set_rx_gain_table`
    /// of the pinned libphy stores `phy_param[0]` into `phy_param[400]`
    /// after publishing them.
    pub fn commit_rx_gain_tables(&mut self) {
        self.common
            .references
            .commit_rx_gain_tables(self.common.temperature);
    }

    pub fn apply_temperature_outcome(&mut self, outcome: PhyTemperatureOutcome) {
        self.common.temperature = outcome.temperature;
        self.common.temperature_acquisition = crate::tracking::temperature::StoredAcquisition::new(
            crate::tracking::temperature::Acquisition::Undated,
        );
        self.common.sensor_index = outcome.sensor_index;
    }

    /// Retained sensor value and its acquisition provenance, independent of
    /// the scheduler's last evaluation time.
    pub const fn temperature_observation(&self) -> crate::tracking::temperature::Observation {
        crate::tracking::temperature::Observation {
            value: self.common.temperature,
            acquisition: self.common.temperature_acquisition.get(),
        }
    }

    pub(crate) fn apply_observed_temperature_outcome(
        &mut self,
        outcome: PhyTemperatureOutcome,
        started: Option<u64>,
        completed: Option<u64>,
    ) {
        self.apply_temperature_outcome(outcome);
        if let (Some(started), Some(completed)) = (started, completed) {
            self.common.temperature_acquisition =
                crate::tracking::temperature::StoredAcquisition::new(
                    crate::tracking::temperature::Acquisition::Window { started, completed },
                );
        }
    }

    pub(crate) const fn rfpll_tracking_request(
        &self,
        threshold_override: Option<u8>,
    ) -> crate::tracking::rfpll::Request {
        crate::tracking::rfpll::Request {
            current_temperature: self.common.temperature,
            reference_temperature: self.common.references.rfpll(),
            current: self.wifi.channel.frequency,
            threshold_override,
        }
    }

    /// Write the RFPLL's reference after its correction ran: the
    /// temperature the pass decided at.
    pub(crate) const fn commit_rfpll_tracking(&mut self, reference: i16) {
        self.common.references.commit_rfpll(reference);
    }

    /// Project the RX and shared TX semantic references consumed by
    /// `phy_cal_param_track`.
    pub const fn calibration_tracking_parameters(
        &self,
        threshold_override: Option<u8>,
    ) -> PhyCalibrationTrackingParameters {
        PhyCalibrationTrackingParameters {
            current_temperature: self.common.temperature,
            common_reference_temperature: self.common.references.common(),
            transmit_reference_temperature: self.common.references.transmit(),
            threshold_override,
        }
    }

    /// The calibration tracking's common branch ended in success: its
    /// reference is the temperature now, which its channel read.
    pub(crate) const fn commit_common_reference(&mut self) {
        self.common
            .references
            .commit_common(self.common.temperature);
    }

    /// The calibration tracking's transmit branch ended in success: its
    /// reference is the temperature now.
    pub(crate) const fn commit_transmit_reference(&mut self) {
        self.common
            .references
            .commit_transmit(self.common.temperature);
    }

    /// Project the semantic state consumed by periodic TX-power tracking.
    ///
    pub const fn tx_power_tracking_parameters(&self) -> PhyTxPowerTrackingParameters {
        PhyTxPowerTrackingParameters {
            current_temperature: self.common.temperature,
            reference_temperature: self.common.references.power(),
            previous_tracking_temperature: self.common.references.power_tracking(),
            previous_tracking_gain_base: self.common.tracking_gain_base,
            wifi_gain_base: self.wifi.tracking_gain_base as i8,
        }
    }

    /// Write the tracking's new gain base, with the temperature it was
    /// recomputed at as the tracking's reference: the vendor's writes of
    /// `phy_param+0x4`, `+0x122` and Wi-Fi's `+0x123` in
    /// `phy_txpwr_cal_track_new`, here after the gain's publication.
    pub(crate) fn set_tx_power_tracking(&mut self, gain_base: i8) {
        self.common
            .references
            .commit_power_tracking(self.common.temperature);
        self.common.tracking_gain_base = gain_base;
        self.wifi.tracking_gain_base = gain_base as u8;
    }

    pub fn apply_dcode_outcome(&mut self, outcome: PhyDcodeOutcome) {
        self.wifi.tx.dcode = outcome;
    }

    pub const fn tx_dc_pwdet_parameters(&self) -> PhyTxDcPwdetParameters {
        PhyTxDcPwdetParameters {
            dco: self.wifi.tx.dc().power_detector_rows(),
        }
    }

    /// The TX DC's place, lent to the tracking's search through the power
    /// detector, with the record its waits write.
    pub(crate) const fn tx_dc_and_record(
        &mut self,
    ) -> (
        &mut crate::tx::dc_offset::TxDc,
        &mut crate::record::PhyRecord,
    ) {
        (&mut self.wifi.tx.dc, &mut self.record)
    }

    pub fn apply_tx_dc_pwdet_outcome(&mut self, outcome: PhyTxDcPwdetOutcome) {
        self.wifi.tx.dc.set_power_detector_rows(outcome.dco);
    }

    pub const fn rx_iq_parameters(&self) -> PhyRxIqInitParameters {
        PhyRxIqInitParameters {
            capacitance: self.wifi.tx.capacitance().capacitance,
            channel_6_dcode: self.wifi.tx.channel_6_dcode(),
            loopback_tx_iq: self.wifi.tx.iq().coefficient[1],
        }
    }

    /// RX IQ's coefficient, converted. The vendor's root also publishes
    /// channel 6 as the current channel; the channel step writes the
    /// channel before any reader, so it is not kept.
    pub fn apply_rx_iq_outcome(&mut self, coefficient: u16) {
        self.wifi.rx_iq_coefficient = coefficient;
    }

    /// Channel 14's option the registration chose.
    pub(crate) const fn channel_14_mic(&self) -> Channel14Mic {
        self.config.channel_14_mic
    }

    /// The Wi-Fi gain base the channel's TX gain is computed at, as the
    /// signed byte the vendor reads.
    pub(crate) const fn wifi_tx_gain_base(&self) -> i8 {
        self.wifi.tracking_gain_base as i8
    }

    /// The cap the tuned channel puts on every rate's target: channel 14's
    /// with its option on, none otherwise. Computed from the request the
    /// last channel tuned and the registration's option; nothing keeps it.
    pub fn channel_power_cap(&self) -> crate::PhyChannelPowerCap {
        match self.config.channel_14_mic {
            Channel14Mic::On if self.wifi.channel.frequency == crate::channel::CHANNEL_14 => {
                crate::PhyChannelPowerCap::Channel14Mic
            }
            Channel14Mic::On | Channel14Mic::Off => crate::PhyChannelPowerCap::None,
        }
    }

    /// The request the last channel tuned.
    pub const fn current_wifi_request(&self) -> ChannelRequest {
        self.wifi.channel
    }

    /// The width the last channel tuned.
    pub const fn current_wifi_channel_width(&self) -> crate::PhyChannelWidth {
        self.wifi.channel.width
    }

    /// Regenerate the Wi-Fi gain bank from live calibration state.
    pub fn wifi_tracking_gain_image(
        &self,
        frequency: crate::analog::rfpll::TableFrequency,
        gain_base: i8,
    ) -> PhyWifiTxGainImage {
        crate::channel::wifi_tx_gain_image(&self.wifi.tx, frequency, gain_base)
    }

    /// Regenerate the Wi-Fi calibration gain bank from a just-completed
    /// TXDC/PWDET result that has not yet reached the outer state commit.
    ///
    /// The periodic parent invokes the gain publisher immediately after TXDC
    /// and commits both effects only after restoring the RF guards. Using the
    /// retained state seed here would therefore republish the previous DCO.
    pub fn wifi_calibration_gain_image(
        &self,
        frequency: crate::analog::rfpll::TableFrequency,
        tx_dc_pwdet: PhyTxDcPwdetOutcome,
    ) -> PhyWifiTxGainImage {
        let mut image =
            self.wifi_tracking_gain_image(frequency, self.wifi.tracking_gain_base as i8);
        image.seed = crate::channel::packed_seed(&tx_dc_pwdet.dco);
        image
    }

    /// The request a channel tuned.
    pub(crate) const fn apply_tuned(&mut self, request: ChannelRequest) {
        self.wifi.channel = request;
    }

    /// The saturation check's verdict: any saturated sample is a
    /// saturation. One check a registration, from `Clear`.
    pub fn apply_rx_saturation(&mut self, measured: PhyRxSaturation) {
        self.wifi.rx_saturation = measured.verdict();
    }

    pub fn begin_full_calibration(&mut self, config: PhyConfig) {
        self.wifi.tx = TxResults::UNMEASURED;
        self.wifi.tracking_gain_base = INITIAL_WIFI_TX_GAIN_BASE;
        self.config = config;
        self.clear_calibration_status();
    }

    /// The reference temperature RFPLL tracking compares against.
    pub const fn rfpll_reference_temperature(&self) -> i16 {
        self.rfpll_tracking_request(None).reference_temperature
    }

    /// The calibration results this state holds now.
    pub const fn calibration_snapshot(&self) -> PhyCalibrationSnapshot {
        PhyCalibrationSnapshot {
            common: PhyCommonCalibration {
                temperature: self.common.temperature,
                rfpll_reference_temperature: self.common.references.rfpll(),
                rxcal_reference_temperature: self.common.references.common(),
                txcal_reference_temperature: self.common.references.transmit(),
                power_reference_temperature: self.common.references.power(),
                sensor_index: self.common.sensor_index,
                rc_result: self.common.cold.parameter().rc().result(),
                filter_dcap: self.common.cold.parameter().filter_dcap().codes(),
                dcode: self.wifi.tx.dcode().codes,
                i2c_frequency_parameter: self.common.cold.parameter().parameter_18e(),
                xtal_duty: self.common.cold.xtal_duty(),
            },
            wifi: PhyWifiCalibration {
                rx_saturation: self.wifi.rx_saturation,
                tx_dco: self.wifi.tx.dc().rows(),
                tx_reference_codes: self.wifi.tx.power().reference_codes,
                tx_capacitance: self.wifi.tx.capacitance().capacitance,
                tx_power_curve: self.wifi.tx.power().power_curve,
                tx_power_corrections: self.wifi.tx.power().point_corrections,
                tx_power_adjustment: self.wifi.tx.power().power_adjustment,
                calibrated_attenuation: self.wifi.tx.power().final_attenuation,
                tx_iq_config: self.wifi.tx.iq().coefficient[0],
                tx_iq_coefficient: self.wifi.tx.iq().coefficient[1],
                rx_iq_coefficient: self.wifi.rx_iq_coefficient,
                external_dcode: self.wifi.tx.iq().external_dcode,
                calibration_temperature: self.wifi.tx.iq().temperature.temperature,
                calibration_channel: crate::channel::channel_number(self.wifi.channel.frequency),
                wifi_index_dc: self.wifi.rx_gain_tables.wifi_index_dc,
                wifi_fine_dc: self.wifi.rx_gain_tables.wifi_fine_dc,
                shared_index_dc: self.wifi.rx_gain_tables.shared_index_dc,
            },
        }
    }

    /// Commit the registration temperature step, as the pinned libphy
    /// `phy_get_temp_init` does: the sample becomes the TX-power reference
    /// (`phy_param[302]`) and the TX reference (`phy_param[72]`); the
    /// registration then restarts TX-power tracking from that reference
    /// (`phy_param[4]`). The vendor guards the two references with its
    /// TX-power status bit, which is clear here: the step is read before the
    /// TX chain (`calibration::registration`, its profile step).
    pub fn apply_register_temperature_outcome(&mut self, outcome: PhyTemperatureOutcome) {
        self.apply_temperature_outcome(outcome);
        self.common
            .references
            .commit_registration(outcome.temperature);
    }

    fn clear_calibration_status(&mut self) {
        self.common.cold = crate::calibration::cold::ColdResults::UNMEASURED;
        self.wifi.rx_saturation = crate::rx::saturation::RxSaturation::Clear;
        self.wifi.rx_gain_tables = PhyRxGainTables::CLEARED;
    }

    /// The parameters the cold calibration measured, which the wake's I2C
    /// and frequency-publication children take.
    pub const fn rf_init_parameter_snapshot(&self) -> PhyRfInitParameterSnapshot {
        self.common.cold.parameter()
    }

    /// Results put whole into the cold calibration's place, for the tests
    /// of their readers.
    #[cfg(test)]
    pub(crate) fn write_cold_results_for_tests(
        &mut self,
        results: crate::calibration::cold::ColdResults,
    ) {
        self.common.cold = results;
    }

    /// The cold calibration's place, lent to its end.
    pub(crate) const fn cold_results_mut(&mut self) -> &mut crate::calibration::cold::ColdResults {
        &mut self.common.cold
    }
}

impl Default for PhyState {
    fn default() -> Self {
        Self::new(PhyConfig::production())
    }
}

#[cfg(test)]
mod tests;
