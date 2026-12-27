//! The pair of the end of a station's receive rule: the vendor's `ic_set_rx_policy` and
//! `ic_set_rx_policy_ubssid_check`, as case two of its `wifi_set_rx_policy` calls them, against ours
//! (`LinkWrites::end_receive`).
//!
//! `wifi_set_rx_policy` itself is of another library, which the image has not: its two calls and their
//! arguments are read and not run. SOURCE: `libnet80211[ieee80211_supplicant.o]::wifi_set_rx_policy`,
//! case two.

use oer_analysis_journal_run::planes::Mark;
use oer_analysis_riscv_execute::Reg;
use oer_ip_espressif_wifi_mac_block::registers::dictionaries::Interface;
use oer_portable_machine_model::{AsWritten, JournalLog, Unmarked};
use oer_protocols_ieee802_wire::{Eui48, IndividualAddress};
use oer_protocols_ieee80211_contracts_lower_mac::{
    InterfaceProtection, ReceiveRule, Receives, StationReceive, SupportedFilter, VifRole,
};
use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::writes::LinkWrites;
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::registers::journal::with_mac;
use oer_soc_espressif_esp32s31_hal::radio::phy::registers::journal::RadioMemories;

use super::rates::Minted;
use super::{Devices, First, FirstSteps, Made, Pair, Start, Step, interface_end};

/// A station of a network whose data is open.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Ends;

/// The pair.
pub const PAIR: Pair<Ends> = Pair {
    name: "station-rule-end",
    vendor: "ic_set_rx_policy_ubssid_check",
    ours: "oer_soc_espressif_esp32s31_drivers_radio_ieee80211::writes::LinkWrites::end_receive",
    start: Start::Mac,
    first: Some(First {
        vendor: interface_end::PAIR.vendor,
        steps: FirstSteps::Compared,
        // The station's interface: no mode, no control frame and no management frame.
        arguments: |_| vec![(Reg::A0, 0), (Reg::A1, 0), (Reg::A2, 0), (Reg::A3, 0)],
    }),
    arguments: |_| vec![(Reg::A0, 0), (Reg::A1, 0)],
    structures: None,
    pointers: &[],
    data: &[],
    stack: |_| super::Unwritten::Refused,
    answers: super::Answers::Left,
    cases: &[Ends],
    fill: u32::MAX,
    models: super::mac_quiet::models,
    run_ours,
    answered: &[],
    differences: &["the BSSID's words are zeros behind its closed match"],
    expected: super::Expected::Case(|_, vendor| expected(vendor)),
};

fn run_ours<'c>(
    _case: Ends,
    _counter: &crate::ours::Counting<'c, Devices>,
    log: &'c JournalLog<Devices, Mark>,
    memories: RadioMemories,
) -> Result<Made, String> {
    let individual = |octets| IndividualAddress::new(Eui48::new(octets)).ok_or("a station");
    let (own, bssid) = (
        individual([2, 0, 0, 0, 0, 1])?,
        individual([2, 0, 0, 0, 0, 9])?,
    );
    let receives = Receives::Station(StationReceive::Bss {
        bssid,
        filter: SupportedFilter::new(ReceiveRule::BSS_MEMBER).ok_or("the rule of a BSS")?,
    });
    let mut writes = LinkWrites::new();
    // The interface up to its end, over words of its own: what the port keeps of it.
    let mut before = JournalLog::<_, Unmarked>::new(AsWritten);
    let words_before = RadioMemories::new(&mut before, 0);
    with_mac(&before, words_before, |mac| {
        writes.set_receive::<Minted, _>(
            mac,
            VifRole::Station,
            own,
            (receives, InterfaceProtection::Open),
        );
    })
    .map_err(|error| format!("{error:?}"))?;
    with_mac(log, memories, |mac| {
        writes.end_receive(mac, VifRole::Station);
    })
    .map_err(|error| format!("{error:?}"))?;
    Ok(Made::accesses(log))
}

/// How ours differs from the vendor's two calls, computed from their steps: **the BSSID's words are
/// zeros behind its closed match** ([`interface_end::without_bssid`]).
fn expected(vendor: &[Step]) -> Vec<Step> {
    let mut ours = vendor.to_vec();
    ours.extend(interface_end::without_bssid(vendor, Interface::Station));
    ours
}
