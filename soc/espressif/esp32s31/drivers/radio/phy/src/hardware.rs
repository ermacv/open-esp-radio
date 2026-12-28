//! PHY-owned action lowering onto narrow ESP32-S31 HAL capabilities.
//!
//! Hardware-independent PHY state machines decide when an action occurs.
//! This module owns PHY-specific value transforms and composes the finite HAL
//! operations that realize each action. It does not own PAC capabilities,
//! register identities, polling policy, or runtime/protocol state.

use oer_soc_espressif_esp32s31_hal::system::owner::{CalibrationAccess, SharedPhyAccess};

/// Complete rev0 ROM `phy_bb_agc_reg_update`, size `0xa6`.
pub(crate) fn configure_phy_bb_agc_register_update(registers: &mut impl CalibrationAccess) {
    oer_soc_espressif_esp32s31_hal::radio::phy::agc::update_baseband_registers(registers);
}

/// Complete rev0 ROM `phy_enable_agc`, size `0x28`.
pub(crate) fn enable_phy_agc(registers: &mut impl SharedPhyAccess) {
    oer_soc_espressif_esp32s31_hal::radio::phy::agc::enable(registers);
}

/// Complete rev0 ROM `phy_reg_init` at `0x2f82_3ef8`, size `0x52`, with
/// every direct and tail child reproduced by source-owned safe HAL leaves.
pub(crate) fn configure_phy_registers(
    registers: &mut impl CalibrationAccess,
    parameters: crate::calibration::baseband::PhyRegisterInitParameters,
) {
    oer_soc_espressif_esp32s31_hal::radio::phy::baseband::enable_iq_correction(registers);
    oer_soc_espressif_esp32s31_hal::radio::phy::agc::initialize_registers(
        registers,
        parameters.wifi.get(),
        parameters.shared.get(),
    );
    oer_soc_espressif_esp32s31_hal::radio::phy::agc::set_saturation_gain(registers, 0x0008_1825);
    oer_soc_espressif_esp32s31_hal::radio::phy::baseband::initialize_baseband(registers);
    oer_soc_espressif_esp32s31_hal::radio::phy::baseband::configure_watchdog(registers);
    oer_soc_espressif_esp32s31_hal::radio::phy::baseband::configure_tx_pa_on(registers);
    // Complete rev0 ROM `phy_rx_11b_opt` (size `0xc4`), its enabling branch.
    oer_soc_espressif_esp32s31_hal::radio::phy::agc::enable_rx_11b_optimization(registers);
    oer_soc_espressif_esp32s31_hal::radio::phy::power_detector::configure_background(registers);
    oer_soc_espressif_esp32s31_hal::radio::phy::baseband::configure_noise_floor_auto(registers);
    oer_soc_espressif_esp32s31_hal::radio::phy::agc::configure_antenna(registers);
    oer_soc_espressif_esp32s31_hal::radio::phy::frequency::configure_bt_filter(registers);
    oer_soc_espressif_esp32s31_hal::radio::phy::frequency::enable_mac_baseband(registers);
}

/// Complete pinned `libphy.a[phy_rx_gain.o]::phy_rx_table_init`, size `0x7c`.
///
/// The unique [`crate::state::PhyState`] owner must call
/// `prepare_rx_table_init` before executing this action. That explicit local
/// step performs the reference's `*(u16 *)(phy_param + 0x120) = 0x4f4f`
/// mutation. This leaf
/// then publishes exactly 79 gain entries and runs the already complete
/// register-init, AGC-update and AGC-enable suffix.
pub(crate) fn configure_phy_rx_table(
    registers: &mut impl CalibrationAccess,
    parameters: crate::calibration::baseband::PhyRxTableInitParameters,
) {
    for index in crate::calibration::baseband::PhyRxTableEntry::every() {
        let entry = crate::calibration::baseband::phy_rx_table_gain_entry(index);
        oer_soc_espressif_esp32s31_hal::radio::phy::memory::program_gain_memory_entry(
            registers, entry,
        );
    }
    configure_phy_registers(
        registers,
        crate::calibration::baseband::PhyRegisterInitParameters {
            wifi: parameters.wifi,
            shared: crate::calibration::baseband::TableLimit::ENTRIES,
        },
    );
    configure_phy_bb_agc_register_update(registers);
    enable_phy_agc(registers);
}

