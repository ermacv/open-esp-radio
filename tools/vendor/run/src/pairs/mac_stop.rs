//! The pair of `hal_deinit`: the words of the MAC's block the vendor's stop
//! takes back, against what our stop writes of them itself. Ours is the bank's
//! mask, the stop's first write, and the key table's erasure, its last; every
//! other word is left to the block's reset between the two, which ends each of
//! our stops (`WifiOn::reset_halted`).
//!
//! What the reset leaves in these words is the stand's to show
//! (`radio-pair`'s case `move`): the models answer what was written.

use oer_analysis_journal_run::planes::{Mark, Time};
use oer_portable_machine_model::{Access, Direction, JournalLog, Width};
use oer_portable_values_address_space::Offset;
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::client::ResetMac;
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::registers::journal::{with_mac_parts, words};
use oer_soc_espressif_esp32s31_hal::radio::phy::registers::journal::RadioMemories;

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
    ours: "oer_soc_espressif_esp32s31_hal::system::owner::MacInterruptEnable::mask_all_mac_interrupts",
    start: Start::Mac,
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
        "the priorities, the default priority's enable, the statistics' clear, the causes' clear and the cold handshake are left to the block's reset",
        "the bank's part is not cleared before the whole",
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
    with_mac_parts(log, memories, |mut parts| {
        parts.bank.mask_all_mac_interrupts();
        ResetMac::for_journal(parts.access).erase_keys();
    })
    .map_err(|error| format!("{error:?}"))?;
    Ok(Made::accesses(log))
}

/// The words our stop leaves to the reset.
const LEFT_TO_THE_RESET: [Offset; 5] = [
    words::DEFAULT_PRIORITY,
    words::RECEIVE_PRIORITIES,
    words::STATISTICS_CLEAR,
    words::INTERRUPT_CLEAR,
    words::COLD_HANDSHAKE,
];

/// How ours differs from the vendor's `hal_deinit`, computed from the vendor's
/// steps:
///
/// 1. **Five words are left to the block's reset** ([`LEFT_TO_THE_RESET`]): the
///    vendor zeroes three priorities and the default one's enable, sets
///    `AUX_ENABLE` bit 0, clears the causes and asks the cold handshake again,
///    waiting for its answer. Ours resets the whole block at every stop, which
///    the vendor's stop does not. SOURCE: the owner's word, 2026-11-19; what
///    the reset leaves is the case `move`'s to read.
/// 2. **The bank's part is not cleared before the whole**: the vendor reads
///    the enable word, writes it with a part of the causes cleared, then writes
///    zero over it. Ours writes the zero alone. SOURCE: Blobray
///    `function-records` of `hal_deinit` on `pin:esp32s31/libpp`, `+0x4c` to
///    `+0x52`.
/// 3. **The key table is erased**, each of its words read and written zero, in
///    their order, after everything else; an entry's control word keeps its two
///    bits that no field names. No function of the vendor's stop
///    writes the table: this item comes from our decision, not from the steps
///    that were run. The block's reset keeps the words of every entry, the key
///    among them, and a stopped radio holds no key of a run that ended.
///    SOURCE: `HW_WIFIMAC_RESET_KEYS_INVALID_WORDS_KEPT_20261220`; the owner's
///    word, 2026-12-23.
///
/// Any other word of the vendor's stays in the expectation, and the pair parts
/// on it.
fn expected(vendor: &[Step]) -> Vec<Step> {
    let word = |step: &Step| match step {
        Step::Access(access) if access.region == words::REGION => Some(access.offset),
        // The vendor's wait for the handshake's answer goes with its word.
        Step::Time(Time::Wait { word, .. }) if word.region == words::REGION => Some(word.offset),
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
            Some(offset) => !LEFT_TO_THE_RESET.contains(&offset),
            None => true,
        })
        .map(|(_, step)| *step)
        .chain(erased_keys())
        .collect()
}

/// The words of a key entry, and the place of its control word.
const ENTRY_WORDS: u32 = 10;
const ENTRY_CONTROL: u32 = 1;
/// The control word's bits that no field names: kept as they were read.
const KEPT_OF_CONTROL: u32 = 0x3000_0000;

/// The key table's erasure over words that begin as ones.
fn erased_keys() -> impl Iterator<Item = Step> {
    (0_u32..).take(words::KEY_TABLE_WORDS).flat_map(|word| {
        let offset = words::KEY_TABLE
            .get()
            .saturating_add(word.saturating_mul(4));
        let left = if word % ENTRY_WORDS == ENTRY_CONTROL {
            KEPT_OF_CONTROL
        } else {
            0
        };
        [(Direction::Read, u32::MAX), (Direction::Write, left)].map(|(direction, value)| {
            Step::Access(Access {
                region: words::REGION,
                offset: Offset::new(offset),
                width: Width::Word,
                direction,
                value,
            })
        })
    })
}
