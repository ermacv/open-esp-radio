//! Rust-owned ESP32-S31 power-detector reference-code calibration.
//!
//! The required root is rev0 ROM `phy_pwdet_code_cal` at `0x2f82_b432`,
//! size 76 bytes. Its complete child graph enters PBus debug mode, configures
//! the TX calibration path, takes two four-sample SAR measurements, restores
//! the radio, stores two signed reference codes, and sets one calibrated bit
//! through the global `phy_param` pointer.
//!
//! No completion interrupt for the recovered three-bit SAR-ready field is
//! evidenced in the ROM symbol graph or public S31 material. Rust therefore
//! preserves that hardware poll. Each [`PhyPwdetReadyBinding`] consumes
//! exactly one issued identity and performs one volatile read; an outer async
//! executor decides when to issue another sample and owns the finite
//! deadline. The ROM spin loop and synchronous microsecond delays are not
//! copied.

// Complete rev0 ROM `phy_pwdet_ref_code+0x24` and `+0x50` load `a0 = 4`
// before calling the runtime-table `phy_get_tone_sar_dout_` leaf. That leaf
// repeats `phy_pwdet_tone_start`/`phy_read_sar_dout` exactly `a0` times and
// returns the unsigned average.
pub const PHY_PWDET_SAMPLES_PER_REFERENCE: u8 = 4;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyPwdetParameters {
    pub already_calibrated: bool,
    pub pbus_tx_path_value: u8,
    pub pbus_rx_path_value: u8,
    pub dco: [u16; 4],
    pub clear_tone_after_ready: bool,
    pub reference_codes: [i16; 2],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyPwdetOutcome {
    pub reference_codes: [i16; 2],
    pub calibrated: bool,
    pub measurement_performed: bool,
}

/// Reproduce `phy_get_sar_sig_ref` using explicit Rust-owned reference codes.
pub const fn sar_signal_reference(sample: u16, reference_codes: [i16; 2]) -> [i16; 2] {
    let sample = sample.wrapping_add(25);
    let reference_0 = reference_codes[0] as u16;
    let reference_1 = reference_codes[1] as u16;
    [
        if sample >= reference_0 {
            sample.wrapping_sub(reference_0) as i16
        } else {
            0
        },
        if reference_1 >= reference_0 {
            reference_1.wrapping_sub(reference_0) as i16
        } else {
            0
        },
    ]
}

/// The SAR's reference control before each reference measurement and
/// after the last: rev0 ROM `phy_pwdet_ref_code`'s three stores.
const REFERENCE_CONTROLS: [u16; 3] = [0, 0x5555, 0xaaaa];

/// The four conversions of a reference code.
const SAMPLES_PER_REFERENCE: core::num::NonZeroU8 =
    match core::num::NonZeroU8::new(PHY_PWDET_SAMPLES_PER_REFERENCE) {
        Some(samples) => samples,
        None => panic!("a reference takes conversions"),
    };

/// The longest [`pwdet`] spins: the entry's fifteen force tests, the
/// exit's seven and the work mode's two settles, and the two references'
/// conversions.
#[cfg(test)]
pub(crate) const PWDET_BOUND: oer_portable_time::Duration =
    oer_portable_time::Duration::from_micros(
        crate::tx::calibration::ENTER_TX_CALIBRATION_BOUND.as_micros()
            + crate::tx::calibration::EXIT_TX_CALIBRATION_BOUND.as_micros()
            + 2 * PHY_PWDET_SAMPLES_PER_REFERENCE as u64
                * crate::tx::sar::REFERENCE_CONVERSION_BOUND.as_micros(),
    );

/// `phy_pwdet_code_cal`, whole: nothing when the parameters say it is
/// calibrated; otherwise PBUS in its debug mode with the entry's force
/// tests ([`crate::tx::calibration::PbusDebug`]), inside it the
/// calibration path ([`crate::tx::calibration::CalibrationPath`]), the
/// tone, and for each of the two reference codes its control and the
/// average of four conversions; then the last control.
///
/// SOURCE: rev0 ROM `phy_pwdet_code_cal` at `0x2f82_b432` and
/// `phy_pwdet_ref_code`.
///
/// # Errors
///
/// [`PhyFault::Pbus`]: a force test ran out, the record keeping its
/// command and `site`; [`PhyFault::SarReady`]: a conversion's poll never
/// saw ready, the record keeping `site`. An entry that failed takes down
/// the work mode alone; a later fault takes the calibration path down
/// first.
pub(crate) fn pwdet<
    D: crate::executor::wait::PhyShortDelay,
    K: oer_portable_settle::SettleCounter + crate::executor::wait::WaitTally + ?Sized,
>(
    counter: &K,
    registers: &mut impl oer_chips_esp32s31_hal::system::owner::SharedPhyContext,
    parameters: PhyPwdetParameters,
    record: &mut crate::record::PhyRecord,
    site: crate::record::WaitSite,
) -> Result<PhyPwdetOutcome, crate::fault::PhyFault> {
    use crate::tx::calibration::{CalibrationPath, PbusDebug, PhyTxCalibrationParameters};
    if parameters.already_calibrated {
        return Ok(PhyPwdetOutcome {
            reference_codes: parameters.reference_codes,
            calibrated: true,
            measurement_performed: false,
        });
    }
    let environment = PhyTxCalibrationParameters {
        pbus_tx_path_value: parameters.pbus_tx_path_value,
        pbus_rx_path_value: parameters.pbus_rx_path_value,
        dco: parameters.dco,
    };
    crate::scope::within(
        PbusDebug::<D, K, _>::new(counter, registers, record, environment, site),
        |debug| {
            let (registers, record) = debug.parts();
            crate::scope::within(
                CalibrationPath::new(counter, registers, record, environment, site),
                |path| {
                    use oer_chips_esp32s31_hal::radio::phy::power_detector::write_reference;
                    let (registers, record) = path.parts();
                    // Rev0 ROM `phy_pwdet_ref_code+0x1c` calls the original
                    // `phy_start_tx_tone_step(1, 0x80, 0x50, 0, 0, 0)`.
                    crate::hardware::configure_phy_power_control_tone(registers, 0x80, 0x50);
                    let [first, second, last] = REFERENCE_CONTROLS;
                    let mut reference_codes = [0_i16; 2];
                    for (code, control) in reference_codes.iter_mut().zip([first, second]) {
                        write_reference(registers, control);
                        // Complete rev0 ROM `phy_pwdet_ref_code+0x26` and
                        // `+0x52` store the raw `phy_get_tone_sar_dout_(4)`
                        // return value directly.
                        *code = crate::tx::sar::tone_sar::<D, K>(
                            counter,
                            registers,
                            SAMPLES_PER_REFERENCE,
                            crate::tx::sar::ReadyPoll::Reference,
                            crate::tx::calibration::tone_arm(parameters.clear_tone_after_ready),
                            record,
                            site,
                        )? as i16;
                    }
                    write_reference(registers, last);
                    Ok(PhyPwdetOutcome {
                        reference_codes,
                        calibrated: true,
                        measurement_performed: true,
                    })
                },
            )
        },
    )
}

#[cfg(test)]
mod tests;
