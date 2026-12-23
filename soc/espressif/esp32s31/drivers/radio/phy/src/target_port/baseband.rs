//! `phy_bb_init`'s Wi-Fi branch as one program: the calibration clock, the
//! baseband in its calibration mode and inside it the forced digital gain,
//! the TX chain, TX CFR, the Bluetooth step and PBUS memory under the gain,
//! then the receive chain, the AGC's enable and the channel, then the idle
//! mode, the I2C TX rate and the TX power tracking.
//!
//! Two scopes hold the baseband's levels, each taken down once on every
//! way out ([`crate::scope::within`]): the calibration mode (its
//! take-down the idle mode) and the forced digital gain inside it (its
//! take-down the gain's disable). The success trace is the vendor's, write
//! for write: the gain's scope ends after PBUS memory, the calibration
//! mode's after the channel. The AGC is a state inside the calibration
//! mode, not a level: the RX table's init and the step before the channel
//! enable it, the channel disables and enables it, the RF's close
//! disables it.
//!
//! DEPARTURE (same state, failure paths only; the owner's word of
//! 2026-12-07, tasks/622): after any failure the vendor's
//! `phy_bb_init` writes the gain's disable, the idle mode and the AGC's
//! enable (`FailureDisableForcedDigitalGain`, `FailureSetIdle`,
//! `FailureEnableAgc`, in that order). Ours takes down the scopes still
//! open, in the reverse of their set-up: the gain's disable while its
//! scope is open (not again once it ended), then the idle mode; no AGC
//! enable. The end state is the same one step later: a failed
//! registration drops the PHY's core, whose destructor
//! (`target_port/owner.rs`, `take_down_hardware`) runs every edge of the
//! RF's close, the AGC's disable among them (the last of
//! `PHY_RF_CLOSE_OPERATIONS`), then switches the PHY's own fields off; the
//! vendor's AGC enable would be undone by it. No stand run shows this
//! order: a calibration's fault cannot be made on the stand. The host's
//! tests on the device models hold it (`journal_tests::baseband`).

use core::convert::Infallible;

use oer_soc_espressif_esp32s31_hal::{
    system::owner::PhyInitializationAccess,
    types::{BasebandMode, PhyForcedDigitalGain, PhyTxPowerTracking},
};

use super::{PhyFault, PhyObserver, Timer};
use crate::{
    calibration::baseband::{REGISTER_INIT, RX_TABLE_INIT},
    channel::ChannelRequest,
    record::WaitSite,
    scope::{Level, within},
    state::PhyState,
};

/// The baseband in its calibration mode: set up by the calibration mode,
/// taken down by the idle mode.
struct CalibrationMode<'r, R> {
    registers: &'r mut R,
}

impl<R: PhyInitializationAccess> Level for CalibrationMode<'_, R> {
    type SetUpFault = Infallible;
    type TakeDownFault = Infallible;

    fn set_up(&mut self) -> Result<(), Self::SetUpFault> {
        oer_soc_espressif_esp32s31_hal::radio::phy::frequency::set_baseband_mode(
            self.registers,
            BasebandMode::Calibration,
        );
        Ok(())
    }

    fn take_down(&mut self) -> Result<(), Self::TakeDownFault> {
        oer_soc_espressif_esp32s31_hal::radio::phy::frequency::set_baseband_mode(
            self.registers,
            BasebandMode::Idle,
        );
        Ok(())
    }
}

/// The forced digital gain: enabled at its set-up, disabled at its
/// take-down, both at the vendor's -120.
struct ForcedGain<'r, R> {
    registers: &'r mut R,
}

impl<R: PhyInitializationAccess> Level for ForcedGain<'_, R> {
    type SetUpFault = Infallible;
    type TakeDownFault = Infallible;

    fn set_up(&mut self) -> Result<(), Self::SetUpFault> {
        oer_soc_espressif_esp32s31_hal::radio::phy::baseband::configure_forced_digital_gain(
            self.registers,
            PhyForcedDigitalGain::Enabled,
            -120,
            -120,
        );
        Ok(())
    }

    fn take_down(&mut self) -> Result<(), Self::TakeDownFault> {
        oer_soc_espressif_esp32s31_hal::radio::phy::baseband::configure_forced_digital_gain(
            self.registers,
            PhyForcedDigitalGain::Disabled,
            -120,
            -120,
        );
        Ok(())
    }
}

