//! The pair of `hal_he_set_bss_color`, the last of the three calls by which the vendor's station leaves
//! an HE network, against our whole leave (`Mac::clear_he_association`).

use oer_analysis_journal_run::planes::Mark;
use oer_analysis_riscv_execute::Reg;
use oer_ip_espressif_wifi_mac_block::registers::{
    bf_report_rate, broadcast_ru_high, broadcast_ru_low, bssid_high, dictionaries::ErsuAckRate,
    ersu_ack_rate, ersu_and_vht_control as uplink, he_buffer_status_control as status,
    he_default_control as defaults, he_packet_padding as padding, multi_bssid_control as control,
    multi_bssid_high, rx_field_control,
};
use oer_ip_espressif_wifi_mac_block::with_open;
use oer_portable_machine_model::{Direction, JournalLog, RawAccess, offset};
use oer_portable_values_address_space::Offset;

use super::{Devices, Made, Pair, Start, Step};

/// The pair's one case: the station's interface, out of any association.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Leave;

const CASES: [Leave; 1] = [Leave];

/// What every word holds as the pair begins: every bit that a leave clears.
const FILL: u32 = u32::MAX;
/// And zeros, but for what the MAC's start sets for good.
const ENABLES: u32 = control::BSS_COLOR_ENABLE_MASK | control::PARTIAL_BSS_COLOR_ENABLE_MASK;

/// The pair.
pub const PAIR: Pair<Leave> = Pair {
    name: "he-leave",
    vendor: "hal_he_set_bss_color",
    ours: "oer_ip_espressif_wifi_mac_block::Mac::clear_he_association",
    start: Start::Mac,
    first: None,
    // Interface zero, no color: neither enabled nor partial, and its number.
    arguments: |_| vec![(Reg::A0, 0), (Reg::A1, 0), (Reg::A2, 0), (Reg::A3, 0)],
    structures: None,
    pointers: &[],
    data: &[],
    stack: |_| super::Unwritten::Refused,
    answers: super::Answers::Left,
    cases: &CASES,
    starts: super::Starts::Its {
        fills: &[FILL, ENABLES],
        why: "the color's two enables stand, as the MAC's start leaves them",
    },
    models: super::as_written,
    run_ours,
    answered: &[],
    differences: &[
        "the match of the BSSID and the bitmap of the colors go in the same operation",
        "both color enables are set, as the start leaves them",
        "the identifier and all that an association wrote are as the start leaves them",
        "the MAC is told of no set of BSSIDs any more",
    ],
    expected: super::Expected::from_the_start(expected),
};

fn run_ours<'c>(
    _case: Leave,
    _counter: &crate::ours::Counting<'c, Devices>,
    log: &'c JournalLog<Devices, Mark>,
) -> Result<Made, String> {
    with_open(
        log,
        oer_soc_espressif_esp32s31_testing_models::regions::wifi_mac::Instance,
        |mac| mac.clear_he_association(),
    );
    Ok(Made::accesses(log))
}

const CONTROL: Offset = offset!(control::OFFSET);
const UNITS: Offset = offset!(broadcast_ru_low::OFFSET);
const MORE_UNITS: Offset = offset!(broadcast_ru_high::OFFSET);
const PADDING: Offset = offset!(padding::OFFSET);
const UPLINK: Offset = offset!(uplink::OFFSET);
const RATES: Offset = offset!(ersu_ack_rate::OFFSET);

/// The identifier of the units for random access without an association (IEEE Std 802.11-2024, Table
/// 9-52).
const UNASSOCIATED: u32 = 2045;

