//! The pair of `phy_dis_hw_set_freq_new`: the library's switch of the hardware
//! frequency control off against ours (`disable_hardware_frequency`), from the same
//! models.

use oer_analysis_journal_run::planes::Mark;
use oer_analysis_riscv_execute::Reg;
use oer_portable_machine_model::{AsWritten, Direction, JournalLog};
use oer_portable_values_address_space::Offset;
use oer_soc_espressif_esp32s31_drivers_radio_phy::disable_hardware_frequency;
use oer_soc_espressif_esp32s31_hal::radio::phy::registers::journal::RadioMemories;
use oer_soc_espressif_esp32s31_hal::radio::phy::registers::journal::with_sensed_hardware;
use oer_soc_espressif_esp32s31_testing_models::host_idle::HostIdle;
use oer_soc_espressif_esp32s31_testing_models::phy::devices::PhyDevices;
use oer_soc_espressif_esp32s31_testing_models::phy::pbus::PbusScript;
use oer_soc_espressif_esp32s31_testing_models::phy::pbus::WifiBaseband;

use super::{Devices, Pair, Start, Step};

/// The one call: the function takes no argument.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Off;

/// The pair.
pub const PAIR: Pair<Off> = Pair {
    name: "dis-hw-set-freq",
    vendor: "phy_dis_hw_set_freq_new",
    ours: "oer_soc_espressif_esp32s31_drivers_radio_phy::disable_hardware_frequency",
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
    differences: &["the MAC's microsecond counter is not read"],
    expected: super::Expected::Call(expected),
};

fn arguments(_case: Off) -> Vec<(Reg, u32)> {
    Vec::new()
}

/// The models: every word as written from zero, the hosts idle.
fn models(_case: Off) -> Devices {
    PhyDevices::new(
        PbusScript::Idle(HostIdle::AtFirstRead),
        WifiBaseband::Enabled,
        AsWritten,
    )
}

/// Ours: the whole procedure.
fn run_ours<'c>(
    _case: Off,
    counter: &crate::ours::Counting<'c, Devices>,
    log: &'c JournalLog<Devices, Mark>,
    memories: RadioMemories,
) -> Result<super::Made, String> {
    with_sensed_hardware(log, memories, |hardware| {
        disable_hardware_frequency(counter, hardware);
    })
    .map_err(|error| format!("{error:?}"))
    .map(|()| super::Made::accesses(log))
}

/// The MAC's local-time counter in its block (`modem_pwr`).
/// SOURCE: BLOB_LIBPP_MAC_LOCAL_TIME.
pub(super) const MAC_LOCAL_TIME: Offset = Offset::new(0x800);

/// How ours differs from the vendor's `phy_dis_hw_set_freq_new`, computed from the
/// vendor's steps: the vendor's, but
///
/// 1. **the MAC's microsecond counter is not read.** After its 2 µs the vendor reads
///    the counter and drops the value; the MAC's clock is not the PHY's to read. That
///    read is dropped. SOURCE: Blobray `function-records --function
///    phy_dis_hw_set_freq_new` over `pin:esp32s31/libphy` (the loaded register is
///    loaded again by the next instruction); the owner's word, 2026-12-14.
///
/// The read of the frequency memory's number word that follows, whose value the vendor
/// drops too, is kept.
fn expected(vendor: &[Step]) -> Vec<Step> {
    vendor
        .iter()
        .filter(|step| {
            !matches!(step, Step::Access(access)
                if access.region.name() == "modem_pwr"
                    && access.offset == MAC_LOCAL_TIME
                    && access.direction == Direction::Read)
        })
        .copied()
        .collect()
}