/// The program, whole, over `state`'s places; the channel the registration
/// tunes to is `request`. A fault keeps its site in the record.
pub(super) fn baseband<T, R, O>(
    timer: &T,
    registers: &mut R,
    observer: &mut O,
    state: &mut PhyState,
    request: ChannelRequest,
) -> Result<(), PhyFault>
where
    T: Timer + oer_portable_time_contracts_settle::SettleCounter + crate::wait::WaitTally,
    R: oer_soc_espressif_esp32s31_hal::system::owner::SensorAccess + PhyInitializationAccess,
    O: PhyObserver,
{
    registers.enable_phy_calibration_clock();
    let calibrated = within(
        CalibrationMode {
            registers: &mut *registers,
        },
        |mode: &mut CalibrationMode<'_, R>| {
            within(
                ForcedGain {
                    registers: &mut *mode.registers,
                },
                |gain: &mut ForcedGain<'_, R>| transmit::<_, _>(timer, gain.registers, state),
            )?;
            receive::<_, _>(timer, mode.registers, state)?;
            // REDUNDANT: the AGC's second enable (`phy_bb_init`'s, after the RX
            // table's init enabled it): its first write clears the disable bit
            // (`AGC_ANTENNA_CONTROL` bit 29), which is clear already: no disabler
            // runs between the two enables (`cargo blobray callers` over the
            // pinned ROM and libphy: `phy_xpd_rf`, `phy_xpd_rf_new`,
            // `phy_chip_set_chan`, `phy_chip_set_chan_offset`; tasks/622, "The
            // second AGC enable, checked"). A build without it (tasks/717, s31-a,
            // 2026-12-23, one cold run between eight of the build with it;
            // oer-notes research/717-marks-session-2026-12-23.md) left the same
            // words and received 3 000 frames at 54 Mb/s and -9 dBm as the others.
            // Not known: whether its forced-gain pulse (`AGC_SHARED_CONTROL` set,
            // then cleared) is needed after the RX gain, the register init and the
            // AGC's updates rewrote the AGC's registers: it leaves no word behind
            // it, and a strong signal does not show a lost sensitivity; so the
            // enable stays whole.
            crate::hardware::enable_phy_agc(mode.registers);
            channel::<_, _, _>(timer, mode.registers, observer, state, request)
        },
    );
    calibrated?;
    oer_soc_espressif_esp32s31_hal::radio::phy::baseband::configure_i2c_tx_rate(registers);
    oer_soc_espressif_esp32s31_hal::radio::phy::baseband::configure_tx_power_tracking(
        registers,
        PhyTxPowerTracking::Enabled,
    );
    Ok(())
}

/// Under the forced gain: the TX chain, TX CFR, the Bluetooth step and PBUS
/// memory.
pub(super) fn transmit<T, R>(
    timer: &T,
    registers: &mut R,
    state: &mut PhyState,
) -> Result<(), PhyFault>
where
    T: Timer + oer_portable_time_contracts_settle::SettleCounter + crate::wait::WaitTally,
    R: oer_soc_espressif_esp32s31_hal::system::owner::SensorAccess + PhyInitializationAccess,
{
    let (results, record) = state.tx_results_and_record();
    let done = super::calibration::tx_chain::<_>(timer, registers, results, record)?;
    state.apply_tx_chain_temperature();
    crate::calibration::baseband::tx_cfr(registers);
    // REDUNDANT: the Bluetooth TX gain step at a Wi-Fi registration: a
    // whole procedure (frequency, capacitance, TX DC, TX power, TX DC
    // through the power detector, the gain image) whose results nothing
    // reads after it. The vendor runs it in the PHY's common calibration,
    // whichever radio enabled the PHY (SOURCE:
    // HW_S31_BLUETOOTH_GAIN_STEP_20261129). A build without it (tasks/674,
    // stand session of 2026-12-13, oer-notes
    // research/674-report-2026-12-13.md, part B) registered done, and its
    // 157 words and 63 analog registers after the registration and after
    // a forced pass differed from the build with it only in words a pass
    // itself changes. A second build without it (tasks/694, s31-a,
    // 2026-12-18, one cold run against three of the build with it; oer-notes
    // research/694-session-2026-12-18.md) registered done, and its 109 words
    // and 63 analog registers at channel 13 lay within the three runs'
    // spread but for `RFPLL_CAPACITOR_LOW`: 0xe3, the vendor's in its two
    // runs, against 0xe2 in all three. The step cannot set that byte: it
    // runs after the frequency table is written (`rf_init`), and the
    // registration's last switch (channel 11) and the channel 13 switch
    // write the capacitor from the table; the table's entry for 2472 MHz
    // turns between 0xe2 and 0xe3 at one code of the two capacitors the
    // table's calibration measured. Not known: the gain memory, which has
    // no read port, and whether the build without the step measures those
    // capacitors one code apart or the one run fell there by itself. So
    // it stays.
    super::bluetooth::bluetooth_tx_gain_init::<_, _>(
        timer,
        registers,
        state,
        done,
        // Nested in the registration's force-TX/RX pair.
        crate::analog::pbus::ForceTxRxDepth::Outermost.nested(),
    )?;
    crate::analog::pbus::memory::pbus_memory(registers);
    Ok(())
}

