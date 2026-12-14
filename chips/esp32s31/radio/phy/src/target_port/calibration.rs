//! Complete calibration children on the admitted physical PHY partition.
//!
//! These executors borrow the existing maintenance capability. They neither
//! acquire radio access nor publish parent calibration state. A returned child
//! completion must still be accepted by its parent transition.

use super::PhyTargetObserver;
use crate::executor::wait::PhyShortDelay;
use crate::scope::{Level, within};

/// The TX DC through the power detector's two fields, a level: its set-up
/// writes 0xf0 and 0x78 (`POWER_DETECTOR_TABLE_1` 7:0 and
/// `POWER_DETECTOR_CONTROL` 11:4), its take-down writes the registration's
/// 0x64 and 0x50 back and selects the final SAR mode, on every way out.
/// The vendor's `phy_txdc_cal_pwdet_init` reads the two fields first to
/// write them back; ours writes the values the registration's
/// `phy_pwdet_reg_init` left there, which they hold whenever this level is
/// made (no writer between; tasks/681).
pub struct TxDcPwdetFields<'r, R> {
    registers: &'r mut R,
}

impl<'r, R: oer_chips_esp32s31_hal::system::owner::SharedPhyContext> TxDcPwdetFields<'r, R> {
    /// The level over the PHY's `registers`, not yet set up: [`within`]
    /// sets it up and takes it down.
    pub const fn new(registers: &'r mut R) -> Self {
        Self { registers }
    }

    /// The registers the level lends its body.
    pub fn registers(&mut self) -> &mut R {
        self.registers
    }
}

impl<R: oer_chips_esp32s31_hal::system::owner::SharedPhyContext> Level for TxDcPwdetFields<'_, R> {
    /// Plain writes: neither edge meets a fault; the procedure's own is the
    /// scope's answer.
    type Fault = crate::fault::PhyFault;

    fn set_up(&mut self) -> Result<(), crate::fault::PhyFault> {
        oer_chips_esp32s31_hal::radio::phy::power_detector::prepare_txdc_calibration(
            self.registers,
        );
        Ok(())
    }

    fn take_down(&mut self) -> Option<crate::fault::PhyFault> {
        oer_chips_esp32s31_hal::radio::phy::power_detector::restore_txdc_calibration(
            self.registers,
        );
        None
    }
}

/// The TX DC through the power detector, whole, inside its fields' level
/// ([`TxDcPwdetFields`]).
///
pub(crate) fn tx_dc_pwdet<
    D: PhyShortDelay,
    K: oer_portable_settle::SettleCounter + crate::executor::wait::WaitTally + ?Sized,
    W: crate::tx::sar::Watch,
>(
    counter: &K,
    registers: &mut impl oer_chips_esp32s31_hal::system::owner::SharedPhyContext,
    dc: &mut crate::tx::dc_offset::TxDc,
    mode: crate::tx::dc_power_detector::PhyTxDcPwdetMode,
    watch: &mut W,
    record: &mut crate::record::PhyRecord,
) -> Result<u16, crate::fault::PhyFault> {
    within(TxDcPwdetFields::new(registers), |level| {
        crate::tx::dc_power_detector::tx_dc_pwdet::<D, K, W>(
            counter,
            level.registers,
            dc,
            mode,
            watch,
            record,
            crate::record::WaitSite::TxDcPowerDetector,
        )
    })
}

/// The observer's conversions: each one the search's polls end, told as
/// [`PhyTargetObserver::tx_sar_wait`].
pub(crate) struct Conversions<'s, 'o, O>(pub(crate) &'s super::ObserverSlot<'o, O>);

impl<O: PhyTargetObserver> crate::tx::sar::Watch for Conversions<'_, '_, O> {
    const WATCHES: bool = true;
    fn conversion(&mut self, readiness: crate::tx::sar::Readiness) {
        self.0.with(|observer| {
            observer.tx_sar_wait(
                readiness.elapsed_micros,
                readiness.observations,
                readiness.ready,
            )
        });
    }
}

