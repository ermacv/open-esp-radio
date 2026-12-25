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
use oer_soc_espressif_esp32s31_drivers_radio_phy::selected_from;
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
use oer_soc_espressif_esp32s31_testing_models::phy::temperature::code_of;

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

/// Every DAC of the table and the reset's, each with a code that keeps its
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
        "the DAC at reset is primed to DAC 5",
        "each side selects from the range it entered with",
    ],
    expected: super::Expected::Call(expected),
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
    _case: Case,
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
        |hardware| {
            observe_temperature_with_hal(counter, hardware, &mut state)
                .map_err(|fault| format!("{fault:?}"))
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

/// The field write of `template` (the vendor's own: its read of the DAC's
/// register and its write, with the master's words and the time between)
/// as it reads `found` and writes `written` in the DAC's field.
fn field_write(template: &[Step], found: u8, written: u8) -> Vec<Step> {
    template
        .iter()
        .map(|step| match of_dac(step) {
            Some(command) => Step::Command(Command {
                byte: DAC.insert_truncated(
                    command.byte,
                    match command.direction {
                        ReadWrite::Read => found,
                        ReadWrite::Write => written,
                    },
                ),
                ..command
            }),
            None => *step,
        })
        .collect()
}

/// How ours differs from the vendor's `phy_tsens_temp_read`, computed from
/// the vendor's steps. The vendor's steps are three parts: the DAC's read
/// (to its command), the sensor's code (`lp_tsens`'s control word, the
/// next access), and the range's field write (a read of the DAC's
/// register, then its write), present where the vendor writes.
///
/// 1. **The DAC at reset is primed.** Where the read finds DAC 0 (a cold
///    start's), the vendor's `phy_tsens_dac_to_index(0)` gives index 5 of
///    its five-entry table and reads past its end; ours writes the first
///    range's DAC, 5, by a field write right after the read, and takes that
///    range. SOURCE: HIL_OPEN_PHY_COLD_2026_07_28 (a cold start reaches the
///    first pass with DAC 0), ROM_REV0_PHY_TSENS (the index past the
///    table), VENDOR_ORACLE_OPEN_TEMPERATURE_POWER (the vendor's handoff
///    writes DAC 5 first); the owner's word, 2026-12-13.
/// 2. **Each side selects from the range it entered with.** After the
///    prime ours selects from DAC 5's range and the code
///    (`selected_from(Dac5, code)`); the vendor from the entry it read past
///    its table. Ours writes its selection by the same field write,
///    reading DAC 5, where DAC 5's range does not hold the code's
///    temperature, and writes nothing where it does. SOURCE: as 1.
///
/// Every other step is the vendor's, exactly: at any DAC of the table the
/// two are the same.
fn expected(vendor: &[Step]) -> Vec<Step> {
    // Where the vendor's steps are not of these three parts, ours is
    // expected to be the vendor's and the pair parts on it.
    let Some((read_end, found)) = vendor
        .iter()
        .enumerate()
        .find_map(|(at, step)| of_dac(step).map(|command| (at, DAC.extract(command.byte))))
    else {
        return vendor.to_vec();
    };
    if found != 0 {
        return vendor.to_vec();
    }
    let Some((code_at, measured)) = vendor
        .iter()
        .enumerate()
        .skip(read_end.saturating_add(1))
        .find_map(|(at, step)| match step {
            Step::Access(access) => Some((at, code_of(access.value))),
            _ => None,
        })
    else {
        return vendor.to_vec();
    };
    let (head, rest) = vendor.split_at(read_end.saturating_add(1));
    let (between, rest) = rest.split_at(code_at.saturating_sub(read_end.saturating_add(1)));
    let (code, template) = rest.split_at(1);
    let prime = Range::To125;
    let next = selected_from(prime, measured);
    let mut out: Vec<Step> = head.to_vec();
    out.extend(field_write(template, found, prime.dac()));
    out.extend_from_slice(between);
    out.extend_from_slice(code);
    if next != prime {
        out.extend(field_write(template, prime.dac(), next.dac()));
    }
    out
}

#[cfg(test)]
mod tests;
