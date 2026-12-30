//! PHY-owned action lowering onto narrow ESP32-S31 HAL capabilities.
//!
//! Hardware-independent PHY state machines decide when an action occurs.
//! This module owns PHY-specific value transforms and composes the finite HAL
//! operations that realize each action. It does not own PAC capabilities,
//! register identities, polling policy, or runtime/protocol state.

use oer_ip_espressif_fe_block::{
    front_end::AdcRate,
    pbus_memory::TableMemoryIndex,
    registers::{
        rx_gain_dc_control::Bits5_6Opaque as RxGainDcCalibration,
        tone_path_0_control::ToneEnableOrArm as ToneArm,
    },
    tones::Selector,
    transmit_dc_offset::TxDcComparators,
};
use oer_portable_values_bounded::{Index, bits::U32};
use oer_soc_espressif_esp32s31_hal::radio::owner::{
    CalibrationAccess, SharedPhyAccess, WifiBusAccess,
};
use oer_soc_espressif_esp32s31_ip_modem_syscon_block::{AgcUpdate, BssCbw40Digital};

/// Complete rev0 ROM `phy_bb_agc_reg_update` at `0x2f82_860e`, size `0xa6`: the baseband's fourteen
/// updates, then the modem's.
///
/// SOURCE: ROM_REV0_PHY_AGC.
pub(crate) fn configure_phy_bb_agc_register_update(registers: &mut impl CalibrationAccess) {
    use oer_soc_espressif_esp32s31_hal::radio::phy::{baseband_receiver_agc, modem_baseband};
    let (mut receiver, mut agc) = baseband_receiver_agc(registers);
    receiver.update(&mut agc);
    modem_baseband(registers).set_agc_update(AgcUpdate::RegisterUpdatesEnabled);
}

/// Complete rev0 ROM `phy_enable_agc`, size `0x28`.
pub(crate) fn enable_phy_agc(registers: &mut impl SharedPhyAccess) {
    oer_soc_espressif_esp32s31_hal::radio::phy::baseband_agc(registers).enable();
}

/// Complete `phy_agc_reg_init`, its ten updates: the baseband's limits, the front end's two
/// parameters, the baseband's forced gain.
///
/// SOURCE: ROM_REV0_PHY_AGC.
pub(crate) fn initialize_phy_agc(
    registers: &mut impl SharedPhyAccess,
    parameters: crate::calibration::baseband::PhyRegisterInitParameters,
) {
    use oer_soc_espressif_esp32s31_hal::radio::phy::front_end_agc;
    let wifi = parameters.wifi.widen();
    oer_soc_espressif_esp32s31_hal::radio::phy::baseband_agc(registers).initialize_limits(wifi);
    front_end_agc(registers).set_gain_parameters(wifi, parameters.shared.widen());
    oer_soc_espressif_esp32s31_hal::radio::phy::baseband_agc(registers).initialize_forced_gain();
}

/// Complete rev0 ROM `phy_tx_paon_set` at `0x2f82_764c`, size `0x78`: its six edges, the
/// baseband's and the front end's by turns.
///
/// SOURCE: ROM_REV0_PHY_REGISTER_INITIALIZATION.
pub(crate) fn configure_phy_tx_pa_on(registers: &mut impl SharedPhyAccess) {
    use oer_soc_espressif_esp32s31_hal::radio::phy::front_end_baseband;
    oer_soc_espressif_esp32s31_hal::radio::phy::baseband_configuration(registers)
        .configure_tx_pa_on_control();
    front_end_baseband(registers).configure_tx_pa_on();
    oer_soc_espressif_esp32s31_hal::radio::phy::baseband_configuration(registers)
        .configure_tx_pa_on_table();
    front_end_baseband(registers).configure_tx_pa_on_delays();
}

/// Complete rev0 ROM `phy_i2c_txrate_init` at `0x2f82_86d0`, size `0x38`: the MAC's two rate
/// fields, then the front end's gain compensation, complete pinned `phy_txgain_comp_pacfg_new(1)`.
pub(crate) fn configure_phy_i2c_tx_rate(registers: &mut impl WifiBusAccess) {
    use oer_soc_espressif_esp32s31_hal::radio::phy::front_end_baseband;
    oer_soc_espressif_esp32s31_hal::radio::phy::mac_i2c_tx_rate(registers).configure();
    front_end_baseband(registers).restore_tx_gain_compensation();
}

