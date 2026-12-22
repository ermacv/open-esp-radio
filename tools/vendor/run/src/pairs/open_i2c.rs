//! The pair of `phy_open_i2c_xpd_new`: the library's opening of the analog
//! bus's power against ours (`open_i2c_xpd_with_hal`), from the same models.

use oer_portable_address_space::Offset;
use oer_soc_espressif_esp32s31_drivers_radio_phy::{
    open_i2c_power, open_i2c_xpd,
    record::{PhyRecord, WaitSite},
};
use oer_soc_espressif_esp32s31_hal::radio::phy::registers::journal::RadioMemories;
use oer_soc_espressif_esp32s31_hal::radio::phy::registers::journal::with_sensed_hardware;
use oer_soc_espressif_esp32s31_hal::radio::phy::registers::journal::words;
use oer_soc_espressif_esp32s31_testing_models::analog_bus::AnalogAsWritten;
use oer_soc_espressif_esp32s31_testing_models::analog_bus::AnalogMaster;
use oer_soc_espressif_esp32s31_testing_models::analog_bus::HostScript;
use oer_soc_espressif_esp32s31_testing_models::host_idle::HostIdle;
use oer_soc_espressif_esp32s31_testing_models::phy::devices::PhyDevices;
use oer_soc_espressif_esp32s31_testing_models::phy::pbus::PbusScript;
use oer_soc_espressif_esp32s31_testing_models::phy::pbus::WifiBaseband;
use oer_tools_analysis_journal_run::planes::Mark;
use oer_tools_analysis_riscv_execute::Reg;
use oer_tools_test_journal::{AsWritten, Direction, JournalLog};

use super::{Devices, Pair, Start, Step};

/// Which call of the vendor's `phy_open_i2c_xpd_new` a case makes: ours is
/// the procedure that call stands for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OpenI2c {
    /// `phy_open_i2c_xpd_new(true)`, the registration's: ours
    /// `open_i2c_xpd`, the pre-delay registers, the 100 µs, then the power.
    WithDelay,
    /// `phy_open_i2c_xpd_new(false)`, the wake's: ours `open_i2c_power`.
    PowerOnly,
}

/// The pair's cases: the vendor's argument.
const CASES: [OpenI2c; 2] = [OpenI2c::WithDelay, OpenI2c::PowerOnly];

/// The pair.
pub const PAIR: Pair<OpenI2c> = Pair {
    name: "open-i2c-xpd",
    vendor: "phy_open_i2c_xpd_new",
    ours: "oer_soc_espressif_esp32s31_drivers_radio_phy::{open_i2c_xpd, open_i2c_power}",
    start: Start::InLibrary,
    arguments,
    structures: None,
    pointers: &[],
    answers: super::Answers::Left,
    cases: &CASES,
    fill: 0,
    models,
    run_ours,
    answered: &[],
    differences: &[
        "the baseband I2C tie's release writes nothing",
        "the tie's set writes its trigger without a read",
        "the peripheral (SAR) analog I2C's power and reset are the sensor's",
        "the SDM poll counts its samples, not the MAC's time",
    ],
    expected,
};

/// The vendor's argument: `true` for the registration's call.
fn arguments(case: OpenI2c) -> Vec<(Reg, u32)> {
    vec![(
        Reg::A0,
        match case {
            OpenI2c::WithDelay => 1,
            OpenI2c::PowerOnly => 0,
        },
    )]
}

/// The models: every analog register reads the SDM's stable value until
/// written, so that both sides' polls of it end at their first sample; the
/// hosts idle.
fn models(_case: OpenI2c) -> Devices {
    PhyDevices::with_analog(
        PbusScript::Idle(HostIdle::AtFirstRead),
        WifiBaseband::Enabled,
        AnalogMaster::new(
            HostScript::Idle(HostIdle::AtFirstRead),
            AnalogAsWritten::new(
                oer_soc_espressif_esp32s31_drivers_radio_phy::PHY_I2C_SDM_STABLE_VALUE,
            ),
        ),
        AsWritten,
    )
}

