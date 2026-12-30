//! The pair of `phy_dis_hw_set_freq_new`: the library's switch of the hardware
//! frequency control off against ours (`disable_hardware_frequency`), from the same
//! models.

use oer_analysis_journal_run::planes::Mark;
use oer_analysis_riscv_execute::Reg;
use oer_ip_espressif_fe_model::pbus::PbusScript;
use oer_portable_machine_model::JournalLog;
use oer_portable_machine_model::host_idle::HostIdle;
use oer_portable_machine_model::offset;
use oer_portable_values_address_space::Offset;
use oer_soc_espressif_esp32s31_drivers_radio_phy::disable_hardware_frequency;
use oer_soc_espressif_esp32s31_drivers_radio_phy::hooked::with_sensed_hardware;
use oer_soc_espressif_esp32s31_ip_modem_syscon_model::WifiBaseband;
use oer_soc_espressif_esp32s31_testing_models::phy::devices::PhyDevices;

use super::left_out::{Gone, left_out};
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
    starts: super::Starts::ZerosAndOnes,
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
        super::written(),
    )
}

/// Ours: the whole procedure.
fn run_ours<'c>(
    _case: Off,
    counter: &crate::ours::Counting<'c, Devices>,
    log: &'c JournalLog<Devices, Mark>,
) -> Result<super::Made, String> {
    with_sensed_hardware(log, |hardware| {
        disable_hardware_frequency(counter, hardware);
    });
    Ok(super::Made::accesses(log))
}

/// The MAC's local-time counter in its block (`modem_pwr`).
/// SOURCE: BLOB_LIBPP_MAC_LOCAL_TIME.
pub(super) const MAC_LOCAL_TIME: Offset =
    offset!(oer_ip_espressif_modem_pwr_block::registers::counter::OFFSET);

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
    left_out(vendor, &GONE)
}

/// The vendor's steps that ours leaves out: the one read of the counter.
pub(super) const GONE: [Gone; 1] = [Gone::Read((
    oer_soc_espressif_esp32s31_testing_models::regions::modem_pwr::REGION,
    MAC_LOCAL_TIME,
))];