/// Complete rev0 ROM `phy_bb_bss_cbw40`: the MAC's channel offset, then [`select_phy_bandwidth`].
///
/// SOURCE: ROM_REV0_PHY_FREQUENCY_CHANNEL.
pub(crate) fn configure_phy_bss_bandwidth(
    registers: &mut impl WifiBusAccess,
    width: oer_soc_espressif_esp32s31_hal::radio::phy::PhyChannelWidth,
) {
    use oer_ip_espressif_fe_block::frequency::FilterBandwidth;
    use oer_soc_espressif_esp32s31_hal::radio::phy::{PhyChannelWidth, mac_channel_offset};
    mac_channel_offset(registers).set_primary(width.bss_primary_offset());
    match width {
        PhyChannelWidth::Mhz20 => {
            select_phy_bandwidth(registers, BssCbw40Digital::Disabled, FilterBandwidth::Mhz20);
        }
        PhyChannelWidth::Mhz40SecondaryAbove | PhyChannelWidth::Mhz40SecondaryBelow => {
            select_phy_bandwidth(registers, BssCbw40Digital::Enabled, FilterBandwidth::Mhz40);
        }
    }
}

/// The modem's 40 MHz state, then the front end's filters.
fn select_phy_bandwidth(
    registers: &mut impl SharedPhyAccess,
    modem: BssCbw40Digital,
    filters: oer_ip_espressif_fe_block::frequency::FilterBandwidth,
) {
    use oer_soc_espressif_esp32s31_hal::radio::phy::{front_end_frequency, modem_baseband};
    modem_baseband(registers).set_40mhz(modem);
    front_end_frequency(registers).configure_bss_filter(filters);
}

/// The width of the last channel taken back: 20 MHz, as a chip behind its reset has it. The MAC's
/// word is left to its owner: its clock is off here, and its reset comes with its next start.
///
/// The vendor writes nothing behind its close of RF, and has no other end. The width stood up to the tuning at the next
/// registration's end, and no result of the calibration under it was other
/// (SOURCE: HW_S31_CALIBRATION_BEHIND_40_MHZ_20261229).
pub(crate) fn end_phy_bandwidth(registers: &mut impl SharedPhyAccess) {
    use oer_ip_espressif_fe_block::frequency::FilterBandwidth;
    select_phy_bandwidth(registers, BssCbw40Digital::Disabled, FilterBandwidth::Mhz20);
}

/// Complete rev0 ROM `phy_bb_cbw_chan_cfg`: the channel's place in the MAC, then the baseband's three
/// fields.
///
/// SOURCE: ROM_REV0_PHY_FREQUENCY_CHANNEL.
pub(crate) fn configure_phy_channel_bandwidth(
    registers: &mut impl WifiBusAccess,
    width: oer_soc_espressif_esp32s31_hal::radio::phy::PhyChannelWidth,
) {
    use oer_soc_espressif_esp32s31_hal::radio::phy::{baseband_channel, mac_channel_offset};
    mac_channel_offset(registers).set_primary(width.primary_offset());
    baseband_channel(registers).configure_width(width);
}

/// Complete rev0 ROM `phy_i2c_master_mem_txcap`: TXRF's register 2 with the read-back `value` of the
/// transmit capacitance in the command memory's slot one.
///
/// SOURCE: ROM_REV0_PHY_I2C.
pub(crate) fn publish_phy_tx_cap(
    registers: &mut impl SharedPhyAccess,
    read_back: crate::analog::i2c::TxCapacitorByte,
) {
    use oer_soc_espressif_esp32s31_hal::analog_i2c;
    oer_soc_espressif_esp32s31_hal::radio::phy::analog_bus(registers).write_command_slot(
        oer_portable_values_bounded::Index::constant::<1>(),
        analog_i2c::txrf::tx_stage_capacitors::ADDRESS,
        read_back.get(),
    );
}

