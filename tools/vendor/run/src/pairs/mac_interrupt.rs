//! The pair of `wDev_ProcessFiq`: one entry of the MAC's interrupt, against ours (`mac_entry`, which
//! `wifi_interrupt` calls with its raise), over a bank whose causes stand until they are cleared.
//!
//! **What is compared is what is done to the bank.** The vendor serves each cause in the handler
//! itself, or posts it to his task; ours latches what it saw and pends the task of a level. Those
//! calls are answered here, and ours's raise hears and does nothing.
//!
//! **Whom a receive wakes is so not compared, and there ours departs.** The vendor serves bit 14 and
//! clears 5 and 24 for nobody; ours is told by 5 and 24, and 14 is closed, for it rises once more behind
//! the answer. To the bank the two do the same: what was sampled is cleared. The owner's word,
//! 2026-12-29. SOURCE: `HW_WIFIMAC_RECEIVE_BY_5_AND_24_20261229`; what is open is the pair `mac-start`'s.
//!
//! It is the ROM's copy, which the firmware's link takes.

use oer_analysis_journal_run::planes::Mark;
use oer_analysis_journal_run::run::Answered;
use oer_ip_espressif_modem_pwr_block::registers as power;
use oer_ip_espressif_wifi_mac_block::events::MacInterruptSeenSet;
use oer_ip_espressif_wifi_mac_block::registers::interrupt_1_status;
use oer_ip_espressif_wifi_mac_block::registers::status;
use oer_ip_espressif_wifi_mac_model::words;
use oer_portable_machine_model::{Direction, JournalLog, RawAccess, Width, offset};
use oer_portable_values_address_space::Offset;
use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::hooked::with_mac_parts;
use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::{HandlerRaise, mac_entry};
use oer_soc_espressif_esp32s31_testing_models::regions;

use super::left_out::{Gone, left_out};
use super::mac_start::{OPERATING_SYSTEM, operating_system};
use super::{Answers, Devices, Made, Pair, Start, Step, Structures};

/// What stands in the bank as the line enters, and what rises right behind the first clear.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Causes {
    first: u32,
    behind: u32,
}

const fn causes(first: u32, behind: u32) -> Causes {
    Causes { first, behind }
}

const RX: u32 = status::RX_SUCCESS_MASK;
const TX: u32 = status::TX_COMPLETE_MASK;
const FATAL: u32 = status::FATAL_ASSERTION_MASK;

/// The pair.
pub const PAIR: Pair<Causes> = Pair {
    name: "mac-interrupt",
    vendor: "wDev_ProcessFiq",
    ours: "oer_soc_espressif_esp32s31_drivers_radio_ieee80211::mac_entry",
    start: Start::MacInstalled,
    first: None,
    arguments: |_| Vec::new(),
    structures: Some(Structures {
        given: |_| operating_system(),
        left: |_| Vec::new(),
    }),
    pointers: &OPERATING_SYSTEM,
    data: &[],
    stack: |_| super::Unwritten::Refused,
    answers: Answers::Left,
    cases: &[
        causes(RX, 0),
        causes(TX, 0),
        causes(RX | TX, 0),
        causes(status::TX_TIMEOUT_MASK, 0),
        causes(status::TX_QUEUE_COLLISION_MASK, 0),
        // A receive as ours has it open: 24 alone, 5 alone, and both.
        causes(status::RX_ASSOCIATED_AUXILIARY_24_MASK, 0),
        causes(status::RX_ASSOCIATED_AUXILIARY_5_MASK, 0),
        causes(
            status::RX_ASSOCIATED_AUXILIARY_24_MASK | status::RX_ASSOCIATED_AUXILIARY_5_MASK,
            0,
        ),
        // The same cause again, and another.
        causes(RX, RX),
        causes(RX, TX),
        causes(FATAL, 0),
        causes(FATAL | RX, 0),
        causes(0, 0),
    ],
    starts: super::Starts::Its {
        fills: &[0],
        why: "from ones the power bank's causes would stand for ever, for no model clears them, and the vendor turns until none does",
    },
    models,
    run_ours,
    answered: &[
        ("lmacProcessRxSucData", Answered::By(0)),
        ("lmacPostTxComplete", Answered::By(0)),
        ("lmacProcessAllTxTimeout", Answered::By(0)),
        ("lmacProcessCollisions", Answered::By(0)),
        ("pp_post", Answered::By(0)),
    ],
    differences: &[
        "nothing but the first bank is asked, and nothing else is cleared",
        "another cause behind the clear is left for an entry of its own",
        "a fatal assertion has the RAW word read beside it, and ends the entry",
        "an entry ends behind three looks at a cause that stands",
    ],
    expected: super::Expected::Case(expected),
};

fn models(case: Causes) -> Devices {
    let devices = super::as_written(case);
    let bank = &devices.rest;
    bank.enable(u32::MAX);
    bank.raise(case.first);
    bank.raise_behind_a_clear(case.behind);
    devices
}

