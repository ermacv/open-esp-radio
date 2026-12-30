//! The pair of `hal_crypto_clr_key_entry`: a key's entry cleared, against ours at the end of an
//! interface (`LinkWrites::remove_key`, the interface's reception off and this its last key).

use oer_analysis_journal_run::planes::Mark;
use oer_analysis_riscv_execute::Reg;
use oer_ip_espressif_wifi_mac_model::words;
use oer_portable_machine_model::{Direction, JournalLog, RawAccess, Unmarked, Width};
use oer_portable_values_address_space::Offset;
use oer_portable_values_bounded::Index;
use oer_protocols_ieee802_wire::{Eui48, IndividualAddress};
use oer_protocols_ieee80211_contracts_lower_mac::{
    ChainKey, InterfaceProtection, PairwiseAt, Receives, StationReceive, VifRole,
};
use oer_protocols_ieee80211_contracts_security::Ccmp128Key;
use oer_protocols_ieee80211_wire::security::Spp;
use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::writes::LinkWrites;
use oer_soc_espressif_esp32s31_testing_models::facts::FromFacts;
use oer_soc_espressif_esp32s31_testing_models::radio::stand;
use oer_soc_espressif_esp32s31_testing_models::regions;
use oer_soc_espressif_esp32s31_testing_models::regions::modem_pwr;
use oer_soc_espressif_esp32s31_testing_radio::with_mac;

use super::dis_hw_set_freq::MAC_LOCAL_TIME;
use super::rates::Minted;
use super::{Devices, Made, Pair, Start, Step};

/// The station's pairwise key, in the vendor's entry of it, four.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Last;

const CASES: [Last; 1] = [Last];
const KEY: ChainKey = ChainKey::Pairwise(PairwiseAt::at(Index::<1>::FIRST));

/// What each word holds before: in the validity word, all 25 entries valid, its bits above them
/// zero, as they are after the MAC's reset.
pub(super) const EVERY_ENTRY: u32 =
    !oer_ip_espressif_wifi_mac_block::registers::key_valid_bitmap::RESERVED_HIGH_MASK;

/// The pair.
pub const PAIR: Pair<Last> = Pair {
    name: "key-end",
    vendor: "hal_crypto_clr_key_entry",
    ours: "oer_soc_espressif_esp32s31_drivers_radio_ieee80211::writes::LinkWrites::remove_key",
    start: Start::Mac,
    first: None,
    arguments: |_| vec![(Reg::A0, 4)],
    structures: None,
    pointers: &[],
    data: &[],
    stack: |_| super::Unwritten::Refused,
    answers: super::Answers::Left,
    cases: &CASES,
    fills: &[EVERY_ENTRY],
    models: super::as_written,
    run_ours,
    answered: &[],
    differences: &[
        "the MAC's local time is read behind the entry",
        "the interface's cipher word is the cold start's again",
    ],
    expected: super::Expected::Call(|vendor| expected(vendor, words::STATION_CIPHER)),
};

fn run_ours<'c>(
    _case: Last,
    _counter: &crate::ours::Counting<'c, Devices>,
    log: &'c JournalLog<Devices, Mark>,
) -> Result<Made, String> {
    let peer = IndividualAddress::new(Eui48::new([2, 0, 0, 0, 0, 9])).ok_or("a station")?;
    let mut writes = LinkWrites::new();
    // The interface up to this key's removal, over words of its own: what the port keeps of it.
    let before = JournalLog::<_, Unmarked>::new(FromFacts);
    stand(&before, 0);
    with_mac(&before, |registers| {
        let mac = registers;
        writes.set_receive::<Minted, _>(
            mac,
            VifRole::Station,
            peer,
            (
                Receives::Station(StationReceive::OtherBssManagement),
                InterfaceProtection::Ccmp128(Spp::NotNegotiated),
            ),
        );
        writes.install_pairwise(
            mac,
            (VifRole::Station, KEY),
            peer,
            &Ccmp128Key::new(&[7; 16]),
        );
        writes.end_receive(mac, VifRole::Station);
    });
    with_mac(log, |registers| {
        writes.remove_key(registers, VifRole::Station, KEY);
    });
    Ok(Made::accesses(log))
}

/// How ours differs from the vendor's `hal_crypto_clr_key_entry`, computed from the vendor's
/// steps:
///
/// 1. **The MAC's local time is read behind the entry's words.** A frame that began under the key lands
///    after its removal, opened by it, and the header's time says when it began: ours keeps the
///    counter's reading, and such a frame is told as the earlier key's. The vendor's function
///    reads no clock. This item is ours and not of the steps that were run; its value is the word's
///    fill. SOURCE:
///    HW_RX_KEY_TAKEN_AS_THE_FRAME_BEGINS_20261223; BLOB_LIBPP_MAC_LOCAL_TIME.
/// 2. **The interface's cipher word is the cold start's again**, behind them. The
///    vendor's step of a key's end leaves the word: once an interface was protected, it stays so
///    until the MAC's cold start. Ours ends the cipher as the interface ends, its reception off and
///    its last key gone, and never earlier: an open network joined behind a protected one finds
///    the word a cold start leaves. This item is ours and not of the steps that were run; its value
///    is what `libpp[hal_crypto.o]::hal_crypto_init` stores. SOURCE: the owner's word, 2026-12-24;
///    Blobray `function-records` of `hal_crypto_clr_key_entry` on `pin:esp32s31/libpp`, whose
///    stores are the entry's words and the validity alone.
///
/// `cipher` is the interface's cipher word.
pub(super) fn expected(vendor: &[Step], cipher: Offset) -> Vec<Step> {
    vendor
        .iter()
        .copied()
        .chain([Step::Access(RawAccess {
            region: modem_pwr::REGION,
            offset: MAC_LOCAL_TIME,
            width: Width::Word,
            direction: Direction::Read,
            value: EVERY_ENTRY,
        })])
        .chain([Step::Access(RawAccess {
            region: regions::wifi_mac::REGION,
            offset: cipher,
            width: Width::Word,
            direction: Direction::Write,
            value: 0x0003_0000,
        })])
        .collect()
}
