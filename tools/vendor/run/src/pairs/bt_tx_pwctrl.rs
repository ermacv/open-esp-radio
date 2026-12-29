//! The pair of `phy_bt_tx_pwctrl_init`: the library's Bluetooth TX power
//! against ours, as a frame: the vendor's function runs with the procedure
//! between its edges answered, ours is the TX power's level
//! (`BluetoothTxPowerLevel`) set up and taken down around an empty body.

use oer_analysis_journal_run::planes::Mark;
use oer_analysis_journal_run::run::Answered;
use oer_analysis_riscv_execute::Reg;
use oer_ip_espressif_fe_model::pbus::PbusScript;
use oer_portable_machine_model::JournalLog;
use oer_portable_machine_model::host_idle::HostIdle;
use oer_soc_espressif_esp32s31_drivers_radio_phy::{
    BluetoothTxPowerLevel, FilterCode, PhyTxCalibrationParameters, TransmitDcPoints,
    record::PhyRecord, within,
};
use oer_soc_espressif_esp32s31_hal::analog_i2c::{Address, bbtop};
use oer_soc_espressif_esp32s31_hal::radio::phy::registers::journal::with_sensed_hardware;
use oer_soc_espressif_esp32s31_testing_models::analog_bus::AnalogAsWritten;
use oer_soc_espressif_esp32s31_testing_models::analog_bus::AnalogMaster;
use oer_soc_espressif_esp32s31_testing_models::analog_bus::Command;
use oer_soc_espressif_esp32s31_testing_models::analog_bus::HostScript;
use oer_soc_espressif_esp32s31_testing_models::analog_bus::ReadWrite;
use oer_soc_espressif_esp32s31_testing_models::phy::devices::PhyDevices;
use oer_soc_espressif_esp32s31_testing_models::phy::modem::WifiBaseband;

use super::{Devices, Pair, Start, Step};

/// The pair's one case: every word as the models' reset leaves it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Cold;

const CASES: [Cold; 1] = [Cold];

/// The pair.
pub const PAIR: Pair<Cold> = Pair {
    name: "bt-tx-pwctrl",
    vendor: "phy_bt_tx_pwctrl_init",
    ours: "oer_soc_espressif_esp32s31_drivers_radio_phy::{BluetoothTxPowerLevel, within}",
    start: Start::InLibrary,
    first: None,
    arguments,
    structures: None,
    pointers: &[],
    data: &[],
    stack: |_| super::Unwritten::Refused,
    answers: super::Answers::Left,
    cases: &CASES,
    fill: 0,
    models,
    run_ours,
    answered: &BODY,
    differences: &[
        "the filter's two bytes are not read at the entry",
        "the exit writes the registration's byte in place of the read ones",
    ],
    expected: super::Expected::Start {
        pair: |vendor| expected(REGISTRATION, vendor),
        in_run: |vendor| expected(found(vendor), vendor),
    },
};

/// The procedure between the frame's edges that is answered: the TX power's
/// search and the index it reads its DC codes by. The rest of the body
/// (the paths' forces and the DC codes) runs on both sides: the vendor's
/// environment, its frame's edge, enters and leaves through the same
/// `phy_pbus_force_test`, so that one is not answered. SOURCE: Blobray
/// `function-records --function phy_bt_tx_pwctrl_init` over
/// `pin:esp32s31/libphy` (its call relocations).
const BODY: [(&str, Answered); 2] = [
    ("phy_bt_bb_to_index", Answered::By(0)),
    ("phy_tx_pwctrl_init_cal_new", Answered::By(0)),
];

/// The vendor's two arguments, which its caller computes
/// (`phy_bt_tx_gain_init` +0x32): zero, the index the answered
/// `phy_bt_bb_to_index` reads.
fn arguments(_case: Cold) -> Vec<(Reg, u32)> {
    vec![(Reg::A0, 0), (Reg::A1, 0)]
}

/// The models: every word as written from zero, the hosts idle.
fn models(_case: Cold) -> Devices {
    PhyDevices::with_analog(
        PbusScript::Idle(HostIdle::AtFirstRead),
        WifiBaseband::Enabled,
        AnalogMaster::new(
            HostScript::Idle(HostIdle::AtFirstRead),
            AnalogAsWritten::new(0),
        ),
        super::written(),
    )
}

/// The registration's byte of the control: `auxiliary_32` as the stand read it
/// on s31-a (HW_S31_CALIBRATION_LEVEL_FIELDS_20261214).
const REGISTRATION: u8 = 14;

