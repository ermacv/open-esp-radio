//! The pair of `phy_tsens_temp_read`: the ROM's sensor read against ours
//! (`observe_temperature_with_hal`), from the same models: the DAC the
//! sensor's field holds and the code the sensor reads.
//!
//! The vendor's start ([`super::Start::RomInLibrary`]): through
//! `phy_param_rom` the read and its callees touch two fields, both written
//! before they are read: the temperature at +0 (`phy_tsens_temp_read`,
//! `sh a0, 0(s1)` then `lh a0, 0(a5)`) and the range's index at +22
//! (`phy_tsens_temp_read_local` `sb a0, 22(s1)`, then `phy_set_tsens_range_`
//! `lbu a1, 22(a5)`). SOURCE: Blobray `function-records` of the five
//! functions on `pin:esp32s31/rom`.

use oer_portable_machine_model::AsWritten;
use oer_soc_espressif_esp32s31_drivers_radio_phy::fault::PhyFault;
use oer_soc_espressif_esp32s31_drivers_radio_phy::{
    PhyConfig, PhyState, observe_temperature_with_hal,
};
use oer_soc_espressif_esp32s31_hal::peripherals::temperature_sensor::Range;
use oer_soc_espressif_esp32s31_hal::radio::phy::i2c::analog_i2c;
use oer_soc_espressif_esp32s31_testing_models::analog_bus::AnalogAsWritten;
use oer_soc_espressif_esp32s31_testing_models::analog_bus::AnalogMaster;
use oer_soc_espressif_esp32s31_testing_models::analog_bus::Command;
use oer_soc_espressif_esp32s31_testing_models::analog_bus::HostScript;
use oer_soc_espressif_esp32s31_testing_models::analog_bus::ReadWrite;
use oer_soc_espressif_esp32s31_testing_models::host_idle::HostIdle;
use oer_soc_espressif_esp32s31_testing_models::phy::devices::PhyDevices;
use oer_soc_espressif_esp32s31_testing_models::phy::pbus::PbusScript;
use oer_soc_espressif_esp32s31_testing_models::phy::pbus::WifiBaseband;
use oer_soc_espressif_esp32s31_testing_models::phy::temperature::SensorOutput;
use oer_soc_espressif_esp32s31_testing_models::phy::temperature::TemperatureSensor;

use super::{Devices, Pair, Start, Step};

/// The sensor's DAC field.
const DAC: analog_i2c::Field = analog_i2c::saradc::i2c_saradc_tsens_dac::I2C_SARADC_TSENS_DAC;

/// One case: the DAC the field holds when the read begins, and the code
/// the sensor reads. The analog bus's hosts answer idle at their first
/// read: a host that answers busy for a time is a convention of each
/// side's clock (ours samples its settle before its first read, the
/// vendor's reads at once), not of the code, and a wait would show on one
/// side alone.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Case {
    pub dac: u8,
    pub code: u8,
}

const fn case(dac: u8, code: u8) -> Case {
    Case { dac, code }
}

/// Every DAC of the table and one outside it (zero, which the byte reads
/// while the analog side has no power), each with a code that keeps its
/// range and one that leaves it.
const CASES: [Case; 12] = [
    case(5, 0),
    case(5, 200),
    case(7, 0),
    case(7, 200),
    case(15, 0),
    case(15, 50),
    case(11, 0),
    case(11, 50),
    case(10, 0),
    case(10, 50),
    case(0, 0),
    case(0, 200),
];

/// The pair.
pub const PAIR: Pair<Case> = Pair {
    name: "tsens-temp-read",
    vendor: "phy_tsens_temp_read",
    ours: "oer_soc_espressif_esp32s31_drivers_radio_phy::observe_temperature_with_hal",
    start: Start::RomInLibrary,
    first: None,
    arguments: |_| Vec::new(),
    structures: None,
    pointers: &[],
    data: &[],
    stack: |_| super::Unwritten::Refused,
    answers: super::Answers::Left,
    cases: &CASES,
    fill: 0,
    models,
    run_ours,
    answered: &[],
    differences: &[
        "a DAC outside the table ends the read",
        "in a whole run, that of a tracking pass stands before the pass",
    ],
    expected: super::Expected::Call(expected),
};

