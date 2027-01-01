//! The pair of an access point's end, of the two calls that take its last key and its rule: the
//! vendor's `hal_crypto_clr_key_entry` and `ic_set_rx_policy` in the order of its
//! `wifi_softap_stop`, against ours (`LinkWrites::end_receive`, `LinkWrites::remove_key`).
//!
//! `wifi_softap_stop` itself is of another library, which the image has not: its order is read and not
//! run. SOURCE: Blobray `function-records` of
//! `libnet80211[ieee80211_hostap.o]::wifi_softap_stop`, `esp32-wifi-lib` f856b5db: the interface's cipher word,
//! all of its keys, and last the receive rule. Its clients, its queue, its beacon's timer and its TSF
//! are no part of the pair.

use oer_analysis_journal_run::planes::Mark;
use oer_analysis_riscv_execute::Reg;
use oer_ip_espressif_wifi_mac_block::registers::{
    bssid_high, bssid_low, entry_peer_low, interface_control, key_valid_bitmap,
};
use oer_ip_espressif_wifi_mac_model::words;
use oer_portable_machine_model::{Direction, JournalLog, RawAccess, Unmarked, offset};
use oer_portable_values_address_space::Offset;
use oer_portable_values_bounded::Index;
use oer_protocols_ieee802_wire::{Eui48, IndividualAddress};
use oer_protocols_ieee80211_contracts_lower_mac::{
    AccessPointReceive, ChainKey, InterfaceProtection, PairwiseAt, ReceiveRule, Receives,
    SupportedFilter, VifRole,
};
use oer_protocols_ieee80211_contracts_security::Ccmp128Key;
use oer_protocols_ieee80211_wire::security::Spp;
use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::hooked::with_mac;
use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::writes::LinkWrites;
use oer_soc_espressif_esp32s31_testing_models::facts::FromFacts;
use oer_soc_espressif_esp32s31_testing_models::radio::stand;
use oer_soc_espressif_esp32s31_testing_models::regions;

use super::rates::Minted;
use super::{Devices, First, FirstSteps, Made, Pair, Start, Step, access_point_rule, key_end};

/// An access point with the key of its first client.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Ends;

const KEY: ChainKey = ChainKey::Pairwise(PairwiseAt::at(Index::<15>::FIRST));
/// The key's entry, by the port's table.
const ENTRY: u32 = 8;
/// The access point's cipher word.
const CIPHER: Offset = offset!(interface_control::OFFSET + interface_control::STRIDE);
const VALIDITY: Offset = offset!(key_valid_bitmap::OFFSET);
/// Behind the last word of the key table.
const KEYS_END: Offset =
    offset!(entry_peer_low::OFFSET + entry_peer_low::COUNT * entry_peer_low::STRIDE);

/// The pair.
pub const PAIR: Pair<Ends> = Pair {
    name: "interface-end",
    vendor: "ic_set_rx_policy",
    ours: "oer_soc_espressif_esp32s31_drivers_radio_ieee80211::writes::LinkWrites::end_receive",
    start: Start::Mac,
    first: Some(First {
        vendor: key_end::PAIR.vendor,
        steps: FirstSteps::Compared,
        arguments: |_| vec![(Reg::A0, ENTRY)],
    }),
    // The access point's interface: no mode, no control frame and no management frame.
    arguments: |_| vec![(Reg::A0, 1), (Reg::A1, 0), (Reg::A2, 0), (Reg::A3, 0)],
    structures: None,
    pointers: &[],
    data: &[],
    stack: |_| super::Unwritten::Refused,
    answers: super::Answers::Left,
    cases: &[Ends],
    starts: super::Starts::ZerosAndOnes,
    models: super::as_written,
    run_ours,
    answered: &[],
    differences: &[
        "the receive rule ends first, and the keys behind it",
        "the BSSID's words are zeros behind its closed match",
        "what becomes of a sealed frame without a key is the vendor's again",
        "a key's end is the pair `key-end`'s",
    ],
    expected: super::Expected::CaseFrom(|_, fill, vendor| expected(fill, vendor)),
};

fn run_ours<'c>(
    _case: Ends,
    _counter: &crate::ours::Counting<'c, Devices>,
    log: &'c JournalLog<Devices, Mark>,
) -> Result<Made, String> {
    let individual = |octets| IndividualAddress::new(Eui48::new(octets)).ok_or("a station");
    let (own, client) = (
        individual([2, 0, 0, 0, 0, 9])?,
        individual([2, 0, 0, 0, 0, 7])?,
    );
    let receives = Receives::AccessPoint(AccessPointReceive {
        filter: SupportedFilter::new(ReceiveRule::BSS_MEMBER).ok_or("the rule of a BSS")?,
    });
    let mut writes = LinkWrites::new();
    // The interface up to its end, over words of its own: what the port keeps of it.
    let before = JournalLog::<_, Unmarked>::new(FromFacts);
    stand(&before, 0);
    with_mac(&before, |registers| {
        let mac = registers;
        writes.set_receive::<Minted, _>(
            mac,
            VifRole::AccessPoint,
            own,
            (receives, InterfaceProtection::Ccmp128(Spp::NotNegotiated)),
        );
        writes.install_pairwise(
            mac,
            (VifRole::AccessPoint, KEY),
            client,
            &Ccmp128Key::new(&[7; 16]),
        );
    });
    with_mac(log, |registers| {
        let mac = registers;
        writes.end_receive(mac, VifRole::AccessPoint);
        writes.remove_key(mac, VifRole::AccessPoint, KEY);
    });
    Ok(Made::accesses(log))
}

