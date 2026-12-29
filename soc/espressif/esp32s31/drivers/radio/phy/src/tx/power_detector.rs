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

use oer_ip_espressif_fe_block::power_detector::{DetectorReference, SarCode};

// Complete rev0 ROM `phy_pwdet_ref_code+0x24` and `+0x50` load `a0 = 4`
// before calling the runtime-table `phy_get_tone_sar_dout_` leaf. That leaf
// repeats `phy_pwdet_tone_start`/`phy_read_sar_dout` exactly `a0` times and
// returns the unsigned average.
pub const PHY_PWDET_SAMPLES_PER_REFERENCE: u8 = 4;

/// The converter's readings of the detector's two references, against which every power is
/// measured: `offset` is what it reads of nothing, `reference` of the reference itself.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ReferenceCodes {
    offset: SarCode,
    reference: SarCode,
}

/// A sample and the reference, each above the offset and not below zero.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct SignalReference {
    pub(crate) signal: AboveOffset,
    pub(crate) reference: AboveOffset,
}

/// How far a reading of the converter lies above its reading of nothing, in its codes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct AboveOffset(i16);

impl AboveOffset {
    /// How far `code` lies above `offset`, zero where it does not.
    const fn of(code: u16, offset: SarCode) -> Self {
        Self(if code >= offset.get() {
            code.wrapping_sub(offset.get()).cast_signed()
        } else {
            0
        })
    }

    /// The codes, as the halfword that the vendor keeps signed.
    pub(crate) const fn get(self) -> i16 {
        self.0
    }
}

impl ReferenceCodes {
    /// Before a calibration: both zero, as the vendor's initial data.
    pub(crate) const UNMEASURED: Self = Self::of([SarCode::new(0); 2]);

    /// Of the readings in the order that they are taken in.
    pub(crate) const fn of([offset, reference]: [SarCode; 2]) -> Self {
        Self { offset, reference }
    }

    /// Of two halfwords, the offset's then the reference's.
    #[cfg(test)]
    pub(crate) const fn halfwords([offset, reference]: [i16; 2]) -> Self {
        Self::of([
            SarCode::new(offset.cast_unsigned()),
            SarCode::new(reference.cast_unsigned()),
        ])
    }

    /// The offset's, then the reference's, as the halfwords that the vendor keeps signed.
    pub const fn signed(self) -> [i16; 2] {
        [
            self.offset.get().cast_signed(),
            self.reference.get().cast_signed(),
        ]
    }

    /// `phy_get_sar_sig_ref`: `sample` and the reference against the offset.
    pub(crate) const fn signal_reference(self, sample: SarCode) -> SignalReference {
        SignalReference {
            signal: AboveOffset::of(sample.get().wrapping_add(25), self.offset),
            reference: AboveOffset::of(self.reference.get(), self.offset),
        }
    }
}

/// The SAR's reference control before each reference measurement and
/// after the last: rev0 ROM `phy_pwdet_ref_code`'s three stores.
pub(super) const REFERENCE_CONTROLS: [DetectorReference; 3] = [
    DetectorReference::new(0),
    DetectorReference::new(0x5555),
    DetectorReference::new(0xaaaa),
];

/// The four conversions of a reference code.
const SAMPLES_PER_REFERENCE: core::num::NonZeroU8 =
    match core::num::NonZeroU8::new(PHY_PWDET_SAMPLES_PER_REFERENCE) {
        Some(samples) => samples,
        None => panic!("a reference takes conversions"),
    };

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
/// [`PhyFault`]: a force test ran out, the record keeping its
/// command and `site`; [`PhyFault`]: a conversion's poll never
/// saw ready, the record keeping `site`. An entry that failed takes down
/// the work mode alone; a later fault takes the calibration path down
/// first.
pub(crate) fn pwdet<
    K: oer_portable_time_contracts_settle::SettleCounter + crate::wait::WaitTally + ?Sized,
>(
    counter: &K,
    registers: &mut impl oer_soc_espressif_esp32s31_hal::system::owner::SharedPhyContext,
    environment: crate::tx::calibration::PhyTxCalibrationParameters,
    record: &mut crate::record::PhyRecord,
    site: crate::record::WaitSite,
) -> Result<ReferenceCodes, crate::fault::PhyFault> {
    use crate::tx::calibration::{CalibrationPath, PbusDebug};
    crate::scope::within(
        PbusDebug::<K, _>::new(counter, registers, record, environment, site),
        |debug| {
            let (registers, record) = debug.parts();
            crate::scope::within(
                CalibrationPath::new(counter, registers, record, site),
                |path| {
                    let (registers, record) = path.parts();
                    // Rev0 ROM `phy_pwdet_ref_code+0x1c` calls the original
                    // `phy_start_tx_tone_step(1, 0x80, 0x50, 0, 0, 0)`.
                    crate::hardware::configure_phy_power_control_tone(
                        registers,
                        crate::hardware::ToneSelector::Calibration,
                        crate::tx::calibration::ToneAttenuation::from_quarters(0x50),
                    );
                    let [first, second, last] = REFERENCE_CONTROLS;
                    let mut codes = [SarCode::new(0); 2];
                    for (code, control) in codes.iter_mut().zip([first, second]) {
                        oer_soc_espressif_esp32s31_hal::radio::phy::front_end_baseband(registers)
                            .set_power_detector_reference(control);
                        // Complete rev0 ROM `phy_pwdet_ref_code+0x26` and
                        // `+0x52` store the raw `phy_get_tone_sar_dout_(4)`
                        // return value directly.
                        *code = crate::tx::sar::tone_sar::<K>(
                            counter,
                            registers,
                            SAMPLES_PER_REFERENCE,
                            crate::tx::sar::ReadyPoll::Reference,
                            crate::tx::calibration::TONE_ARM,
                            record,
                            site,
                        )?;
                    }
                    oer_soc_espressif_esp32s31_hal::radio::phy::front_end_baseband(registers)
                        .set_power_detector_reference(last);
                    Ok(ReferenceCodes::of(codes))
                },
            )
        },
    )
}

#[cfg(test)]
mod tests;
