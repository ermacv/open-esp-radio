//! The pair of `phy_txdc_cal_pwdet_init`: the library's TX DC through the
//! power detector against ours, as a frame: the vendor's function runs
//! with every call it makes answered, ours is its fields' level
//! (`TxDcPwdetFields`) set up and taken down around the one access of the
//! vendor's own between the edges, from the same models.

use oer_analysis_journal_run::planes::Mark;
use oer_analysis_journal_run::run::Answered;
use oer_analysis_riscv_execute::Reg;
use oer_ip_espressif_fe_block::registers::{power_detector_control, power_detector_table_1};
use oer_ip_espressif_fe_model::pbus::PbusScript;
use oer_portable_machine_model::host_idle::HostIdle;
use oer_portable_machine_model::offset;
use oer_portable_machine_model::{Direction, JournalLog, RawAccess};
use oer_portable_values_address_space::Offset;
use oer_soc_espressif_esp32s31_drivers_radio_phy::hooked::with_sensed_hardware;
use oer_soc_espressif_esp32s31_drivers_radio_phy::registers::front_end_baseband;
use oer_soc_espressif_esp32s31_drivers_radio_phy::{TxDcPwdetFields, within};
use oer_soc_espressif_esp32s31_ip_modem_syscon_model::WifiBaseband;
use oer_soc_espressif_esp32s31_testing_models::phy::devices::PhyDevices;

use super::left_out::{Gone, left_out};
use super::{Devices, Pair, Start, Step};

/// Which call of the vendor's a case makes: ours is the level the call
/// stands for, in the mode it names.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Use {
    /// `phy_bb_init`'s call, `(1, 0, 0)`: Wi-Fi's.
    Registration,
    /// `phy_bt_tx_gain_init`'s call, `(1, 0, 1)`: Bluetooth's.
    Bluetooth,
}

const CASES: [Use; 2] = [Use::Registration, Use::Bluetooth];

/// The pair.
pub const PAIR: Pair<Use> = Pair {
    name: "txdc-pwdet",
    vendor: "phy_txdc_cal_pwdet_init",
    ours: "oer_soc_espressif_esp32s31_drivers_radio_phy::{TxDcPwdetFields, within}",
    start: Start::InLibrary,
    first: None,
    arguments,
    structures: None,
    pointers: &[],
    data: &[],
    stack: |_| super::Unwritten::Refused,
    answers: super::Answers::Left,
    cases: &CASES,
    starts: super::Starts::ZerosAndOnes,
    models,
    run_ours,
    answered: &CALLEES,
    differences: &[
        "the two fields are not read at the entry",
        "the exit writes the registration's values in place of the read ones",
    ],
    expected: super::Expected::Call(expected),
};

/// Every function `phy_txdc_cal_pwdet_init` calls, answered: the pair is
/// the level's frame, the function's own accesses; what it calls (the
/// forces, the tone, the search `phy_txdc_cal_pwdet_new`) is the procedure
/// between the frame's edges, the same on both sides and not the pair's
/// subject. SOURCE: Blobray `function-records --function
/// phy_txdc_cal_pwdet_init` over `pin:esp32s31/libphy` (its call
/// relocations).
const CALLEES: [(&str, Answered); 15] = [
    ("phy_set_txclk_en", Answered::By(0)),
    ("phy_en_pwdet", Answered::By(0)),
    ("phy_pbus_debugmode", Answered::By(0)),
    ("phy_pbus_xpd_tx_off", Answered::By(0)),
    ("phy_pbus_xpd_rx_off", Answered::By(0)),
    ("phy_start_tx_tone_step_new", Answered::By(0)),
    ("ets_delay_us", Answered::By(0)),
    ("phy_pbus_xpd_tx_on", Answered::By(0)),
    ("phy_pbus_rd", Answered::By(0)),
    ("phy_pbus_force_test", Answered::By(0)),
    ("phy_bt_index_to_bb", Answered::By(0)),
    ("phy_txdc_cal_pwdet_new", Answered::By(0)),
    ("phy_pbus_set_dco", Answered::By(0)),
    ("phy_pbus_workmode", Answered::By(0)),
    ("phy_index_to_txbbgain", Answered::By(0)),
];

/// The vendor's arguments, as its callers pass them. SOURCE: Blobray
/// `call-arguments --symbol phy_txdc_cal_pwdet_init` over
/// `pin:esp32s31/rom` and `pin:esp32s31/libphy`: `phy_bb_init` +0x88
/// `(1, 0, 0)`, `phy_bt_tx_gain_init` +0x48 `(1, 0, 1)`.
fn arguments(case: Use) -> Vec<(Reg, u32)> {
    let a2 = match case {
        Use::Registration => 0,
        Use::Bluetooth => 1,
    };
    vec![(Reg::A0, 1), (Reg::A1, 0), (Reg::constant::<12>(), a2)]
}