/// The registration's TX calibration chain, one program in the vendor's
/// order, each place of `results` written by its procedure: the TX DC,
/// the power detector's reference codes from its first row, the TX
/// capacitance, the first temperature read, the TX power, the power
/// detector's revision of the TX DC's first three rows, the D-codes and
/// the TX IQ. The first temperature is read for its order alone: the TX
/// IQ's own read replaces it before anything reads the state's
/// temperature.
///
/// SOURCE: libphy `phy_bb_init`, its calls from `phy_txdc_cal_init` to
/// `phy_txiq_cal_init`.
///
/// # Errors
///
/// The procedure that stopped the chain, as the baseband's failure names
/// it; the record keeps its site.
pub(crate) fn tx_chain<D: PhyShortDelay, K>(
    counter: &K,
    registers: &mut (
             impl oer_chips_esp32s31_hal::system::owner::SharedPhyContext
             + oer_chips_esp32s31_hal::system::owner::SensorAccess
         ),
    results: &mut crate::tx::chain::TxResults,
    record: &mut crate::record::PhyRecord,
) -> Result<crate::tx::chain::TxChainDone, crate::calibration::baseband::PhyBbInitFailure>
where
    K: oer_portable_settle::SettleCounter + crate::executor::wait::WaitTally + ?Sized,
{
    use crate::calibration::baseband::{PhyBbInitFailure as Failure, PhyBbTemperaturePass};
    use crate::record::WaitSite;
    use crate::tx::calibration::{PhyTxCalibrationParameters, PhyTxCapParameters};
    let stop = |failure| failure;
    let crate::tx::chain::TxResults {
        dc,
        capacitance,
        power,
        dcode,
        iq,
    } = results;
    let dc = crate::tx::dc_offset::tx_dc::<D, K>(
        counter,
        registers,
        crate::tx::dc_offset::PhyTxDcMode::Wifi,
        dc,
        record,
        WaitSite::TxDcOffset,
    )
    .map_err(|fault| stop(Failure::TxDc(fault)))?;
    let environment = PhyTxCalibrationParameters {
        dco: dc.place().first_row(),
    };
    let reference_codes = crate::tx::power_detector::pwdet::<D, K>(
        counter,
        registers,
        environment,
        record,
        WaitSite::TxPowerDetector,
    )
    .map_err(|fault| stop(Failure::Pwdet(fault)))?;
    *capacitance = crate::tx::calibration::tx_cap::<D, K>(
        counter,
        registers,
        &PhyTxCapParameters {
            environment,
            reference_codes,
        },
        record,
        WaitSite::TxCap,
    )
    .map_err(|fault| stop(Failure::TxCap(fault)))?;
    // REDUNDANT: the first temperature read (`phy_bb_init`'s after TX cap):
    // its sample is dropped, and the state's temperature is written again
    // (TX IQ's at the chain's end, then the baseband's second pass) before
    // any reader (#1751's hand break of the chain's temperature showed no
    // reader between). Not known: whether TSENS's conversion conditions
    // what follows (TX power runs next); it is a measurement with no write
    // of ours, so it stays.
    crate::analog::temperature::temperature(
        counter,
        registers,
        record,
        WaitSite::BasebandTemperatureFirst,
    )
    .map_err(|fault| {
        stop(Failure::Temperature {
            pass: PhyBbTemperaturePass::First,
            fault,
        })
    })?;
    let power = crate::tx::power::tx_power::<D, K>(
        counter,
        registers,
        &crate::tx::power::PhyTxPowerParameters {
            environment,
            capacitance: capacitance.capacitance,
            initial_attenuation: capacitance.attenuation,
            reference_codes,
        },
        crate::tx::power::PhyTxPowerMode::Wifi,
        power,
        record,
        WaitSite::TxPower,
    )
    .map_err(|fault| stop(Failure::TxPower(fault)))?;
    let (dc, _) = dc.revise(|dc| {
        match tx_dc_pwdet::<D, K, _>(
            counter,
            registers,
            dc,
            crate::tx::dc_power_detector::PhyTxDcPwdetMode::Wifi,
            &mut crate::tx::sar::Unwatched,
            record,
        ) {
            Ok(measurements) => Ok(measurements),
            Err(fault) => Err(stop(Failure::TxDcPwdet(fault))),
        }
    })?;
    *dcode =
        crate::analog::dcode::dcode::<D, K>(counter, registers, record, WaitSite::BasebandDcode)
            .map_err(|fault| stop(Failure::Dcode(fault)))?;
    let [_, _, channel_6_low, channel_6_high, ..] = dcode.codes;
    let iq = crate::tx::iq::tx_iq_init::<D, K, _>(
        counter,
        registers,
        &crate::tx::iq::PhyTxIqInitParameters {
            environment: PhyTxCalibrationParameters {
                dco: dc.place().first_row(),
            },
            capacitance: capacitance.capacitance,
            channel_6_dcode: [channel_6_low, channel_6_high],
            initial_attenuation: power.place().final_attenuation as i8,
            reference_codes: power.place().reference_codes,
        },
        iq,
        record,
    )
    .map_err(|fault| stop(Failure::TxIq(fault)))?;
    Ok(crate::tx::chain::TxChainDone::after(&iq))
}