/// Complete rev0 ROM `phy_bb_reg_init` at `0x2f82_79c6`, size `0x140`: the baseband's configuration,
/// with its receiver's frequency and the modem's update of the gain control in their places.
///
/// SOURCE: ROM_REV0_PHY_REGISTER_INITIALIZATION.
pub(crate) fn initialize_phy_baseband(registers: &mut impl SharedPhyAccess) {
    use oer_soc_espressif_esp32s31_hal::radio::phy::{
        baseband_channel, baseband_configuration, modem_baseband,
    };
    baseband_configuration(registers).initialize_baseband_prefix();
    baseband_channel(registers).initialize_receiver_frequency();
    baseband_configuration(registers).initialize_baseband_middle();
    modem_baseband(registers).set_agc_update(AgcUpdate::Initialization);
    baseband_configuration(registers).initialize_baseband_tail();
}

/// Complete rev0 ROM `phy_rx_11b_opt`, size `0xc4`, its enabling branch.
///
/// SOURCE: ROM_REV0_PHY_AGC.
pub(crate) fn configure_phy_11b_optimization(registers: &mut impl CalibrationAccess) {
    let (mut receiver, mut agc) =
        oer_soc_espressif_esp32s31_hal::radio::phy::baseband_receiver_agc(registers);
    receiver.enable_11b_optimization(&mut agc);
}

/// The first three operations of complete rev0 ROM `phy_open_fe_bb_clk`: the front end's two clock
/// gates, then the baseband's. The fourth is the power unit's, which the caller makes.
///
/// SOURCE: ROM_REV0_PHY_OPEN_FE_BB_CLK.
pub(crate) fn open_phy_front_end_clocks(registers: &mut impl SharedPhyAccess) {
    use oer_soc_espressif_esp32s31_hal::radio::phy::front_end_clocks;
    front_end_clocks(registers).open();
    oer_soc_espressif_esp32s31_hal::radio::phy::baseband_clock(registers).open();
}

/// Complete pinned `libphy.a[phy_init.o]::phy_close_fe_bb_clk`: the front end's two clock gates,
/// then the baseband's.
///
/// SOURCE: BLOB_LIBPHY_PHY_CLOSE_FE_BB_CLK.
pub(crate) fn close_phy_front_end_clocks(registers: &mut impl SharedPhyAccess) {
    use oer_soc_espressif_esp32s31_hal::radio::phy::front_end_clocks;
    front_end_clocks(registers).close();
    oer_soc_espressif_esp32s31_hal::radio::phy::baseband_clock(registers).close();
}

/// Complete rev0 ROM `phy_pwdet_reg_init` at `0x2f82_634a`, size `0x5c`: the front end's five
/// writes, then the circuit's mode in the low-power system.
pub(crate) fn initialize_phy_power_detector(registers: &mut impl SharedPhyAccess) {
    use oer_soc_espressif_esp32s31_hal::radio::phy::{front_end_baseband, power_detector};
    front_end_baseband(registers).initialize_power_detector_registers();
    power_detector::select_initialization_mode(registers);
}

/// The power detector's path on, without its background control: complete rev0 ROM `phy_en_pwdet`
/// at `0x2f82_63da`, size `0x26`, and its complete `phy_pwdet_sar2_init` callee at `0x2f82_63a6`,
/// size `0x34`: the front end's six writes, then the circuit's mode.
pub(crate) fn configure_phy_power_detector_enabled(registers: &mut impl SharedPhyAccess) {
    use oer_soc_espressif_esp32s31_hal::radio::phy::{front_end_baseband, power_detector};
    front_end_baseband(registers).configure_power_detector_enabled();
    power_detector::select_initialization_mode(registers);
}

/// The power detector's path and its background control: [`configure_phy_power_detector_enabled`],
/// then bit 16 of `POWER_DETECTOR_CONTROL`.
///
/// SOURCE: ROM_REV0_PHY_POWER_DETECTOR.
pub(crate) fn configure_phy_power_detector_background(registers: &mut impl SharedPhyAccess) {
    configure_phy_power_detector_enabled(registers);
    oer_soc_espressif_esp32s31_hal::radio::phy::front_end_baseband(registers)
        .enable_power_detector_background_control();
}