/// Apply the complete direct-register prefix/suffix of ROM
/// `phy_set_rx_gain_cal_dc`.
pub(crate) fn configure_phy_rx_gain_dc_registers(
    registers: &mut impl SharedPhyAccess,
    calibration: oer_soc_espressif_esp32s31_hal::types::PhyRxGainDcCalibration,
) {
    if calibration == oer_soc_espressif_esp32s31_hal::types::PhyRxGainDcCalibration::Enabled {
        registers.enable_phy_calibration_clock();
    }
    registers.set_rx_gain_dc_calibration(calibration);
}

/// Program the complete crystal-duty calibration tone without `g_phyFuns`.
///
/// Primary reference: pinned
/// `libphy.a[phy_reg.o]::phy_start_tx_tone_step_new`, size `0xf4`, together
/// with its `g_phyFuns + 0x30` target
/// `phy_txgain_comp_pacfg_new`, size `0x5c`.
///
/// The calibration caller supplies only the three nonzero-capable arguments;
/// the second path is zero in both evidenced calls. The start reproduces
/// `(1, 0x80, 0, 0, 0, 0)`, the stop ([`stop_phy_calibration_tone`])
/// `(0, 0x80, 0x28, 0, 0, 0)`. Every fresh volatile read and intermediate
/// write is retained because the registers are hardware state. There is no
/// callback, loop, wait, allocation, or software-global access.
pub(crate) fn start_phy_calibration_tone(
    registers: &mut impl SharedPhyAccess,
    selector: ToneSelector,
    attenuation: crate::tx::calibration::ToneAttenuation,
) {
    registers.start_calibration_tone(selector.word(), attenuation.byte());
}

/// The calibration tone's stop: the disabled path of the same leaf
/// ([`start_phy_calibration_tone`]).
pub(crate) fn stop_phy_calibration_tone(
    registers: &mut impl SharedPhyAccess,
    selector: ToneSelector,
    attenuation: crate::tx::calibration::ToneAttenuation,
) {
    registers.stop_calibration_tone(selector.word(), attenuation.byte());
}

/// The tone the TX tone generator makes, as the vendor's
/// `phy_start_tx_tone_step` selects it by its second argument, a word the
/// tone's paths split into two fields; each variant names the procedures
/// the vendor gives it to.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ToneSelector {
    /// 0x80: the RX and TX IQ calibrations, the TX power's Wi-Fi mode, the
    /// attenuation and capacitance searches, the crystal duty and the TX DC
    /// power detector's stop. SOURCE: libphy `phy_rxiq_cal_init`,
    /// `phy_txiq_cal_init`, `phy_tx_pwctrl_init_cal_new`,
    /// `phy_xtal_duty_cal`, `phy_txdc_pwdet_cal`.
    Calibration,
    /// 0x20: the TX power's Bluetooth mode. SOURCE: `phy_param[3]`,
    /// BLOB_LIBPHY_PHY_PARAM_INITIAL_20261223, read by
    /// `phy_tx_pwctrl_init_cal_new`'s Bluetooth branch.
    Bluetooth,
    /// 0x200: the TX DC power detector's tone. SOURCE: libphy
    /// `phy_txdc_pwdet_cal`.
    TxDcPowerDetector,
    /// 600: the TX DC calibration's tone. SOURCE: ROM_REV0_PHY_TXDC_CAL
    /// (+0x1b2 tail-calls `phy_start_tx_tone_step(0, 600, …)`).
    TxDc,
}

impl ToneSelector {
    /// The word the HAL's tone operations take.
    pub(crate) const fn word(self) -> u16 {
        match self {
            Self::Calibration => 0x80,
            Self::Bluetooth => 0x20,
            Self::TxDcPowerDetector => 0x200,
            Self::TxDc => 600,
        }
    }
}

/// Program the enabled path of rev0 ROM `phy_start_tx_tone_step`.
///
/// Unlike the archive's `_new` replacement below, the ROM leaf first disables
/// the DAC scale and TX-gain compensation, and leaves both disabled while the
/// power-control loop measures the tone.
pub(crate) fn configure_phy_power_control_tone(
    registers: &mut impl SharedPhyAccess,
    selector: ToneSelector,
    attenuation: crate::tx::calibration::ToneAttenuation,
) {
    registers.configure_power_control_tone(selector.word(), attenuation.byte());
}

/// The ROM power-control tone's stop before its 5 µs wait: selectors and
/// paths, the first path disarmed.
pub(crate) fn disarm_phy_power_control_tone(
    registers: &mut impl SharedPhyAccess,
    selector: ToneSelector,
    attenuation: crate::tx::calibration::ToneAttenuation,
) {
    registers.disarm_power_control_tone(selector.word(), attenuation.byte());
}