/// Ours: the opening over a fresh state, and how it ended.
fn run_ours<'c>(
    case: OpenI2c,
    counter: &crate::ours::Counting<'c, Devices>,
    log: &'c JournalLog<Devices, Mark>,
    memories: RadioMemories,
) -> Result<super::Made, String> {
    let mut record = PhyRecord::CLEAN;
    with_sensed_hardware(log, memories, |hardware| {
        let ended = match case {
            OpenI2c::WithDelay => crate::ours::to_end(
                open_i2c_xpd::<_>(counter, hardware, &mut record, WaitSite::ColdOpenI2c),
                crate::registration::POLLS,
            ),
            OpenI2c::PowerOnly => Some(open_i2c_power::<_>(
                counter,
                hardware,
                &mut record,
                WaitSite::WakeOpenI2c,
            )),
        };
        match ended {
            Some(Ok(_)) => Ok(()),
            Some(Err(fault)) => Err(format!("{fault:?}")),
            None => Err("did not end".to_owned()),
        }
    })
    .map_err(|error| format!("{error:?}"))
    .and_then(|ended| ended)
    .map(|()| super::Made::accesses(log))
}

/// Whether `step` is an access to `offset` of the PMU.
fn of_pmu(step: &Step, offset: Offset) -> Option<Direction> {
    match step {
        Step::Access(access) if access.region.name() == "pmu" && access.offset == offset => {
            Some(access.direction)
        }
        _ => None,
    }
}

/// Whether `step` reads the MAC's local time (`modem_pwr`).
fn reads_mac_time(step: &Step) -> bool {
    matches!(step, Step::Access(access) if access.region.name() == "modem_pwr")
}

/// How ours differs from the vendor's `phy_open_i2c_xpd_new`, computed from
/// the vendor's steps: the vendor's, but
///
/// 1. **the tie's release writes nothing.** Before its delay the vendor
///    reads `IMM_HP_CK_POWER_0` and writes it with the baseband I2C tie
///    (bit 28) zero; ours writes nothing there, the tie being a write
///    trigger. SOURCE: HW_S31_PMU_TIE_BB_I2C_READS_ZERO_20261212; the
///    owner's word, 2026-12-13 (oer-notes `tasks/671`, block 1). Every
///    access to the word before the vendor's first hold is dropped.
/// 2. **The tie's set writes its trigger without a read.** After its delay
///    the vendor reads the word before it writes the tie set; ours writes
///    the trigger alone. SOURCE: as 1. The reads of the word after the hold
///    are dropped, its write kept.
/// 3. **The peripheral (SAR) analog I2C's power and reset are the
///    temperature sensor's.** The vendor reads `ANA_PERI_PWR_CTRL` and,
///    where it finds them off, powers the SAR's I2C and pulses its reset;
///    ours neither reads nor writes the word: the sensor's owner powers it
///    before a registration (the owner's word, 2026-12-14, oer-notes
///    `tasks/681`). Every access to the word is dropped.
/// 4. **The SDM poll counts its samples.** The vendor reads the MAC's
///    microsecond counter for the poll's deadline (`phy_wait_i2c_sdm_stable`,
///    9 999 µs); ours bounds the poll by its count of samples
///    (`SDM_SAMPLES`, at least that time in holds): the MAC's clock is not
///    the PHY's to read. The owner's word, 2026-12-14 (oer-notes
///    `tasks/681`, "The SDM poll's bound: the departure accepted"). Every
///    read of the counter is dropped.
fn expected(_case: OpenI2c, vendor: &[Step]) -> Vec<Step> {
    let tie = words::BB_I2C_TIE.offset;
    let sar = words::SAR_POWER_WORD.offset;
    let first_hold = vendor
        .iter()
        .position(|step| matches!(step, Step::Time(_)))
        .unwrap_or(0);
    vendor
        .iter()
        .enumerate()
        .filter(|(at, step)| match of_pmu(step, tie) {
            Some(_) if *at < first_hold => false,
            Some(Direction::Read) => false,
            Some(Direction::Write) => true,
            None => of_pmu(step, sar).is_none() && !reads_mac_time(step),
        })
        .map(|(_, step)| *step)
        .collect()
}