/// Leave the receive IQ root's correction mode: the complete pinned parent's suffix, the front
/// end's three mode writes, then PBUS's status bit.
///
/// SOURCE: BLOB_LIBPHY_PHY_RXIQ_CAL_INIT.
pub(crate) fn end_phy_rxiq_root_correction(registers: &mut impl SharedPhyAccess) {
    use oer_soc_espressif_esp32s31_hal::radio::phy::{front_end_baseband, pbus};
    front_end_baseband(registers).end_rxiq_root_correction();
    pbus(registers).clear_rxiq_root_status_second();
}

/// Complete rev0 ROM `phy_reg_init` at `0x2f82_3ef8`, size `0x52`, with
/// every direct and tail child reproduced by source-owned safe HAL leaves.
pub(crate) fn configure_phy_registers(
    registers: &mut impl CalibrationAccess,
    parameters: crate::calibration::baseband::PhyRegisterInitParameters,
) {
    oer_soc_espressif_esp32s31_hal::radio::phy::front_end_baseband(registers)
        .enable_iq_corrections();
    initialize_phy_agc(registers, parameters);
    oer_soc_espressif_esp32s31_hal::radio::phy::baseband_agc(registers)
        .initialize_saturation_gain();
    initialize_phy_baseband(registers);
    oer_soc_espressif_esp32s31_hal::radio::phy::baseband_configuration(registers)
        .configure_watchdog();
    configure_phy_tx_pa_on(registers);
    configure_phy_11b_optimization(registers);
    configure_phy_power_detector_background(registers);
    oer_soc_espressif_esp32s31_hal::radio::phy::baseband_configuration(registers)
        .configure_noise_floor_auto();
    oer_soc_espressif_esp32s31_hal::radio::phy::baseband_agc(registers).configure_antenna();
    oer_soc_espressif_esp32s31_hal::radio::phy::front_end_frequency(registers)
        .configure_bt_filter();
    oer_soc_espressif_esp32s31_hal::radio::phy::modem_baseband(registers).enable_mac_side();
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
        oer_soc_espressif_esp32s31_hal::radio::phy::pbus_memory(registers).write_gain_entry(entry);
    }
    configure_phy_registers(
        registers,
        crate::calibration::baseband::PhyRegisterInitParameters {
            wifi: parameters.wifi,
            shared: crate::calibration::baseband::TABLE_ENTRIES,
        },
    );
    configure_phy_bb_agc_register_update(registers);
    enable_phy_agc(registers);
}

/// Apply the complete direct-register prefix/suffix of ROM
/// `phy_set_rx_gain_cal_dc`.
pub(crate) fn configure_phy_rx_gain_dc_registers(
    registers: &mut impl SharedPhyAccess,
    calibration: RxGainDcCalibration,
) {
    if calibration == RxGainDcCalibration::Enabled {
        oer_soc_espressif_esp32s31_hal::radio::phy::front_end_clocks(registers)
            .enable_calibration_clock();
    }
    oer_soc_espressif_esp32s31_hal::radio::phy::front_end_baseband(registers)
        .set_rx_gain_dc_calibration(calibration);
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
    oer_soc_espressif_esp32s31_hal::radio::phy::front_end_baseband(registers)
        .start_calibration_tone(selector.code(), attenuation.tone());
}