/// The ROM power-control tone's stop after its 5 µs wait: the stop
/// control, the TX gain compensation and the DAC scale.
pub(crate) fn release_phy_power_control_tone(registers: &mut impl SharedPhyAccess) {
    registers.release_power_control_tone();
}

/// Publish a transmit IQ correction: its gain, then its phase.
pub(crate) fn configure_phy_tx_iq_correction(
    registers: &mut impl SharedPhyAccess,
    correction: crate::calibration::iq::IqCorrection,
) {
    registers.set_tx_iq_gain_coefficient(correction.gain());
    registers.set_tx_iq_phase_coefficient(correction.phase());
}

/// Publish a receive IQ correction: its gain, then its phase.
pub(crate) fn configure_phy_rx_iq_correction(
    registers: &mut impl SharedPhyAccess,
    correction: crate::calibration::iq::IqCorrection,
) {
    registers.set_rx_iq_gain_coefficient(correction.gain());
    registers.set_rx_iq_phase_coefficient(correction.phase());
}

/// Select the finite correction path at entry to ROM `phy_rfcal_rxiq`.
pub(crate) fn configure_phy_rxiq_calibration_mode(registers: &mut impl SharedPhyAccess) {
    registers.configure_rx_iq_calibration_mode();
}

/// Apply the finite MMIO suffix of rev0 ROM `phy_adc_rate_set`.
///
/// The complete parent action performs its masked PHY-I2C transaction first.
/// This leaf preserves the following two fresh-read writes to the generated
/// PAC `ADC_RATE_AND_FRONT_END_CONTROL` identity.
pub(crate) fn configure_phy_adc_rate(
    registers: &mut impl SharedPhyAccess,
    rate: oer_soc_espressif_esp32s31_hal::radio::phy::i2c::PhyAdcRate,
) {
    registers.configure_adc_rate(rate);
}

/// Apply complete rev0 ROM `phy_fe_reg_init`.
///
/// The pinned body at `0x2f82_7740`, size `0xf6`, is a finite sequence of
/// seventeen MMIO writes. Calls below are deliberately unrolled and retain
/// repeated fresh-read writes to the same register. There is no wait, delay,
/// loop, callback, or mutable software-state access.
pub(crate) fn configure_phy_front_end_registers(registers: &mut impl SharedPhyAccess) {
    oer_soc_espressif_esp32s31_hal::radio::phy::baseband::initialize_front_end(registers);
}

/// The complete ROM `phy_fe_reg_update`: three fresh-read MMIO updates, then
/// `phy_dac_scale_set(1)`'s two. There is no loop, delay, callback, or mutable
/// software-state access.
///
/// SOURCE: ROM_REV0_PHY_FE_REG_UPDATE: in the vendor's firmware `phy_rf_init`
/// and `phy_wakeup_init` run the ROM's function; `libphy.a` has a shorter one
/// of that name, without the DAC scale, which no firmware of ESP-IDF links.
pub(crate) fn configure_phy_front_end_update(registers: &mut impl SharedPhyAccess) {
    oer_soc_espressif_esp32s31_hal::radio::phy::baseband::update_front_end(registers);
}

/// Arm one PWDET tone sample before its one-microsecond minimum settle.
pub(crate) fn arm_phy_power_detector_tone(registers: &mut impl SharedPhyAccess) {
    registers.set_power_detector_tone(oer_soc_espressif_esp32s31_hal::types::PhyTone::Armed);
}

/// Clear the temporary tone-arm bit selected by the vendor's `phy_param[0x1aa]`.
pub(crate) fn clear_phy_power_detector_tone_arm(registers: &mut impl SharedPhyAccess) {
    registers.set_power_detector_tone(oer_soc_espressif_esp32s31_hal::types::PhyTone::Disarmed);
}

/// Stop the calibration tone exactly as `phy_stop_tx_tone(1)`.
///
/// This includes the two fresh-read `phy_dac_scale_set(1)` field writes. It
/// is an unconditional cleanup leaf with no wait, branch, callback, or
/// software-global access.
pub(crate) fn stop_phy_power_detector_tone(registers: &mut impl SharedPhyAccess) {
    registers.stop_power_detector_tone();
}

/// Stop the calibration tone exactly as libphy `phy_stop_tx_tone_new`:
/// both paths off, the DAC scale and the TX gain compensation left as
/// they are.
pub(crate) fn stop_phy_calibration_tone_paths(registers: &mut impl SharedPhyAccess) {
    registers.stop_calibration_tone_paths();
}