/// What ours changes behind the vendor's calls: a word, its bits that go, and those that are set.
fn behind() -> Vec<(Offset, u32, u32)> {
    let field = |mask: u32, value: u32| value.wrapping_shl(mask.trailing_zeros());
    let mut changes = vec![
        (
            offset!(bssid_high::OFFSET),
            bssid_high::MINIMUM_MPDU_START_SPACING_MASK | bssid_high::ASSOCIATION_ID_MASK,
            0,
        ),
        (UNITS, broadcast_ru_low::ASSOCIATION_ID_MASK, 0),
        // `hal_he_set_bcast_ru(2045, 0, 0)`, as `hal_he_init` calls it.
        (UNITS, 0, broadcast_ru_low::ENABLE_MASK),
        (
            UNITS,
            broadcast_ru_low::VALUE_MASK,
            field(broadcast_ru_low::VALUE_MASK, UNASSOCIATED),
        ),
        (MORE_UNITS, 0, broadcast_ru_high::LOW_ENABLE_MASK),
        (MORE_UNITS, broadcast_ru_high::LOW_VALUE_MASK, 0),
        (MORE_UNITS, 0, broadcast_ru_high::HIGH_ENABLE_MASK),
        (MORE_UNITS, broadcast_ru_high::HIGH_VALUE_MASK, 0),
    ];
    // `hal_he_set_packet_padding_us(0)`.
    changes.extend(
        [
            padding::BPSK_DURATION_MASK,
            padding::QPSK_DURATION_MASK,
            padding::QAM16_DURATION_MASK,
            padding::QAM64_DURATION_MASK,
            padding::QAM256_DURATION_MASK,
        ]
        .map(|mask| (PADDING, mask, 0)),
    );
    changes.extend([
        // `hal_he_set_default_pe(0)`.
        (
            offset!(defaults::OFFSET),
            defaults::DEFAULT_PE_DURATION_MASK,
            0,
        ),
        // `hal_he_clr_multi_bssid`, without the mask, which the next has too, and the queues' bits, which
        // stand cleared.
        (CONTROL, control::MULTI_BSSID_ENABLE_MASK, 0),
        (CONTROL, control::BSSID_BYTE_5_MASK, 0),
        (
            offset!(multi_bssid_high::OFFSET),
            multi_bssid_high::BSSID_INDEX_MASK,
            0,
        ),
        // `hal_he_set_co_hosted_bss(0, 0)`.
        (CONTROL, control::CO_HOSTED_ENABLE_MASK, 0),
        (CONTROL, 0, control::MULTI_BSSID_MASK_MASK),
        // `hal_he_set_ersu(0)`, as `hal_he_init` calls it.
        (UPLINK, 0, uplink::AUTO_ACK_ALLOW_ERSU_MASK),
    ]);
    changes.extend(
        [
            ersu_ack_rate::RATE_0_MASK,
            ersu_ack_rate::RATE_1_MASK,
            ersu_ack_rate::RATE_2_MASK,
            ersu_ack_rate::RATE_3_MASK,
        ]
        .map(|mask| (RATES, mask, field(mask, ErsuAckRate::Ordinary as u32))),
    );
    // `hal_he_set_bf_report_rate(1, 0x10, 0, 0)`, as `hal_he_init` calls it: of 16-QAM, QPSK and BPSK
    // the index zero of mode one, without DCM and the extended range.
    changes.extend([18_u32, 9, 0].map(|place| {
        (
            offset!(bf_report_rate::OFFSET),
            0x1ff_u32.wrapping_shl(place),
            0x20_u32.wrapping_shl(place),
        )
    }));
    changes.extend([
        // What `hal_he_bsr_init` set.
        (
            UPLINK,
            uplink::BSR_ENABLE_MASK
                | uplink::IGNORE_VALID_EDCA_MASK
                | uplink::IGNORE_VALID_TB_MASK
                | uplink::QOS_DATA_UPDATE_BSR_MASK
                | uplink::BSR_ACI_HIGH_COMPARISON_METHOD_MASK,
            0,
        ),
        // `hal_he_clr_tid_bitmap` of each identifier.
        (
            offset!(status::OFFSET),
            status::TRIGGER_BASED_TID_0_ENABLED_MASK
                | status::TRIGGER_BASED_TID_1_ENABLED_MASK
                | status::TRIGGER_BASED_TID_2_ENABLED_MASK
                | status::TRIGGER_BASED_TID_3_ENABLED_MASK
                | status::TRIGGER_BASED_TID_4_ENABLED_MASK
                | status::TRIGGER_BASED_TID_5_ENABLED_MASK
                | status::TRIGGER_BASED_TID_6_ENABLED_MASK
                | status::TRIGGER_BASED_TID_7_ENABLED_MASK,
            0,
        ),
    ]);
    changes
}

