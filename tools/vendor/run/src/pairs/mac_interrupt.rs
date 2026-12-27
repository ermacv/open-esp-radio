//! The pair of `wDev_ProcessFiq`: one entry of the MAC's interrupt, against ours (`mac_entry`, which
//! `wifi_interrupt` calls with its raise), over a bank whose causes stand until they are cleared.
//!
//! **What is compared is what is done to the bank.** The vendor serves each cause in the handler
//! itself, or posts it to his task; ours latches what it saw and pends the task of a level. Those
//! calls are answered here, and ours's raise hears and does nothing.
//!
//! It is the ROM's copy, which the firmware's link takes.

use oer_analysis_journal_run::planes::Mark;
use oer_analysis_journal_run::run::Answered;
use oer_ip_espressif_wifi_mac_block::events::MacInterruptSeenSet;
use oer_ip_espressif_wifi_mac_block::registers::status;
use oer_ip_espressif_wifi_mac_model::words;
use oer_portable_machine_model::{Access, Direction, JournalLog};
use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::{HandlerRaise, mac_entry};
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::registers::journal::with_mac_parts;
use oer_soc_espressif_esp32s31_hal::radio::phy::registers::journal::RadioMemories;
use oer_soc_espressif_esp32s31_testing_models::regions;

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
        causes(status::RX_ASSOCIATED_AUXILIARY_24_MASK, 0),
        // The same cause again, and another.
        causes(RX, RX),
        causes(RX, TX),
        causes(FATAL, 0),
        causes(FATAL | RX, 0),
        causes(0, 0),
    ],
    fill: 0,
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
    let devices = super::mac_quiet::models(case);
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
    memories: RadioMemories,
) -> Result<Made, String> {
    with_mac_parts(log, memories, |mut parts| {
        let _leaves = mac_entry(&mut parts.events, &mut Hears);
        // Before the MAC is let go, which stops its timers.
        Made::accesses(log)
    })
    .map_err(|error| format!("{error:?}"))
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
    let mut bank = vendor.iter().filter_map(|step| match step {
        Step::Access(access)
            if access.region == regions::wifi_mac::REGION
                && [words::INTERRUPT_STATUS, words::INTERRUPT_CLEAR].contains(&access.offset) =>
        {
            Some(*access)
        }
        _ => None,
    });
    let mut ours: Vec<Access> = Vec::new();
    if case.first & FATAL != 0 {
        let sampled = bank.next();
        ours.extend(sampled);
        ours.extend(sampled.map(|sampled| Access {
            offset: words::INTERRUPT_RAW,
            direction: Direction::Read,
            value: case.first,
            ..sampled
        }));
        ours.extend(bank.next());
    } else if case.behind & !case.first != 0 {
        // The sample, its clear and the look behind it.
        ours.extend(bank.take(3));
    } else {
        ours.extend(bank);
    }
    ours.into_iter().map(Step::Access).collect()
}