/// The calibration tone's stop: the disabled path of the same leaf
/// ([`start_phy_calibration_tone`]).
pub(crate) fn stop_phy_calibration_tone(
    registers: &mut impl SharedPhyAccess,
    selector: ToneSelector,
    attenuation: crate::tx::calibration::ToneAttenuation,
) {
    oer_soc_espressif_esp32s31_hal::radio::phy::front_end_baseband(registers)
        .stop_calibration_tone(selector.code(), attenuation.tone());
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
    /// The selector that the front end's tones take.
    pub(crate) const fn code(self) -> Selector {
        Selector::new(match self {
            Self::Calibration => U32::constant::<0x80>(),
            Self::Bluetooth => U32::constant::<0x20>(),
            Self::TxDcPowerDetector => U32::constant::<0x200>(),
            Self::TxDc => U32::constant::<600>(),
        })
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
    oer_soc_espressif_esp32s31_hal::radio::phy::front_end_baseband(registers)
        .configure_power_control_tone(selector.code(), attenuation.tone());
}

/// The ROM power-control tone's stop before its 5 µs wait: selectors and
/// paths, the first path disarmed.
pub(crate) fn disarm_phy_power_control_tone(
    registers: &mut impl SharedPhyAccess,
    selector: ToneSelector,
    attenuation: crate::tx::calibration::ToneAttenuation,
) {
    oer_soc_espressif_esp32s31_hal::radio::phy::front_end_baseband(registers)
        .disarm_power_control_tone(selector.code(), attenuation.tone());
}

/// The ROM power-control tone's stop after its 5 µs wait: the stop
/// control, the TX gain compensation and the DAC scale.
pub(crate) fn release_phy_power_control_tone(registers: &mut impl SharedPhyAccess) {
    oer_soc_espressif_esp32s31_hal::radio::phy::front_end_baseband(registers)
        .release_power_control_tone();
}

/// Select the finite correction path at entry to ROM `phy_rfcal_rxiq`.
pub(crate) fn configure_phy_rxiq_calibration_mode(registers: &mut impl SharedPhyAccess) {
    oer_soc_espressif_esp32s31_hal::radio::phy::front_end_baseband(registers)
        .configure_rx_iq_calibration_mode();
}

/// Apply the finite MMIO suffix of rev0 ROM `phy_adc_rate_set`.
///
/// The complete parent action performs its masked PHY-I2C transaction first.
/// This leaf preserves the following two fresh-read writes to the generated
/// PAC `ADC_RATE_AND_FRONT_END_CONTROL` identity.
pub(crate) fn configure_phy_adc_rate(registers: &mut impl SharedPhyAccess, rate: AdcRate) {
    oer_soc_espressif_esp32s31_hal::radio::phy::front_end_baseband(registers)
        .configure_adc_rate(rate);
}

/// Apply complete rev0 ROM `phy_fe_reg_init`.
///
/// The pinned body at `0x2f82_7740`, size `0xf6`, is a finite sequence of
/// seventeen MMIO writes. Calls below are deliberately unrolled and retain
/// repeated fresh-read writes to the same register. There is no wait, delay,
/// loop, callback, or mutable software-state access.
pub(crate) fn configure_phy_front_end_registers(registers: &mut impl SharedPhyAccess) {
    use oer_soc_espressif_esp32s31_hal::radio::phy::{front_end_baseband, front_end_clocks, pbus};
    /// SOURCE: ROM_REV0_PHY_FE_REG_INIT.
    const TABLE_MEMORY_BASE_INDEX: TableMemoryIndex = TableMemoryIndex::new(0xa0);
    pbus(registers).initialize_front_end();
    front_end_baseband(registers).initialize_front_end_prefix();
    front_end_clocks(registers).set_table_base_index(TABLE_MEMORY_BASE_INDEX);
    front_end_baseband(registers).initialize_front_end_suffix();
}

/// The complete ROM `phy_fe_reg_update`: three fresh-read MMIO updates, then
/// `phy_dac_scale_set(1)`'s two. There is no loop, delay, callback, or mutable
/// software-state access.
///
/// SOURCE: ROM_REV0_PHY_FE_REG_UPDATE: in the vendor's firmware `phy_rf_init`
/// and `phy_wakeup_init` run the ROM's function; `libphy.a` has a shorter one
/// of that name, without the DAC scale, which no firmware of ESP-IDF links.
pub(crate) fn configure_phy_front_end_update(registers: &mut impl SharedPhyAccess) {
    oer_soc_espressif_esp32s31_hal::radio::phy::front_end_baseband(registers).update_front_end();
}

/// Arm one PWDET tone sample before its one-microsecond minimum settle.
pub(crate) fn arm_phy_power_detector_tone(registers: &mut impl SharedPhyAccess) {
    oer_soc_espressif_esp32s31_hal::radio::phy::front_end_baseband(registers)
        .set_power_detector_tone(ToneArm::Armed);
}

/// Clear the temporary tone-arm bit selected by the vendor's `phy_param[0x1aa]`.
pub(crate) fn clear_phy_power_detector_tone_arm(registers: &mut impl SharedPhyAccess) {
    oer_soc_espressif_esp32s31_hal::radio::phy::front_end_baseband(registers)
        .set_power_detector_tone(ToneArm::Disarmed);
}

/// Stop the calibration tone exactly as `phy_stop_tx_tone(1)`.
///
/// This includes the two fresh-read `phy_dac_scale_set(1)` field writes. It
/// is an unconditional cleanup leaf with no wait, branch, callback, or
/// software-global access.
pub(crate) fn stop_phy_power_detector_tone(registers: &mut impl SharedPhyAccess) {
    oer_soc_espressif_esp32s31_hal::radio::phy::front_end_baseband(registers)
        .stop_power_detector_tone();
}

/// Stop the calibration tone exactly as libphy `phy_stop_tx_tone_new`:
/// both paths off, the DAC scale and the TX gain compensation left as
/// they are.
pub(crate) fn stop_phy_calibration_tone_paths(registers: &mut impl SharedPhyAccess) {
    oer_soc_espressif_esp32s31_hal::radio::phy::front_end_baseband(registers)
        .stop_calibration_tone_paths();
}

/// Trigger one TX-DC comparator measurement using the three fresh-read writes
/// at rev0 ROM `phy_txdc_cal+0x9c..=0xbe`.
pub(crate) fn trigger_phy_tx_dc_measurement(registers: &mut impl SharedPhyAccess) {
    oer_soc_espressif_esp32s31_hal::radio::phy::front_end_baseband(registers)
        .trigger_tx_dc_measurement();
}

/// Read one TX-DC readiness sample. Repetition is the caller's poll.
pub(crate) fn read_phy_tx_dc_ready_status(registers: &mut impl SharedPhyAccess) -> bool {
    oer_soc_espressif_esp32s31_hal::radio::phy::front_end_baseband(registers)
        .tx_dc_measurement_is_ready()
}

/// Preserve the two independent post-ready comparator reads from the ROM.
pub(crate) fn read_phy_tx_dc_comparator_status(
    registers: &mut impl SharedPhyAccess,
) -> TxDcComparators {
    oer_soc_espressif_esp32s31_hal::radio::phy::front_end_baseband(registers)
        .sample_tx_dc_comparators()
}

/// Clear the TX-DC measurement controls as two fresh-read writes.
pub(crate) fn clear_phy_tx_dc_measurement(registers: &mut impl SharedPhyAccess) {
    oer_soc_espressif_esp32s31_hal::radio::phy::front_end_baseband(registers)
        .clear_tx_dc_measurement();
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
    const fn first(self) -> Index<256> {
        match self {
            Self::Wifi => Index::constant::<0>(),
            Self::Bluetooth => Index::constant::<32>(),
        }
    }
}

/// The entries of `image`, in `bank`.
fn publish_tx_gains<const N: usize>(
    registers: &mut impl SharedPhyAccess,
    image: &crate::tx::gain::Image<N>,
    bank: GainBank,
) {
    let first = oer_soc_espressif_esp32s31_hal::radio::phy::front_end_clocks(registers)
        .table_base_index()
        .after(bank.first());
    for (entry, gain) in Index::<256>::every().zip(&image.gains) {
        oer_soc_espressif_esp32s31_hal::radio::phy::pbus_memory(registers).write_gain_entry(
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
    index: oer_ip_espressif_fe_block::pbus_memory::TableMemoryIndex,
    gain: crate::tx::gain::Gain,
    seed: crate::tx::dc_offset::TransmitDcPoints,
    config: oer_ip_espressif_fe_block::iq_correction::IqCorrection,
) -> oer_ip_espressif_fe_block::pbus_memory::PhyGainMemoryEntry {
    oer_ip_espressif_fe_block::pbus_memory::PhyGainMemoryEntry::transmit(
        index,
        oer_ip_espressif_fe_block::pbus_memory::TransmitGain {
            radio: gain.radio,
            baseband: gain.baseband.word(),
            digital: gain.digital,
        },
        seed.codes(),
        config,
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
