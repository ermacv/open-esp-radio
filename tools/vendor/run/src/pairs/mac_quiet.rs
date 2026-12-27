//! The pair of `hal_mac_deinit`: the MAC asked to stop around a move of the
//! channel, against ours (the unit's `Open::quiet`), which the port's run calls.
//!
//! The way back, `ic_mac_init` against `OpenMac::resume`, is the vendor's
//! exactly and has no pair.

use oer_analysis_journal_run::planes::Mark;
use oer_analysis_journal_run::run::Answered;
use oer_portable_machine_model::{AsWritten, Direction, JournalLog};
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::client::OpenMac;
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::registers::journal::with_mac_parts;
use oer_soc_espressif_esp32s31_hal::radio::phy::registers::journal::RadioMemories;
use oer_soc_espressif_esp32s31_testing_models::host_idle::HostIdle;
use oer_soc_espressif_esp32s31_testing_models::phy::devices::PhyDevices;
use oer_soc_espressif_esp32s31_testing_models::phy::pbus::{PbusScript, WifiBaseband};

use super::{Devices, Made, Pair, Start, Step};

/// The pair's one case: a MAC idle at the first read after its request.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Idle;

const CASES: [Idle; 1] = [Idle];

/// The pair.
pub const PAIR: Pair<Idle> = Pair {
    name: "mac-quiet",
    vendor: "hal_mac_deinit",
    ours: "oer_ip_espressif_wifi_mac_block::Open::quiet",
    start: Start::Mac,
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
    // No target wake time runs: ours has none.
    answered: &[("pm_is_twt_start", Answered::By(0))],
    differences: &[
        "the activity is not read before the request",
        "the poll of the activity has a bound",
    ],
    expected: super::Expected::Call(expected),
};

/// The models: no device answers for the MAC, whose words are as written.
pub(super) fn models<C>(_case: C) -> Devices {
    PhyDevices::new(
        PbusScript::Idle(HostIdle::AtFirstRead),
        WifiBaseband::Enabled,
        AsWritten,
    )
}

fn run_ours<'c>(
    _case: Idle,
    counter: &crate::ours::Counting<'c, Devices>,
    log: &'c JournalLog<Devices, Mark>,
    memories: RadioMemories,
) -> Result<Made, String> {
    with_mac_parts(log, memories, |parts| {
        let mut open = OpenMac::for_journal(parts.access);
        open.mac_mut()
            .quiet(counter)
            .map_err(|busy| format!("{busy:?}"))?;
        // Before the MAC is let go, which stops its timers.
        Ok(Made::accesses(log))
    })
    .map_err(|error| format!("{error:?}"))?
}

/// How ours differs from the vendor's `hal_mac_deinit`, computed from the
/// vendor's steps:
///
/// 1. **The activity is not read before the request.** The vendor's first two
///    reads of `CONTROL` go to two counters of its own
///    (`g_mac_deinit_rxing`, `g_mac_deinit_txing`), which decide nothing.
///    SOURCE: Blobray `function-records` of `hal_mac_deinit` on
///    `pin:esp32s31/libpp`: the reads at `+0x1c` and `+0x28`.
/// 2. **The poll of the activity has a bound.** The vendor's has none; ours
///    ends after 20 µs and tells its owner. A step's bound is compared only
///    where both sides state one, so the steps are the same. SOURCE:
///    `HW_WIFIMAC_STOP_THEN_WALKER_EDGE_20261119`, the activity idle 0.5 to
///    3 µs after the request.
fn expected(vendor: &[Step]) -> Vec<Step> {
    let counted = vendor
        .iter()
        .take(2)
        .take_while(
            |step| matches!(step, Step::Access(access) if access.direction == Direction::Read),
        )
        .count();
    vendor.get(counted..).unwrap_or_default().to_vec()
}