/// Trigger one TX-DC comparator measurement using the three fresh-read writes
/// at rev0 ROM `phy_txdc_cal+0x9c..=0xbe`.
pub(crate) fn trigger_phy_tx_dc_measurement(registers: &mut impl SharedPhyAccess) {
    registers.trigger_tx_dc_measurement();
}

/// Read one TX-DC readiness sample. Repetition is the caller's poll.
pub(crate) fn read_phy_tx_dc_ready_status(registers: &mut impl SharedPhyAccess) -> bool {
    registers.tx_dc_measurement_is_ready()
}

/// Preserve the two independent post-ready comparator reads from the ROM.
pub(crate) fn read_phy_tx_dc_comparator_status(registers: &mut impl SharedPhyAccess) -> [bool; 2] {
    registers.sample_tx_dc_comparators()
}

/// Clear the TX-DC measurement controls as two fresh-read writes.
pub(crate) fn clear_phy_tx_dc_measurement(registers: &mut impl SharedPhyAccess) {
    registers.clear_tx_dc_measurement();
}

/// Encode and publish a finite PHY transmit-gain table.
///
/// Reference: pinned
/// `libphy.a[phy_tx_gain.o]::phy_set_tx_gain_mem_new`, size `0x130`, plus the
/// complete rev0 ROM leaves `phy_txbbgain_to_index` at `0x2f826ac8` and
/// `phy_write_gain_mem` at `0x2f8274f0`.
///
/// The vendor body accepts 16 Bluetooth or 32 Wi-Fi entries. It packs the gains into words and
/// takes each entry's seed out of one array of halfwords, by the entry's baseband gain; here an
/// entry names its row.
///
/// The Wi-Fi bank's entries begin at the table memory's base.
pub(crate) fn publish_phy_tx_gain_memory(
    registers: &mut impl SharedPhyAccess,
    image: &crate::channel::WifiTxGainImage,
) {
    publish_tx_gains(registers, image, GainBank::Wifi);
}

/// A bank of the transmit gain memory.
#[derive(Clone, Copy)]
enum GainBank {
    /// From the table memory's base.
    Wifi,
    /// Behind Wi-Fi's thirty-two.
    Bluetooth,
}

impl GainBank {
    /// Its first entry behind the base.
    const fn first(self) -> u8 {
        match self {
            Self::Wifi => 0,
            Self::Bluetooth => 32,
        }
    }
}

/// The entries of `image`, in `bank`.
fn publish_tx_gains<const N: usize>(
    registers: &mut impl SharedPhyAccess,
    image: &crate::tx::gain::Image<N>,
    bank: GainBank,
) {
    use oer_soc_espressif_esp32s31_hal::radio::phy::memory;
    let first = memory::read_table_memory_base_index(registers).after(bank.first());
    for (entry, gain) in (0_u8..).zip(&image.gains) {
        memory::program_gain_memory_entry(
            registers,
            tx_gain_memory_entry(
                first.after(entry),
                *gain,
                gain.baseband.row(&image.seed),
                image.config,
            ),
        );
    }
}

/// The memory's entry `index` of a generated gain, its seed and the table's configuration.
pub(crate) const fn tx_gain_memory_entry(
    index: oer_soc_espressif_esp32s31_hal::radio::phy::memory::TableMemoryIndex,
    gain: crate::tx::gain::Gain,
    seed: crate::tx::dc_offset::TransmitDcPoints,
    config: crate::calibration::iq::IqCorrection,
) -> oer_soc_espressif_esp32s31_hal::types::PhyGainMemoryEntry {
    oer_soc_espressif_esp32s31_hal::types::PhyGainMemoryEntry::transmit(
        index,
        gain.radio,
        gain.baseband.word(),
        gain.digital,
        seed.codes(),
        config.word(),
    )
}

/// Publish the 16-entry Bluetooth bank produced by
/// `phy_bt_get_tx_tab_new`. The common hardware encoding is identical to the
/// Wi-Fi bank, while the table length, bank and typed input image remain
/// explicitly Bluetooth-owned.
pub(crate) fn publish_bluetooth_tx_gain_memory(
    registers: &mut impl SharedPhyAccess,
    image: &crate::tx::gain::Image<{ crate::calibration::bluetooth::BLUETOOTH_TX_GAINS }>,
) {
    publish_tx_gains(registers, image, GainBank::Bluetooth);
}

#[cfg(test)]
mod tests;
