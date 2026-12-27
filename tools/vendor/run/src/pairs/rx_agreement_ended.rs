//! The pair of `hal_agreement_del_rx_ba`: a receive agreement of a station taken out of its entry,
//! against ours (`writes::end_agreement`).

use oer_analysis_journal_run::planes::Mark;
use oer_analysis_riscv_execute::Reg;
use oer_ip_espressif_wifi_mac_block::registers::he_buffer_status_control as status;
use oer_portable_machine_model::JournalLog;
use oer_portable_values_bounded::Index;
use oer_protocols_ieee80211_contracts_lower_mac::{AgreementAt, VifRole};
use oer_protocols_ieee80211_wire::qos::Tid;
use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::writes;
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::mac::WifiMacHal;
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::registers::journal::with_mac;
use oer_soc_espressif_esp32s31_hal::radio::phy::registers::journal::RadioMemories;

use super::rx_agreement_added::{counts, stores_behind_reads};
use super::{Devices, Made, Pair, Start, Step, Structures};

/// The agreement of TID 5 in an entry, the first and the last.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Entry(u8);

/// The pair.
pub const PAIR: Pair<Entry> = Pair {
    name: "rx-agreement-ended",
    vendor: "hal_agreement_del_rx_ba",
    ours: "oer_soc_espressif_esp32s31_drivers_radio_ieee80211::writes::end_agreement",
    start: Start::Mac,
    first: None,
    arguments: |Entry(entry)| vec![(Reg::A0, entry.into())],
    // The vendor's log, which returns.
    structures: Some(Structures {
        given: |_| super::mac_start::operating_system(),
        left: |_| Vec::new(),
    }),
    pointers: &[],
    data: &[],
    stack: |_| super::Unwritten::Refused,
    answers: super::Answers::Left,
    cases: &[Entry(0), Entry(7)],
    fill: u32::MAX,
    models: super::mac_quiet::models,
    run_ours,
    answered: &[],
    differences: &[
        "the MAC counts the TID no more, before the entry goes",
        "every store follows a read of its word",
        "nothing is read for a log",
    ],
    expected: super::Expected::Call(expected),
};

fn run_ours<'c>(
    Entry(entry): Entry,
    _counter: &crate::ours::Counting<'c, Devices>,
    log: &'c JournalLog<Devices, Mark>,
    memories: RadioMemories,
) -> Result<Made, String> {
    let at = AgreementAt::at(Index::<8>::try_from_byte(entry).ok_or("the bank has the entry")?);
    with_mac(log, memories, |registers| {
        let mut mac = WifiMacHal::over(registers);
        writes::end_agreement(&mut mac, VifRole::Station, at, Tid::constant::<5>());
    })
    .map_err(|error| format!("{error:?}"))?;
    Ok(Made::accesses(log))
}

/// How ours differs from the vendor's `hal_agreement_del_rx_ba`, computed from the vendor's steps:
///
/// 1. **The MAC counts the TID no more, before the entry goes**: the steps of the vendor's
///    `hal_he_clr_tid_bitmap`, which he calls at the end of the agreement by which the station transmits
///    and not of this one. Ours counts a TID for the agreement by which it receives, on an HE link and
///    on an HT one (the pair `rx-agreement-added` has the reason), and so ends it here. This item comes
///    from our decision. SOURCE: Blobray `callers` of `hal_he_clr_tid_bitmap` on
///    `pin:esp32s31/libnet80211` and `libpp`, whose one is `ht_recv_action_ba_delba` behind
///    `ampdu_tx_stop`; the owner's word, 2026-12-27.
/// 2. **Every store follows a read of its word**, where the vendor stores the bitmaps and the last
///    control word whole. A read of these changes nothing.
/// 3. **Nothing is read for a log**, which the vendor does before his first store.
///
/// SOURCE: Blobray `function-records` of `hal_agreement_del_rx_ba` on `pin:esp32s31/libpp`.
fn expected(vendor: &[Step]) -> Vec<Step> {
    let mut expected = counts(PAIR.fill, 0, status::TRIGGER_BASED_TID_5_ENABLED_MASK).to_vec();
    expected.extend(stores_behind_reads(vendor, PAIR.fill));
    expected
}