/// How ours differs from the vendor's `hal_he_set_bss_color`, computed from the vendor's steps:
///
/// 1. **The match of the BSSID and the bitmap of the colors go in the same operation**, first: they are
///    the vendor's own two calls before this one, `hal_he_bssid_deinit` and `hal_mac_color_clr_bitmap`,
///    one change of a word each. This item comes from their records and not from steps that were run.
///    SOURCE: Blobray `function-records` of both on `pin:esp32s31/libpp`, and of
///    `cnx_connect_to_bss` on `pin:esp32s31/libnet80211`, `+0x1b4` to `+0x1c4`.
/// 2. **Both color enables are set, as the start leaves them**: the vendor clears them. The stores, their
///    order and the color zero are his. SOURCE: `HW_WIFIMAC_HE_WORDS_OF_THE_START_20261227`.
/// 3. **The identifier and all that an association wrote are as the start leaves them** ([`behind`]). The
///    vendor's leave has no such step, and his MAC goes on answering Triggers for the identifier: this
///    item comes from our decision. SOURCE: `HW_WIFIMAC_TRIGGER_ANSWERS_BROADCAST_20261224`,
///    where the MAC with these values answered nothing and the next association was answered as before;
///    the architect's word, 2026-12-24.
/// 4. **The MAC is told of no set of BSSIDs any more**: the set's bit, the octet and the index are the
///    start's, and the mask with item 3. The vendor ends a set as the next network is outside one, by
///    `hal_he_clr_multi_bssid`, and leaves bit 17 of `+0x080` as the set had it. Ours never sets that
///    bit ([`super::bssid_set`]), so it is as the start left it without a write. SOURCE: Blobray
///    `function-records` of `hal_he_clr_multi_bssid` on `pin:esp32s31/libpp` and of `sta_update_mbssid`
///    on `pin:esp32s31/libnet80211`; the architect's word, 2026-12-30.
fn expected(fill: u32, vendor: &[Step]) -> Vec<Step> {
    let Some(Step::Access(of_the_mac)) = vendor.first() else {
        return Vec::new();
    };
    let mut accesses: Vec<RawAccess> = Vec::new();
    let access = |accesses: &mut Vec<RawAccess>, direction, offset, value| {
        accesses.push(RawAccess {
            direction,
            offset,
            value,
            ..*of_the_mac
        });
    };
    let read = |accesses: &mut Vec<RawAccess>, offset| {
        let held = accesses
            .iter()
            .rev()
            .find(|access| access.offset == offset)
            .map_or(fill, |access| access.value);
        access(accesses, Direction::Read, offset, held);
        held
    };
    let change = |accesses: &mut Vec<RawAccess>, (offset, goes, set): (Offset, u32, u32)| {
        let held = read(accesses, offset);
        access(accesses, Direction::Write, offset, held & !goes | set);
    };
    change(&mut accesses, (CONTROL, control::HE_BSSID_ENABLE_MASK, 0));
    change(
        &mut accesses,
        (
            offset!(rx_field_control::OFFSET),
            0,
            rx_field_control::COLOR_BITMAP_CLEAR_MASK,
        ),
    );
    // The vendor's stores, each with the enables that ours leaves set.
    let enables = control::BSS_COLOR_ENABLE_MASK | control::PARTIAL_BSS_COLOR_ENABLE_MASK;
    let mut before = fill;
    for step in vendor {
        if let Step::Access(store) = step
            && store.direction == Direction::Write
        {
            let goes = before & !store.value & !enables;
            let set = before & !store.value & enables;
            change(&mut accesses, (store.offset, goes, set));
            before = store.value;
        }
    }
    for item in behind() {
        change(&mut accesses, item);
    }
    accesses.into_iter().map(Step::Access).collect()
}