/// The models: every word as written from zero, the hosts idle.
fn models(_case: Use) -> Devices {
    PhyDevices::new(
        PbusScript::Idle(HostIdle::AtFirstRead),
        WifiBaseband::Enabled,
        super::written(),
    )
}

/// Ours: the fields' level set up and taken down around the one access
/// of the vendor's own between its frame's edges, the SAR's mode
/// (`configure_txdc_sar`); the procedure between them is answered on the
/// vendor's side and absent on ours. How it ended.
fn run_ours<'c>(
    _case: Use,
    _counter: &crate::ours::Counting<'c, Devices>,
    log: &'c JournalLog<Devices, Mark>,
) -> Result<super::Made, String> {
    with_sensed_hardware(log, |hardware| {
        within(TxDcPwdetFields::new(hardware), |level| {
            front_end_baseband(level.registers()).configure_txdc_power_detector_sar();
            Ok::<(), oer_soc_espressif_esp32s31_drivers_radio_phy::fault::PhyFault>(())
        })
        .map_err(|fault| format!("{fault:?}"))
    })
    .map(|()| super::Made::accesses(log))
}

/// Whether `step` accesses `fe` at `offset` in `direction`.
fn of_fe(step: &Step, offset: Offset, direction: Direction) -> bool {
    matches!(step, Step::Access(access)
        if access.region == oer_soc_espressif_esp32s31_testing_models::regions::fe::REGION && access.offset == offset && access.direction == direction)
}

/// The words of the detector's table and of its control.
const TABLE_WORD: Offset = offset!(power_detector_table_1::OFFSET);
const CONTROL_WORD: Offset = offset!(power_detector_control::OFFSET);

/// The vendor's two reads at the entry, which ours leaves out.
pub(super) const KEPT: [Gone; 2] = {
    let fe = oer_soc_espressif_esp32s31_testing_models::regions::fe::REGION;
    [Gone::Read((fe, TABLE_WORD)), Gone::Read((fe, CONTROL_WORD))]
};

/// How ours differs from the vendor's `phy_txdc_cal_pwdet_init`, computed
/// from the vendor's steps (its frame: what its callees do is answered):
/// the vendor's, but
///
/// 1. **the two fields are not read at the entry.** The vendor's first two
///    steps read `POWER_DETECTOR_TABLE_1` (`fe+0x814`) and
///    `POWER_DETECTOR_CONTROL` (`fe+0x808`) to keep bits 7:0 and 11:4;
///    ours reads nothing to keep. Those two reads are dropped.
/// 2. **the exit writes the registration's values in place of the read
///    ones.** The vendor's last write of each word puts back what it read;
///    ours writes the values the registration's `phy_pwdet_reg_init`
///    leaves there, 0x64 in bits 7:0 of `fe+0x814` and 0x50 in bits 11:4
///    of `fe+0x808` (`power_detector::POWER_DETECTOR_REGISTRATION_TABLE`,
///    `_CALIBRATION`), the rest of each word as the vendor writes it.
///
/// SOURCE: the owner's word, 2026-12-14;
/// HW_S31_CALIBRATION_LEVEL_FIELDS_20261214: on both boards, at every level,
/// the fields held 0x64 and 0x50 when the level was made. From this pair's
/// start (every word zero) the vendor writes back zero, so the difference is
/// seen.
fn expected(vendor: &[Step]) -> Vec<Step> {
    use oer_ip_espressif_fe_block::power_detector::{
        POWER_DETECTOR_REGISTRATION_CALIBRATION as CALIBRATION,
        POWER_DETECTOR_REGISTRATION_TABLE as TABLE,
    };
    let vendor = left_out(vendor, &KEPT);
    let last = |offset| {
        vendor
            .iter()
            .rposition(|step| of_fe(step, offset, Direction::Write))
    };
    let (table_at, control_at) = (last(TABLE_WORD), last(CONTROL_WORD));
    vendor
        .iter()
        .enumerate()
        .map(|(at, step)| match step {
            Step::Access(access) if Some(at) == table_at => Step::Access(RawAccess {
                value: (access.value & !power_detector_table_1::BITS_0_7_OPAQUE_MASK)
                    | u32::from(TABLE),
                ..*access
            }),
            Step::Access(access) if Some(at) == control_at => Step::Access(RawAccess {
                value: (access.value & !power_detector_control::BITS_4_11_OPAQUE_MASK)
                    | (u32::from(CALIBRATION) << power_detector_control::BITS_4_11_OPAQUE_START),
                ..*access
            }),
            _ => *step,
        })
        .collect()
}
