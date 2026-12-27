//! The pair of `hal_init_tx_pwr`: the powers by which the MAC answers alone, of the channel that it
//! was moved to, against ours (`OpenMac::set_powers`) with the MAC's release that follows it
//! (`OpenMac::resume`), as the port's run makes them (`RunQuiet::resume`).
//!
//! The steps of the powers are the vendor's exactly; the difference is their place beside the
//! release. The PHY's powers are the pair's own code ([`super::mac_start::OUTSIDE`]), and the ROM's
//! table of the MAC's functions is filled first ([`super::MAC_INSTALLER`]).

use oer_analysis_journal_run::planes::Mark;
use oer_portable_machine_model::{Access, Direction, JournalLog, Region, Width};
use oer_portable_values_address_space::Offset;
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::client::OpenMac;
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::registers::journal::with_mac_parts;
use oer_soc_espressif_esp32s31_hal::radio::phy::registers::journal::RadioMemories;
use oer_soc_espressif_esp32s31_testing_models::regions;

use super::{Devices, Made, Pair, Start, Step, Structures};

/// The pair's one case: a MAC asked to stop, every bit of its words set.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Quiet;

const CASES: [Quiet; 1] = [Quiet];

/// The pair.
pub const PAIR: Pair<Quiet> = Pair {
    name: "move-powers",
    vendor: "hal_init_tx_pwr",
    ours: "oer_soc_espressif_esp32s31_hal::radio::ieee80211::client::OpenMac::set_powers",
    start: Start::MacInstalled,
    first: None,
    arguments: |_| Vec::new(),
    structures: Some(Structures {
        given: |_| super::mac_start::operating_system(),
        left: |_| Vec::new(),
    }),
    pointers: &super::mac_start::OPERATING_SYSTEM,
    data: &[],
    stack: |_| super::Unwritten::Refused,
    answers: super::Answers::Left,
    cases: &CASES,
    fill: u32::MAX,
    models: super::mac_quiet::models,
    run_ours,
    answered: &[],
    differences: &["the MAC is let go behind its powers, where the vendor lets it go before them"],
    expected: super::Expected::Call(expected),
};

fn run_ours<'c>(
    _case: Quiet,
    _: &crate::ours::Counting<'c, Devices>,
    log: &'c JournalLog<Devices, Mark>,
    memories: RadioMemories,
) -> Result<Made, String> {
    with_mac_parts(log, memories, |parts| {
        let mut open = OpenMac::for_journal(parts.access);
        open.set_powers(&super::mac_start::powers());
        open.resume();
        // Before the MAC is let go, which stops its timers.
        Made::accesses(log)
    })
    .map_err(|error| format!("{error:?}"))
}

/// How ours differs from the vendor's `hal_init_tx_pwr`, computed from the vendor's steps:
///
/// 1. **The MAC is let go behind its powers.** The vendor's `chm_phy_change_channel` calls
///    `ic_mac_init` behind the PHY's channel and `hal_init_tx_pwr` behind that, so between the two
///    its MAC may answer a frame by the last channel's powers. Ours has them in its words first. The
///    release's steps are read and not run here: `hal_mac_init`'s of a MAC that saves no power.
///    SOURCE: `BLOB_LIBPP_MAC_CHANNEL_SWITCH`; Blobray's calls of `chm_phy_change_channel` on
///    `pin:esp32s31/libnet80211`, `ic_mac_init` at `+0x3a` and `hal_init_tx_pwr` at `+0x42`; the
///    owner's word, 2026-12-24.
fn expected(vendor: &[Step]) -> Vec<Step> {
    let mut steps = vendor.to_vec();
    steps.extend(changed(regions::wifi_mac::REGION, CONTROL, !STOP_REQUEST));
    steps.extend(changed(
        MODEM_PWR,
        REGDMA_CONTROL,
        !LINK | WITHOUT_POWER_SAVE,
    ));
    steps
}

const MODEM_PWR: Region = oer_soc_espressif_esp32s31_testing_models::regions::modem_pwr::REGION;
/// The MAC's control word and its stop request; the REGDMA's control word, the link that it goes by
/// and that of a MAC which saves no power.
const CONTROL: Offset = Offset::new(0xcac);
const STOP_REQUEST: u32 = 0x00ff_1000;
const REGDMA_CONTROL: Offset = Offset::new(0x83c);
const LINK: u32 = 0xf << 17;
const WITHOUT_POWER_SAVE: u32 = 4 << 17;

/// The change of the word at `offset`, every bit of it set, to `written`.
fn changed(region: Region, offset: Offset, written: u32) -> [Step; 2] {
    [(Direction::Read, u32::MAX), (Direction::Write, written)].map(|(direction, value)| {
        Step::Access(Access {
            region,
            offset,
            width: Width::Word,
            direction,
            value,
        })
    })
}