/// **Ours reads the temperature before a tracking pass and not at its end**: the pass is decided on a
/// fresh measurement, where the vendor's decides on the one that the pass before left (the owner's
/// word, 2026-12-14; `target_port/pass.rs`). Elsewhere, in a registration, a close and a pass's
/// calibration, it stands where the vendor's does.
pub const BEFORE_A_PASS: super::Before = super::Before {
    run: "phy_param_track_tot",
    place: "before the pass",
};

/// The models of `case`: every analog register reads `case.dac` until
/// written (the DAC field is the register's low bits), the sensor reads
/// `case.code`.
fn models(case: Case) -> Devices {
    let mut devices = PhyDevices::with_analog(
        PbusScript::Idle(HostIdle::AtFirstRead),
        WifiBaseband::Enabled,
        AnalogMaster::new(
            HostScript::Idle(HostIdle::AtFirstRead),
            AnalogAsWritten::new(case.dac),
        ),
        AsWritten,
    );
    devices.temperature = TemperatureSensor::new(SensorOutput::Code(case.code));
    devices
}

/// Ours: the read over a fresh state, and how it ended.
fn run_ours<'c>(
    case: Case,
    counter: &crate::ours::Counting<'c, Devices>,
    log: &'c oer_portable_machine_model::JournalLog<
        Devices,
        oer_analysis_journal_run::planes::Mark,
    >,
    memories: oer_soc_espressif_esp32s31_hal::radio::phy::registers::journal::RadioMemories,
) -> Result<super::Made, String> {
    let mut state = PhyState::new(PhyConfig::production());
    oer_soc_espressif_esp32s31_hal::radio::phy::registers::journal::with_sensed_hardware(
        log,
        memories,
        |hardware| match (
            Range::of_dac(case.dac),
            observe_temperature_with_hal(counter, hardware, &mut state),
        ) {
            (Some(_), Ok(())) | (None, Err(PhyFault)) => Ok(()),
            (_, ended) => Err(format!("{ended:?}")),
        },
    )
    .map_err(|error| format!("{error:?}"))
    .and_then(|ended| ended)
    .map(|()| super::Made::accesses(log))
}

/// Whether `step` is a command of the DAC's register.
fn of_dac(step: &Step) -> Option<Command> {
    match step {
        Step::Command(command) if command.address == DAC.address() => Some(*command),
        _ => None,
    }
}

/// How ours differs from the vendor's `phy_tsens_temp_read`, computed from
/// the vendor's steps.
///
/// **A DAC outside the table ends the read.** The vendor's
/// `phy_tsens_dac_to_index` gives index 5 of its five-entry table for it,
/// and he reads past its end; ours makes no step after the DAC's read and
/// answers a fault. SOURCE: ROM_REV0_PHY_TSENS (the index past the table).
/// Behind the sensor's power-on no such DAC was seen on three boards
/// (HW_S31_TSENS_RANGE_BEHIND_POWER_ON_20261225).
///
/// Every other step is the vendor's, exactly: at any DAC of the table the
/// two are the same.
fn expected(vendor: &[Step]) -> Vec<Step> {
    let outside = vendor.iter().position(|step| {
        of_dac(step).is_some_and(|command| {
            command.direction == ReadWrite::Read
                && Range::of_dac(DAC.extract(command.byte)).is_none()
        })
    });
    match outside {
        Some(read) => vendor
            .iter()
            .take(read.saturating_add(1))
            .copied()
            .collect(),
        None => vendor.to_vec(),
    }
}

#[cfg(test)]
mod tests;