/// After the forced gain, in the calibration mode: the second temperature,
/// RX IQ, the RX table, the saturation check around RX gain, the register
/// init and the AGC's updates.
pub(super) fn receive<T, R>(
    timer: &T,
    registers: &mut R,
    state: &mut PhyState,
) -> Result<(), PhyFault>
where
    T: Timer + oer_portable_time_contracts_settle::SettleCounter + crate::wait::WaitTally,
    R: oer_soc_espressif_esp32s31_hal::system::owner::SensorAccess + PhyInitializationAccess,
{
    let temperature = crate::analog::temperature::temperature(
        timer,
        registers,
        state.record_mut(),
        WaitSite::BasebandTemperatureSecond,
    )?;
    state.apply_temperature_outcome(temperature);
    let parameters = state.rx_iq_parameters();
    let coefficient =
        crate::rx::iq::rx_iq_init::<_, _>(timer, registers, &parameters, state.record_mut())?;
    state.apply_rx_iq_outcome(coefficient);
    crate::hardware::configure_phy_rx_table(registers, RX_TABLE_INIT);
    // SOURCE: libphy `phy_bb_init` +0xf6..+0x104: bit 26 of the saturation
    // control set before the check (Blobray `function-records`).
    oer_soc_espressif_esp32s31_hal::radio::phy::agc::set_saturation_bit_26(registers);
    // SOURCE: libphy `phy_bb_init` +0x10a, `phy_rfrx_sat_rst(0)` (Blobray
    // `call-arguments`, pin `esp32s31/libphy`): the ROM's branch for 0,
    // the disabling one, before the saturation check.
    oer_soc_espressif_esp32s31_hal::radio::phy::agc::disable_rf_rx_saturation(registers);
    let saturation = crate::rx::saturation::rx_saturation::<_>(
        timer,
        registers,
        state.record_mut(),
        WaitSite::RxSaturation,
    )?;
    state.apply_rx_saturation(saturation);
    let parameters = state.rx_gain_init_parameters();
    let (tables, record) = state.rx_gain_tables_and_record();
    crate::rx::gain::rx_gain::<_, _>(timer, registers, parameters, tables, record)?;
    state.commit_rx_gain_tables();
    // SOURCE: libphy `phy_bb_init` +0x12c, `phy_rfrx_sat_rst(1)`: the
    // enabling branch, after the RX gain table.
    oer_soc_espressif_esp32s31_hal::radio::phy::agc::enable_rf_rx_saturation(registers);
    // `phy_reg_init` again: the RX table's init ran it already
    // (`hardware::configure_phy_rx_table`) with other indices (0x4f/0x4f
    // there, the generated tables' 71/75 here), and the saturation's enable
    // above wrote 0x800 where this one writes 0xbb8 back
    // (`AGC_SATURATION_CONTROL`, its low 19 bits). A build without it
    // (tasks/717, s31-a, 2026-12-23; oer-notes
    // research/717-marks-session-2026-12-23.md) ended the registration with
    // four words of the AGC otherwise: its two initial gain indices, its
    // parameters and the saturation's.
    crate::hardware::configure_phy_registers(registers, REGISTER_INIT);
    // REDUNDANT: the AGC's register update again: the RX table's init ran
    // it already (`hardware::configure_phy_rx_table`), and it takes no
    // input (`agc::update_baseband_registers`). A build without this second
    // one (tasks/717, s31-a, 2026-12-23, one cold run between eight of the
    // build with it; oer-notes research/717-marks-session-2026-12-23.md) left
    // the same words and received as the others. Not known: other boards and
    // temperatures, an effect of the writes beyond their values, and whether
    // the steps between (saturation check, RX gain) need the first one; so
    // both stay.
    crate::hardware::configure_phy_bb_agc_register_update(registers);
    oer_soc_espressif_esp32s31_hal::radio::phy::agc::update_post_initialization(registers);
    Ok(())
}

/// The channel, whole, inside the registration's force-TX/RX pair; what
/// it reads and tunes is the state's.
pub(super) fn channel<T, R, O>(
    timer: &T,
    registers: &mut R,
    observer: &mut O,
    state: &mut PhyState,
    request: ChannelRequest,
) -> Result<(), PhyFault>
where
    T: Timer + oer_portable_time_contracts_settle::SettleCounter + crate::wait::WaitTally,
    R: oer_soc_espressif_esp32s31_hal::system::owner::SensorAccess + PhyInitializationAccess,
    O: PhyObserver,
{
    super::channel::channel::<_, _, _>(
        timer,
        registers,
        observer,
        state,
        crate::analog::pbus::ForceTxRxDepth::Outermost.nested(),
        request,
    )
}