/// Ours: the TX power's level set up and taken down around the body's
/// paths and DC codes (zero, as the vendor's at index zero of its initial
/// data); the TX power's search is absent, answered on the vendor's side.
fn run_ours<'c>(
    _case: Cold,
    counter: &crate::ours::Counting<'c, Devices>,
    log: &'c JournalLog<Devices, Mark>,
) -> Result<super::Made, String> {
    let mut record = PhyRecord::CLEAN;
    with_sensed_hardware(log, |hardware| {
        within(
            BluetoothTxPowerLevel::<_, _>::new(
                counter,
                hardware,
                &mut record,
                PhyTxCalibrationParameters {
                    dco: TransmitDcPoints::UNMEASURED,
                },
                FilterCode::new(REGISTRATION),
            ),
            |level| level.force_paths(TransmitDcPoints::UNMEASURED),
        )
        .map_err(|fault| format!("{fault:?}, the record's last wait {:?}", record.last()))
    })
    .map(|()| super::Made::accesses(log))
}

/// The transmit filter's first two bytes and its last two.
const LOWS: [Address; 2] = [
    bbtop::bluetooth_tx_filter_capacitor_0::ADDRESS,
    bbtop::bluetooth_tx_filter_capacitor_1::ADDRESS,
];
const HIGHS: [Address; 2] = [
    bbtop::bluetooth_tx_filter_capacitor_2::ADDRESS,
    bbtop::bluetooth_tx_filter_capacitor_3::ADDRESS,
];

/// Whether `step` is a command of `direction` to `register`.
fn command_to(step: &Step, direction: ReadWrite, register: Address) -> bool {
    matches!(step, Step::Command(command)
        if command.direction == direction && command.address == register)
}

/// The byte the registration wrote, as the vendor's read of the first byte at
/// the entry finds it; zero where the vendor reads none.
fn found(vendor: &[Step]) -> u8 {
    vendor
        .iter()
        .find_map(|step| match step {
            Step::Command(command) if command_to(step, ReadWrite::Read, LOWS[0]) => {
                Some(command.byte)
            }
            _ => None,
        })
        .unwrap_or(0)
}

/// How ours differs from the vendor's `phy_bt_tx_pwctrl_init`, computed
/// from the vendor's steps (its frame and the body's paths): the vendor's,
/// but
///
/// 1. **the filter's two bytes are not read at the entry.** The vendor
///    reads BBTOP `0x1c` (the first byte) and `0x1e` (the third byte's field)
///    before it configures the filter, to write them back; ours reads
///    nothing to keep. Its steps from its first host selection to the one
///    that selects the first write are dropped.
/// 2. **the exit writes the registration's byte in place of the read
///    ones.** The vendor's last write of each of the four registers puts
///    back what it read; ours writes `auxiliary_32`, the byte the
///    registration's analog configuration wrote there: the first two
///    bytes whole, the last two's field (`BLUETOOTH_TX_FILTER_CAPACITOR_2`) into the
///    byte as the vendor writes it. That byte, `registration`, is the
///    pair's own in its runs, whose registers begin at zero; in a whole run
///    it is what the vendor's read at the entry finds ([`found`]).
///
/// SOURCE: the owner's word, 2026-12-14;
/// HW_S31_CALIBRATION_LEVEL_FIELDS_20261214: on both boards the four
/// registers held `auxiliary_32` whenever the level was made.
fn expected(registration: u8, vendor: &[Step]) -> Vec<Step> {
    use oer_soc_espressif_esp32s31_hal::analog_i2c::bbtop::bluetooth_tx_filter_capacitor_2::BLUETOOTH_TX_FILTER_CAPACITOR_2 as HIGH;
    let first_write = vendor
        .iter()
        .position(
            |step| matches!(step, Step::Command(command) if command.direction == ReadWrite::Write),
        )
        .unwrap_or(vendor.len());
    // The capture: from the first host selection (the second step) to the
    // one that selects the first write (kept): the two reads' selections,
    // masks and commands, and the read of the selection after them.
    let capture = 1..first_write.saturating_sub(1);
    let last = |register| {
        vendor
            .iter()
            .rposition(|step| command_to(step, ReadWrite::Write, register))
    };
    let lows = LOWS.map(last);
    let highs = HIGHS.map(last);
    vendor
        .iter()
        .enumerate()
        .filter(|(at, _)| !capture.contains(at))
        .map(|(at, step)| match step {
            Step::Command(command) if lows.contains(&Some(at)) => Step::Command(Command {
                byte: registration,
                ..*command
            }),
            Step::Command(command) if highs.contains(&Some(at)) => Step::Command(Command {
                byte: HIGH.value_in(registration).apply(command.byte),
                ..*command
            }),
            _ => *step,
        })
        .collect()
}