/// How ours differs from the vendor's two calls, computed from their steps:
///
/// 1. **The receive rule ends first, and the keys behind it.** With the vendor's order the MAC still
///    acknowledges a client's sealed frame while its key is gone, and nobody reads that frame. The
///    steps of each call are the vendor's. SOURCE: the owner's word, 2026-12-22.
/// 2. **The BSSID's words are zeros behind its closed match** ([`without_bssid`]).
/// 3. **What becomes of a sealed frame without a key is the vendor's again** behind the rule, as the pair
///    `access-point-rule` says it ([`access_point_rule::keyless`]).
/// 4. **A key's end is ours of the pair `key-end`** ([`key_end::PAIR`]): the MAC's local time behind it,
///    and behind the last key the interface's cipher word, which `wifi_softap_stop` writes before the
///    keys (`hal_crypto_disable`), with the same value.
fn expected(fill: u32, vendor: &[Step]) -> Vec<Step> {
    let of_the_key = |step: &Step| {
        matches!(step, Step::Access(access)
            if access.region == regions::wifi_mac::REGION
                && (access.offset == VALIDITY || (words::KEY_TABLE..KEYS_END).contains(&access.offset)))
    };
    let (key, rule): (Vec<Step>, Vec<Step>) = vendor.iter().copied().partition(of_the_key);
    let mut ours = rule;
    ours.extend(without_bssid(&ours, VifRole::AccessPoint));
    ours.extend(access_point_rule::keyless(
        access_point_rule::Asks::Nothing,
        fill,
    ));
    ours.extend(key_end::expected(fill, &key, CIPHER));
    ours
}

/// What ours adds behind `rule`, the vendor's steps by which the rule of the interface of `role` ends: the words of its
/// BSSID are zeros, as a start finds them, where the vendor leaves the last one. The high word keeps
/// what the rule's end left in its other bits. SOURCE: the owner's word, 2026-12-27.
pub(super) fn without_bssid(rule: &[Step], role: VifRole) -> Vec<Step> {
    // The station's bank is the first and the access point's the second.
    let (low, high) = match role {
        VifRole::Station => (offset!(bssid_low::OFFSET), offset!(bssid_high::OFFSET)),
        VifRole::AccessPoint => (
            offset!(bssid_low::OFFSET + bssid_low::STRIDE),
            offset!(bssid_high::OFFSET + bssid_high::STRIDE),
        ),
    };
    let left = rule.iter().rev().find_map(|step| match step {
        Step::Access(access)
            if access.region == regions::wifi_mac::REGION
                && access.offset == high
                && access.direction == Direction::Write =>
        {
            Some(*access)
        }
        _ => None,
    });
    let Some(left) = left else {
        // The vendor closed no match: nothing of ours can be told.
        return Vec::new();
    };
    let write = |offset, value| RawAccess {
        offset,
        value,
        ..left
    };
    vec![
        Step::Access(write(low, 0)),
        Step::Access(RawAccess {
            direction: Direction::Read,
            ..left
        }),
        Step::Access(write(high, left.value & !bssid_high::BSSID_HIGH_MASK)),
    ]
}

#[cfg(test)]
mod tests {
    use oer_portable_machine_model::Width;

    use super::*;

    fn write(offset: Offset, value: u32) -> Step {
        Step::Access(RawAccess {
            region: regions::wifi_mac::REGION,
            offset,
            width: Width::Word,
            direction: Direction::Write,
            value,
        })
    }

    /// The steps of the key's entry and of its validity go behind every other, each in its order.
    #[test]
    fn the_rule_goes_before_the_key() {
        let entry = write(words::KEY_TABLE, 1);
        let valid = write(VALIDITY, 2);
        let rule = write(words::RX_CONTROL, 3);
        let ours = expected(0, &[valid, entry, rule]);
        assert_eq!((ours[0], &ours[5..7]), (rule, &[valid, entry][..]));
        assert_eq!(
            ours.len(),
            9,
            "the word of a frame without a key, the time's read and the cipher's store"
        );
        // Without a key's call every step is the rule's.
        assert_eq!(expected(0, &[rule])[0], rule);
    }
}
