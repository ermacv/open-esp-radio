//! The pair of `hal_deinit`: the words of the MAC's block the vendor's stop
//! takes back, against what our stop writes of them itself. Ours is the close
//! of the MAC's two interrupt banks, in its halt, and the key table's erasure, its last; every
//! other word is left to the block's reset between the two, which ends each of
//! our stops (`WifiOn::reset_halted`).
//!
//! What the reset leaves in these words is the stand's to show
//! (`radio-pair`'s case `move`): the models answer what was written.

use oer_analysis_journal_run::planes::{Mark, Time};
use oer_ip_espressif_wifi_mac_block::with_open;
use oer_ip_espressif_wifi_mac_model::words;
use oer_portable_machine_model::{Access, Direction, JournalLog, Width};
use oer_portable_values_address_space::Offset;
use oer_soc_espressif_esp32s31_hal::radio::phy::registers::journal::RadioMemories;
use oer_soc_espressif_esp32s31_testing_models::regions;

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
    fill: u32::MAX,
    models: super::mac_quiet::models,
    run_ours,
    answered: &[],
    differences: &[
        "the priorities, the default priority's enable, the statistics' clear and the cold handshake are left to the block's reset",
        "the bank's part is not cleared before the whole",
        "the causes are cleared behind the mask, by a sample of RAW",
        "the second bank is closed and cleared",
        "the key table is erased",
    ],
    expected: super::Expected::Call(expected),
};

fn run_ours<'c>(
    _case: Ran,
    _counter: &crate::ours::Counting<'c, Devices>,
    log: &'c JournalLog<Devices, Mark>,
    memories: RadioMemories,
) -> Result<Made, String> {
    with_open(log, memories.wifi_mac(), |mac| {
        mac.close_interrupts();
        mac.erase_key_table();
    })
    .map_err(|error| format!("{error:?}"))?;
    Ok(Made::accesses(log))
}

/// The words our stop leaves to the reset.
const LEFT_TO_THE_RESET: [Offset; 4] = [
    words::DEFAULT_PRIORITY,
    words::RECEIVE_PRIORITIES,
    words::STATISTICS_CLEAR,
    words::COLD_HANDSHAKE,
];

/// How ours differs from the vendor's `hal_deinit`, computed from the vendor's
/// steps:
///
/// 1. **Four words are left to the block's reset** ([`LEFT_TO_THE_RESET`]): the
///    vendor zeroes three priorities and the default one's enable, sets
///    `AUX_ENABLE` bit 0 and asks the cold handshake again,
///    waiting for its answer. Ours resets the whole block at every stop, which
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
fn expected(vendor: &[Step]) -> Vec<Step> {
    let word = |step: &Step| match step {
        Step::Access(access) if access.region == regions::wifi_mac::REGION => Some(access.offset),
        // The vendor's wait for the handshake's answer goes with its word.
        Step::Time(Time::Wait { word, .. }) if word.region == regions::wifi_mac::REGION => {
            Some(word.offset)
        }
        _ => None,
    };
    let is_mask = |step: &Step| {
        word(step) == Some(words::INTERRUPT_ENABLE)
            && matches!(step, Step::Access(access) if access.direction == Direction::Write)
    };
    let last = vendor.iter().rposition(is_mask);
    vendor
        .iter()
        .enumerate()
        .filter(|(at, step)| match word(step) {
            Some(words::INTERRUPT_ENABLE) => !is_mask(step) || last == Some(*at),
            Some(words::INTERRUPT_CLEAR) => false,
            Some(offset) => !LEFT_TO_THE_RESET.contains(&offset),
            None => true,
        })
        .flat_map(|(at, step)| {
            let behind = if last == Some(at) {
                closed_behind_the_mask().to_vec()
            } else {
                Vec::new()
            };
            core::iter::once(*step).chain(behind)
        })
        .chain(erased_keys())
        .collect()
}

/// The BSS color's collision, the second bank's one named cause.
const COLOR_COLLISION: u32 = 1 << 12;

/// What ours does behind the first bank's mask, over words of ones.
fn closed_behind_the_mask() -> [Step; 5] {
    use Direction::{Read, Write};
    [
        (words::SECOND_INTERRUPT_ENABLE, Read, u32::MAX),
        (words::SECOND_INTERRUPT_ENABLE, Write, !COLOR_COLLISION),
        (words::INTERRUPT_RAW, Read, u32::MAX),
        (words::INTERRUPT_CLEAR, Write, u32::MAX),
        (words::SECOND_INTERRUPT_CLEAR, Write, COLOR_COLLISION),
    ]
    .map(|(offset, direction, value)| {
        Step::Access(Access {
            region: regions::wifi_mac::REGION,
            offset,
            width: Width::Word,
            direction,
            value,
        })
    })
}

/// The key table's erasure: each word stored zero and none read.
fn erased_keys() -> impl Iterator<Item = Step> {
    (0_u32..).take(words::KEY_TABLE_WORDS).map(|word| {
        Step::Access(Access {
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
