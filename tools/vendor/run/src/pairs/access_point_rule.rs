//! The pair of an access point's receive rule: the vendor's `ic_set_bssid` and `ic_set_rx_policy`, as case eight of its
//! `wifi_set_rx_policy` calls them, against ours (`LinkWrites::change_receive`).
//!
//! `wifi_set_rx_policy` itself is of another library, which the image has not: its calls and their arguments are read
//! and not run, and of the three the first, `ic_set_mac`, is written out here ([`address`]). SOURCE:
//! `BLOB_LIBPP_RX_POLICY_RUN_20261228`, which ran all three.

use oer_analysis_journal_run::planes::Mark;
use oer_analysis_riscv_execute::Reg;
use oer_ip_espressif_wifi_mac_block::registers::{
    address_high, address_low, rx_error_dump, rx_error_dump_control,
};
use oer_portable_machine_model::{Direction, JournalLog, RawAccess, Unmarked, Width, offset};
use oer_portable_values_address_space::{Address, Image, Offset};
use oer_protocols_ieee802_wire::{Eui48, IndividualAddress};
use oer_protocols_ieee80211_contracts_lower_mac::{
    AccessPointReceive, InterfaceProtection, ReceiveRule, Receives, SupportedFilter, VifRole,
};
use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::hooked::with_mac;
use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::writes::LinkWrites;
use oer_soc_espressif_esp32s31_testing_models::facts::FromFacts;
use oer_soc_espressif_esp32s31_testing_models::radio::stand;
use oer_soc_espressif_esp32s31_testing_models::regions;

use super::rates::Minted;
use super::{Devices, First, FirstSteps, Made, Pair, Start, Step, Structures, interface_end};

/// What the rule asks for beside its members' frames.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Asks {
    Nothing,
    /// Sealed Data without a key, too.
    Keyless,
}

const OWN: [u8; 6] = [0x02, 0x34, 0x56, 0x78, 0x9a, 0xbc];
/// Where the vendor reads the address.
const PLACE: Address<Image> = Address::new(0xfffd_1000);

/// The pair.
pub const PAIR: Pair<Asks> = Pair {
    name: "access-point-rule",
    vendor: interface_end::PAIR.vendor,
    ours: "oer_soc_espressif_esp32s31_drivers_radio_ieee80211::writes::LinkWrites::change_receive",
    start: Start::Mac,
    first: Some(First {
        vendor: "ic_set_bssid",
        steps: FirstSteps::Compared,
        arguments: |_| vec![(Reg::A0, 1), (Reg::A1, PLACE.get())],
    }),
    // The access point's interface: no mode, control frames and management frames.
    arguments: |_| vec![(Reg::A0, 1), (Reg::A1, 0), (Reg::A2, 1), (Reg::A3, 1)],
    structures: Some(Structures {
        given: |_| vec![super::structure(PLACE, &[(0, &OWN)])],
        left: |_| Vec::new(),
    }),
    pointers: &[],
    data: &[],
    stack: |_| super::Unwritten::Refused,
    answers: super::Answers::Left,
    cases: &[Asks::Nothing, Asks::Keyless],
    starts: super::Starts::ZerosAndOnes,
    models: super::as_written,
    run_ours,
    answered: &[],
    differences: &[
        "the address goes before the BSSID, by a call that is not run here",
        "what becomes of a sealed frame without a key is said behind the rule",
    ],
    expected: super::Expected::CaseFrom(|asks, fill, vendor| {
        address()
            .into_iter()
            .chain(vendor.iter().map(behind_the_address))
            .chain(keyless(asks, fill))
            .collect()
    }),
};

