//! The pair of a station's receive rule in a scan: the vendor's `ic_set_rx_policy` and
//! `ic_set_rx_policy_ubssid_check`, as case three of its `wifi_set_rx_policy` calls them, against ours
//! (`LinkWrites::change_receive`).
//!
//! `wifi_set_rx_policy` itself is of another library, which the image has not: its two calls and their
//! arguments are read and not run. SOURCE: `libnet80211[ieee80211_supplicant.o]::wifi_set_rx_policy`,
//! case three, which `libnet80211[ieee80211_scan.o]::scan_start_handler` asks for.

use oer_analysis_journal_run::planes::Mark;
use oer_analysis_riscv_execute::Reg;
use oer_ip_espressif_wifi_mac_block::registers::{bssid_high, bssid_low};
use oer_portable_machine_model::{
    Access, AsWritten, Direction, JournalLog, Unmarked, Width, offset,
};
use oer_portable_values_address_space::Offset;
use oer_protocols_ieee802_wire::{Eui48, IndividualAddress};
use oer_protocols_ieee80211_contracts_lower_mac::{
    InterfaceProtection, ReceiveRule, Receives, StationReceive, SupportedFilter, VifRole,
};
use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::writes::LinkWrites;
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::registers::journal::with_mac;
use oer_soc_espressif_esp32s31_hal::radio::phy::registers::journal::RadioMemories;
use oer_soc_espressif_esp32s31_testing_models::regions;

use super::rates::Minted;
use super::{Devices, First, FirstSteps, Made, Pair, Start, Step, interface_end};

/// Which station scans.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Scans {
    /// One without a network.
    Alone,
    /// One of the network [`BSSID`], away from its channel.
    OfNetwork,
}

const BSSID: [u8; 6] = [0x02, 0x34, 0x56, 0x78, 0x9a, 0xbc];
/// Each word before the rule: of the bits that it changes some stand and some do not.
const FILL: u32 = 0x5a5a_a5a5;

/// The pair.
pub const PAIR: Pair<Scans> = Pair {
    name: "scan-rule",
    vendor: "ic_set_rx_policy_ubssid_check",
    ours: "oer_soc_espressif_esp32s31_drivers_radio_ieee80211::writes::LinkWrites::change_receive",
    start: Start::Mac,
    first: Some(First {
        vendor: interface_end::PAIR.vendor,
        steps: FirstSteps::Compared,
        // The station's interface: the second mode, control frames and management frames.
        arguments: |_| vec![(Reg::A0, 0), (Reg::A1, 2), (Reg::A2, 1), (Reg::A3, 1)],
    }),
    arguments: |_| vec![(Reg::A0, 0), (Reg::A1, 0)],
    structures: None,
    pointers: &[],
    data: &[],
    stack: |_| super::Unwritten::Refused,
    answers: super::Answers::Left,
    cases: &[Scans::Alone, Scans::OfNetwork],
    fill: FILL,
    models: super::mac_quiet::models,
    run_ours,
    answered: &[],
    differences: &["the BSSID of a station's network is published before its scan"],
    expected: super::Expected::Case(expected),
};

fn run_ours<'c>(
    case: Scans,
    _counter: &crate::ours::Counting<'c, Devices>,
    log: &'c JournalLog<Devices, Mark>,
    memories: RadioMemories,
) -> Result<Made, String> {
    let individual = |octets| IndividualAddress::new(Eui48::new(octets)).ok_or("a station");
    let (own, bssid) = (individual([2, 0, 0, 0, 0, 1])?, individual(BSSID)?);
    let member = |filter| {
        SupportedFilter::new(filter)
            .map(|filter| Receives::Station(StationReceive::Bss { bssid, filter }))
            .ok_or("the rule of a BSS")
    };
    let rule = match case {
        Scans::Alone => Receives::Station(StationReceive::OtherBssManagement),
        Scans::OfNetwork => {
            member(ReceiveRule::BSS_MEMBER.union(ReceiveRule::OtherBssManagement.set()))?
        }
    };
    let mut writes = LinkWrites::new();
    // The interface up to its scan, over words of its own: what the port keeps of it.
    let mut before = JournalLog::<_, Unmarked>::new(AsWritten);
    let words_before = RadioMemories::new(&mut before, 0);
    let home = member(ReceiveRule::BSS_MEMBER)?;
    with_mac(&before, words_before, |mac| {
        writes.set_receive::<Minted, _>(
            mac,
            VifRole::Station,
            own,
            (home, InterfaceProtection::Open),
        );
    })
    .map_err(|error| format!("{error:?}"))?;
    with_mac(log, memories, |mac| {
        writes.change_receive::<Minted, _>(
            mac,
            VifRole::Station,
            (rule, InterfaceProtection::Open),
        );
    })
    .map_err(|error| format!("{error:?}"))?;
    Ok(Made::accesses(log))
}

const LOW: Offset = offset!(bssid_low::OFFSET);
const HIGH: Offset = offset!(bssid_high::OFFSET);

/// How ours differs from the vendor's two calls. A station without a network makes them alone. **A
/// station of a network publishes its BSSID first**, in the vendor's own order of `ic_set_bssid`
/// (matching off, the four octets, the two, matching on): the vendor's scan leaves the BSSID to the
/// rule before it, which with us may be none, since a rule says all that it needs. So the BSSID's high word holds
/// the network's octets in the steps behind it. SOURCE: `BLOB_LIBPP_RX_POLICY_RUN_20261228` for the
/// order.
fn expected(case: Scans, vendor: &[Step]) -> Vec<Step> {
    let [a, b, c, d, e, f] = BSSID;
    let octets = u32::from(u16::from_le_bytes([e, f]));
    let with_octets = |value: u32| value & !bssid_high::BSSID_HIGH_MASK | octets;
    match case {
        Scans::Alone => vendor.to_vec(),
        Scans::OfNetwork => {
            let access = |offset, direction, value| {
                Step::Access(Access {
                    region: regions::wifi_mac::REGION,
                    offset,
                    width: Width::Word,
                    direction,
                    value,
                })
            };
            let off = FILL & !bssid_high::ADDRESS_CHECK_ENABLE_MASK;
            let on = with_octets(off) | bssid_high::ADDRESS_CHECK_ENABLE_MASK;
            [
                access(HIGH, Direction::Read, FILL),
                access(HIGH, Direction::Write, off),
                access(LOW, Direction::Write, u32::from_le_bytes([a, b, c, d])),
                access(HIGH, Direction::Read, off),
                access(HIGH, Direction::Write, with_octets(off)),
                access(HIGH, Direction::Read, with_octets(off)),
                access(HIGH, Direction::Write, on),
            ]
            .into_iter()
            .chain(behind_the_bssid(vendor, on, with_octets))
            .collect()
        }
    }
}

/// The vendor's steps over a BSSID's high word that holds `held` when they begin.
fn behind_the_bssid(
    vendor: &[Step],
    held: u32,
    with_octets: impl Fn(u32) -> u32,
) -> impl Iterator<Item = Step> {
    let mut first = true;
    vendor.iter().map(move |step| match *step {
        Step::Access(access)
            if access.region == regions::wifi_mac::REGION && access.offset == HIGH =>
        {
            let value = if core::mem::take(&mut first) {
                held
            } else {
                with_octets(access.value) | bssid_high::ADDRESS_CHECK_ENABLE_MASK
            };
            Step::Access(Access { value, ..access })
        }
        step => step,
    })
}
