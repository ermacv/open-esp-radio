//! The pair of `phy_xpd_rf_new`: the library's power-off of the RF circuits, which its
//! close makes, against ours (`power_off_rf`), from the same models.

use oer_analysis_journal_run::planes::Mark;
use oer_analysis_riscv_execute::Reg;
use oer_ip_espressif_fe_model::pbus::PbusScript;
use oer_portable_machine_model::host_idle::HostIdle;
use oer_portable_machine_model::{Direction, JournalLog};
use oer_soc_espressif_esp32s31_drivers_radio_phy::{power_off_rf, record::PhyRecord};
use oer_soc_espressif_esp32s31_hal::radio::phy::registers::journal::RadioMemories;
use oer_soc_espressif_esp32s31_hal::radio::phy::registers::journal::with_sensed_hardware;
use oer_soc_espressif_esp32s31_hal::radio::phy::registers::journal::words;
use oer_soc_espressif_esp32s31_testing_models::phy::devices::PhyDevices;
use oer_soc_espressif_esp32s31_testing_models::phy::modem::WifiBaseband;

use super::{Devices, Pair, Start, Step};

/// The one call: the function takes no argument.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Off;

/// The pair.
pub const PAIR: Pair<Off> = Pair {
    name: "xpd-rf",
    vendor: "phy_xpd_rf_new",
    ours: "oer_soc_espressif_esp32s31_drivers_radio_phy::power_off_rf",
    start: Start::InLibrary,
    first: None,
    arguments,
    structures: None,
    pointers: &[],
    data: &[],
    stack: |_| super::Unwritten::Refused,
    answers: super::Answers::Left,
    cases: &[Off],
    fill: 0,
    models,
    run_ours,
    answered: &[],
    differences: &["the word of the immediate clock ties is not read before its store"],
    expected: super::Expected::Call(expected),
};

fn arguments(_case: Off) -> Vec<(Reg, u32)> {
    Vec::new()
}

/// The models: every word as written from zero, the baseband enabled, the hosts idle.
fn models(_case: Off) -> Devices {
    PhyDevices::new(
        PbusScript::Idle(HostIdle::AtFirstRead),
        WifiBaseband::Enabled,
        super::written(),
    )
}

/// Ours: the whole procedure.
fn run_ours<'c>(
    _case: Off,
    counter: &crate::ours::Counting<'c, Devices>,
    log: &'c JournalLog<Devices, Mark>,
    memories: RadioMemories,
) -> Result<super::Made, String> {
    let mut record = PhyRecord::CLEAN;
    with_sensed_hardware(log, memories, |hardware| {
        power_off_rf::<_>(counter, hardware, &mut record)
    })
    .map_err(|error| format!("{error:?}"))
    .and_then(|ended| ended.map_err(|fault| format!("{fault:?}")))
    .map(|()| super::Made::accesses(log))
}

/// How ours differs from the vendor's `phy_xpd_rf_new`, computed from the vendor's steps:
/// the vendor's, but
///
/// 1. **the word of the immediate clock ties is not read before its store.** The vendor
///    reads `IMM_HP_CK_POWER_0` and stores it with bit 28 zero; ours stores zero. Every
///    field of the word is a write trigger and the word reads zero, so the stores are the
///    same and the read's value is of no use. That read is dropped. SOURCE:
///    S31_PMU_HEADERS; HW_S31_PMU_TIE_BB_I2C_READS_ZERO_20261212; the owner's word,
///    2026-12-13.
fn expected(vendor: &[Step]) -> Vec<Step> {
    vendor
        .iter()
        .filter(|step| {
            !matches!(step, Step::Access(access)
                if access.region.name() == "pmu"
                    && access.offset == words::BB_I2C_TIE.offset
                    && access.direction == Direction::Read)
        })
        .copied()
        .collect()
}