fn run_ours<'c>(
    asks: Asks,
    _counter: &crate::ours::Counting<'c, Devices>,
    log: &'c JournalLog<Devices, Mark>,
) -> Result<Made, String> {
    let own = IndividualAddress::new(Eui48::new(OWN)).ok_or("a station")?;
    let members = ReceiveRule::BSS_MEMBER;
    let filter = match asks {
        Asks::Nothing => members,
        Asks::Keyless => members.union(ReceiveRule::Keyless.set()),
    };
    let filter = SupportedFilter::new(filter).ok_or("the rule of a BSS")?;
    let rule = || {
        (
            Receives::AccessPoint(AccessPointReceive { filter }),
            InterfaceProtection::Open,
        )
    };
    let mut writes = LinkWrites::new();
    // The same interface under the same rule, over words of its own: what the port keeps of it.
    let before = JournalLog::<_, Unmarked>::new(FromFacts);
    stand(&before, 0);
    with_mac(&before, |mac| {
        writes.set_receive::<Minted, _>(mac, VifRole::AccessPoint, own, rule());
    });
    with_mac(log, |mac| {
        writes.change_receive::<Minted, _>(mac, VifRole::AccessPoint, rule());
    });
    Ok(Made::accesses(log))
}

fn step(offset: Offset, direction: Direction, value: u32) -> Step {
    Step::Access(RawAccess {
        region: regions::wifi_mac::REGION,
        offset,
        width: Width::Word,
        direction,
        value,
    })
}

/// The steps of the vendor's `ic_set_mac(1, …)`: the four octets, the two in a word from zero, and the enable of the
/// interface's receive policy. SOURCE: `BLOB_LIBPP_RX_POLICY_RUN_20261228`.
fn address() -> [Step; 4] {
    const LOW: Offset = offset!(address_low::OFFSET + address_low::STRIDE);
    let [a, b, c, d, e, f] = OWN;
    let high = u32::from(u16::from_le_bytes([e, f]));
    [
        step(LOW, Direction::Write, u32::from_le_bytes([a, b, c, d])),
        step(HIGH, Direction::Write, high),
        step(HIGH, Direction::Read, high),
        step(
            HIGH,
            Direction::Write,
            high | address_high::RX_POLICY_ENABLE_MASK,
        ),
    ]
}

const HIGH: Offset = offset!(address_high::OFFSET + address_high::STRIDE);

/// The vendor's `step` over the address that went before it: it reads the word of the address's end once more and sets
/// the enable that stands there.
fn behind_the_address(step: &Step) -> Step {
    let [.., Step::Access(left)] = address() else {
        return *step;
    };
    match *step {
        Step::Access(access) if (access.region, access.offset) == (left.region, HIGH) => {
            Step::Access(RawAccess {
                value: left.value,
                ..access
            })
        }
        step => step,
    }
}

/// What ours adds behind the vendor's steps over words of `fill`. **The MAC is told what becomes of a sealed frame whose
/// key it lacks**: the access point's half of the dump of errors, its enable and then who it is for, both off where the
/// rule does not ask for such frames. The vendor leaves the two words off and drops each such frame, so its access point
/// tells a client that it has lost nothing. SOURCE: the owner's word, 2026-12-24, and for the two words
/// `HW_WIFIMAC_ERROR_DUMP_OF_A_STRANGER_20261224`.
pub(super) fn keyless(asks: Asks, fill: u32) -> [Step; 4] {
    const ENABLE: Offset = offset!(rx_error_dump::OFFSET + rx_error_dump::STRIDE);
    const SELECTION: Offset = offset!(rx_error_dump_control::OFFSET);
    /// The access point's code of who a dump is for.
    const ACCESS_POINT: u32 = 2 << rx_error_dump_control::INTERFACE_SELECTION_START;
    let (enable, selection) = (
        fill & !rx_error_dump::BB_ERROR_CODE_ENABLE_MASK,
        fill & !rx_error_dump_control::INTERFACE_SELECTION_MASK,
    );
    let (enable, selection) = match asks {
        Asks::Nothing => (enable, selection),
        Asks::Keyless => (
            enable | rx_error_dump::BB_ERROR_CODE_ENABLE_MASK,
            selection | ACCESS_POINT,
        ),
    };
    [
        step(ENABLE, Direction::Read, fill),
        step(ENABLE, Direction::Write, enable),
        step(SELECTION, Direction::Read, fill),
        step(SELECTION, Direction::Write, selection),
    ]
}
