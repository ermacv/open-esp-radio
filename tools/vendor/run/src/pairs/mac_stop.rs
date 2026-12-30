//! The pair of `hal_deinit`: the words of the MAC's block the vendor's stop
//! takes back, against what our stop writes of them itself. Ours is the close
//! of the MAC's two interrupt banks, in its halt, and the key table's erasure, its last; every
//! other word is left to the block's reset between the two, which ends each of
//! our stops (`WifiOn::reset_halted`).
//!
//! What the reset leaves in these words is the stand's to show
//! (`radio-pair`'s case `move`): the models answer what was written.

use oer_analysis_journal_run::planes::Mark;
use oer_ip_espressif_wifi_mac_block::with_open;
use oer_ip_espressif_wifi_mac_model::words;
use oer_portable_machine_model::{Direction, JournalLog, RawAccess, Width};
use oer_portable_values_address_space::Offset;
use oer_soc_espressif_esp32s31_testing_models::regions;

use super::left_out::{Gone, left_out};
use super::{Devices, Made, Pair, Start, Step};

/// The pair's one case: a MAC that ran, every word of it ones, the cold
/// handshake's answer among them.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Ran;

const CASES: [Ran; 1] = [Ran];

/// The pair.
pub const PAIR: Pair<Ran> = Pair {
    name: "mac-stop",
    vendor: "hal_deinit",
    ours: "oer_ip_espressif_wifi_mac_block::Mac::close_interrupts",
    start: Start::Mac,
    first: None,
    arguments: |_| Vec::new(),
    structures: None,
    pointers: &[],
    data: &[],
    stack: |_| super::Unwritten::Refused,
    answers: super::Answers::Left,
    cases: &CASES,
    fills: &[u32::MAX],
    models: super::as_written,
    run_ours,
    answered: &[],
    differences: &[
        "the priorities, the default priority's enable, the statistics' clear and the cold handshake are left to the block's reset",
        "the bank's part is not cleared before the whole",
        "the causes are cleared behind the mask, by a sample of RAW",
        "the second bank is closed and cleared",
        "the key table is erased",
    ],
    expected: super::Expected::Call(expected::<{ u32::MAX }>),
};

/// The same stop of a MAC whose words are zeros but for the handshake's answer: what the vendor's steps set shows here,
/// as what they clear shows in [`PAIR`].
pub const OVER_ZEROS: Pair<Ran> = Pair {
    name: "mac-stop-over-zeros",
    fills: &[ANSWERED],
    expected: super::Expected::Call(expected::<ANSWERED>),
    ..PAIR
};

/// The handshake's answer.
const ANSWERED: u32 =
    oer_ip_espressif_wifi_mac_block::registers::cold_handshake_control::READY_MASK;

fn run_ours<'c>(
    _case: Ran,
    _counter: &crate::ours::Counting<'c, Devices>,
    log: &'c JournalLog<Devices, Mark>,
) -> Result<Made, String> {
    with_open(
        log,
        oer_soc_espressif_esp32s31_testing_models::regions::wifi_mac::Instance,
        |mac| {
            mac.close_interrupts();
            mac.erase_key_table();
        },
    );
    Ok(Made::accesses(log))
}

/// The causes that the vendor clears in the bank's enable ahead of the zero that he writes over it.
const PART_OF_THE_BANK: u32 = 0x19a8_49e0;

/// A change of the MAC's word at `offset`.
const fn gone(offset: Offset, clears: u32, sets: u32) -> Gone {
    Gone::Change {
        place: (regions::wifi_mac::REGION, offset),
        clears,
        sets,
    }
}

/// The vendor's steps that ours leaves out, in the vendor's order.
pub(super) const GONE: [Gone; 9] = {
    use oer_ip_espressif_wifi_mac_block::registers::{
        aux_enable::HARDWARE_STATISTICS_CLEAR_PULSE_MASK,
        cold_handshake_control::REQUEST_MASK,
        default_control::{DEFAULT_PTI_ENABLE_MASK, WIFI_DEFAULT_PTI_MASK},
        rx_pti::{RX_ACK_MASK, RX_ACTIVE_MASK},
    };
    [
        gone(words::DEFAULT_PRIORITY, DEFAULT_PTI_ENABLE_MASK, 0),
        gone(words::RECEIVE_PRIORITIES, RX_ACTIVE_MASK, 0),
        gone(words::RECEIVE_PRIORITIES, RX_ACK_MASK, 0),
        gone(words::DEFAULT_PRIORITY, WIFI_DEFAULT_PTI_MASK, 0),
        gone(
            words::STATISTICS_CLEAR,
            0,
            HARDWARE_STATISTICS_CLEAR_PULSE_MASK,
        ),
        // The part of the bank; its read begins ours's store of the zero ([`expected`]).
        gone(words::INTERRUPT_ENABLE, PART_OF_THE_BANK, 0),
        Gone::Store {
            place: (regions::wifi_mac::REGION, words::INTERRUPT_CLEAR),
            value: u32::MAX,
        },
        gone(words::COLD_HANDSHAKE, 0, REQUEST_MASK),
        // The handshake's answer, there at the first look.
        Gone::Read((regions::wifi_mac::REGION, words::COLD_HANDSHAKE)),
    ]
};