/// It hears, and pends nobody.
struct Hears;

impl HandlerRaise for Hears {
    fn raise(&mut self, _: MacInterruptSeenSet) {}
    fn raise_fatal(&mut self, _: MacInterruptSeenSet, word: impl FnOnce() -> u32) {
        word();
    }
}

fn run_ours<'c>(
    _: Causes,
    _: &crate::ours::Counting<'c, Devices>,
    log: &'c JournalLog<Devices, Mark>,
) -> Result<Made, String> {
    with_mac_parts(log, |mut parts| {
        let _leaves = mac_entry(&mut parts.events, &mut Hears);
        // Before the MAC is let go, which stops its timers.
        Ok(Made::accesses(log))
    })
}

/// How ours differs from the vendor's `wDev_ProcessFiq`, computed from the vendor's steps:
///
/// 1. **Nothing but the first bank is asked, and nothing else is cleared.** The vendor reads at
///    each turn the second bank's status and the power bank's status and raw words too; then he clears
///    the color collision of the second, and in the power bank what he read of both. Ours
///    keeps the second bank and the power bank closed, so neither enters it. SOURCE: the owner's
///    word, 2026-12-24.
/// 2. **Another cause behind the clear is left for an entry of its own.** The vendor turns until he
///    finds none. Ours looks once behind each clear, and goes on only for a cause that it cleared:
///    another raises the line again. SOURCE: `HW_WIFIMAC_INTERRUPT_CLEAR_AT_ONCE_20261225`.
/// 3. **A fatal assertion has the RAW word read beside it, before the clear, and ends the entry**, the
///    line closed. The vendor posts it to his task and turns. This item comes from our decision: what
///    raises it is not known, nor whether it rises again behind its clear.
/// 4. **An entry ends behind three looks at a cause that stands**, its line closed. The vendor's turns
///    have no end. No case shows it, for his side would not end. This item comes from our decision.
fn expected(case: Causes, vendor: &[Step]) -> Vec<Step> {
    let mut ours = left_out(vendor, &gone(case));
    if case.first & FATAL != 0 {
        // Behind the sample.
        ours.insert(ours.len().min(1), raw(case.first));
    }
    ours
}

/// The RAW word read as `causes` stand in it.
fn raw(causes: u32) -> Step {
    Step::Access(RawAccess {
        region: regions::wifi_mac::REGION,
        offset: words::INTERRUPT_RAW,
        width: Width::Word,
        direction: Direction::Read,
        value: causes,
    })
}

/// The status of the MAC's second bank.
const SECOND_STATUS: Offset = offset!(interrupt_1_status::OFFSET);

/// The power bank's status, its RAW word and the word that clears it.
const POWER: [Offset; 3] = [
    offset!(power::power_interrupt_status::OFFSET),
    offset!(power::raw::OFFSET),
    offset!(power::clear::OFFSET),
];

/// The vendor's steps that ours leaves out, turn by turn: what he asks of the two other banks at each look, what he
/// clears in them behind each clear of the first, and the turns that ours does not take (2 and 3 of [`expected`]).
pub(super) fn gone(case: Causes) -> Vec<Gone> {
    let of_the_mac = |offset| (regions::wifi_mac::REGION, offset);
    let [status, raised, clear] = POWER.map(|offset| (regions::modem_pwr::REGION, offset));
    let looks = [
        Gone::Read(of_the_mac(SECOND_STATUS)),
        Gone::Read(status),
        Gone::Read(raised),
    ];
    // Nothing stands in the power bank, so he stores zero twice.
    let nothing = Gone::Store {
        place: clear,
        value: 0,
    };
    let clears = [
        Gone::Change {
            place: of_the_mac(words::SECOND_INTERRUPT_CLEAR),
            clears: 0,
            sets: COLOR_COLLISION,
        },
        nothing,
        nothing,
    ];
    let look = Gone::Read(of_the_mac(words::INTERRUPT_STATUS));
    let mut gone = looks.to_vec();
    // Whether the turn is one of ours, from the first look on.
    let mut ours = case.first != 0;
    for (causes, turn) in [(case.first, 0), (case.behind, 1)] {
        if causes == 0 {
            continue;
        }
        if !ours {
            gone.push(Gone::Store {
                place: of_the_mac(words::INTERRUPT_CLEAR),
                value: causes,
            });
        }
        gone.extend(clears);
        // The look behind this clear: a fatal cause ends ours before it, and another cause at it.
        let fatal = causes & FATAL != 0;
        if fatal || !ours {
            gone.push(look);
        }
        ours = ours && !fatal && (turn == 1 || case.behind & !case.first == 0);
        gone.extend(looks);
    }
    gone
}

/// The BSS color's collision, the second bank's one named cause.
const COLOR_COLLISION: u32 = super::mac_start::COLOR_COLLISION;