/// How ours differs from the vendor's `hal_deinit`, computed from the vendor's
/// steps:
///
/// 1. **Four words are left to the block's reset** ([`GONE`], but its three of the bank): the
///    vendor zeroes three priorities and the default one's enable, sets
///    `AUX_ENABLE` bit 0 and asks the cold handshake again,
///    reading its answer. Ours resets the whole block at every stop, which
///    the vendor's stop does not. SOURCE: the owner's word, 2026-11-19; what
///    the reset leaves is the case `move`'s to read.
/// 2. **The bank's part is not cleared before the whole**: the vendor reads
///    the enable word, writes it with a part of the causes cleared, then writes
///    zero over it. Ours writes the zero alone. SOURCE: Blobray
///    `function-records` of `hal_deinit` on `pin:esp32s31/libpp`, `+0x4c` to
///    `+0x52`.
/// 3. **The causes are cleared behind the mask, by a sample of RAW**: the vendor stores ones over
///    the whole clear word. Ours clears what stands as the bank closes, the order that every owner
///    of a bank keeps. SOURCE: `HW_WIFIMAC_INTERRUPT_CLEAR_AT_ONCE_20261225`; the architect's word,
///    2026-12-23.
/// 4. **The second bank is closed and cleared**, its one cause by its bit alone. No step of the
///    vendor's stop that was run writes it: this item comes from our decision. SOURCE:
///    `HW_WIFIMAC_SECOND_BANK_RAISES_THE_FIRST_S_SOURCE_20261225`.
/// 5. **The key table is erased**, each of its words stored zero and none read, in
///    their order, after everything else. No function of the vendor's stop writes
///    the table: this item comes from our decision, not from the steps that were
///    run. The block's reset keeps the words of every entry, the key among them,
///    and a stopped radio holds no key of a run that ended. The store is the
///    vendor's own at an entry's erasure (`BLOB_KEY_ENTRY_WHOLE_STORES_20261224`).
///    SOURCE: `HW_WIFIMAC_RESET_KEYS_INVALID_WORDS_KEPT_20261220`; the owner's
///    word, 2026-12-23.
///
/// Any other word of the vendor's stays in the expectation, and the pair parts
/// on it.
fn expected<const FILL: u32>(vendor: &[Step]) -> Vec<Step> {
    let mask = access((words::INTERRUPT_ENABLE, Direction::Write, 0));
    left_out(vendor, &GONE)
        .into_iter()
        .flat_map(|step| {
            if step == mask {
                let read = access((words::INTERRUPT_ENABLE, Direction::Read, FILL));
                let mut closes = vec![read, mask];
                closes.extend(closed_behind_the_mask(FILL).map(access));
                closes
            } else {
                vec![step]
            }
        })
        .chain(erased_keys())
        .collect()
}

/// An access of the MAC's word at an offset.
fn access((offset, direction, value): (Offset, Direction, u32)) -> Step {
    Step::Access(RawAccess {
        region: regions::wifi_mac::REGION,
        offset,
        width: Width::Word,
        direction,
        value,
    })
}

/// The BSS color's collision, the second bank's one named cause.
const COLOR_COLLISION: u32 = super::mac_start::COLOR_COLLISION;

/// What ours does behind the first bank's mask, over words of `fill`.
const fn closed_behind_the_mask(fill: u32) -> [(Offset, Direction, u32); 5] {
    use Direction::{Read, Write};
    [
        (words::SECOND_INTERRUPT_ENABLE, Read, fill),
        (
            words::SECOND_INTERRUPT_ENABLE,
            Write,
            fill & !COLOR_COLLISION,
        ),
        (words::INTERRUPT_RAW, Read, fill),
        (words::INTERRUPT_CLEAR, Write, fill),
        (words::SECOND_INTERRUPT_CLEAR, Write, COLOR_COLLISION),
    ]
}

/// The key table's erasure: each word stored zero and none read.
fn erased_keys() -> impl Iterator<Item = Step> {
    (0_u32..).take(words::KEY_TABLE_WORDS).map(|word| {
        Step::Access(RawAccess {
            region: regions::wifi_mac::REGION,
            offset: Offset::new(
                words::KEY_TABLE
                    .get()
                    .saturating_add(word.saturating_mul(4)),
            ),
            width: Width::Word,
            direction: Direction::Write,
            value: 0,
        })
    })
}
