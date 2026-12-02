//! The handler over the interrupt table's fixtures: its entry's vector
//! lends the part and the witness, and the keeper's pend is a real `Pend`
//! over a line of the tests that counts its pends.

extern crate std;

use core::sync::atomic::{AtomicU32, Ordering};
use std::boxed::Box;
use std::sync::Mutex;
use std::vec::Vec;

use oer_chips_esp32s31_hal::radio::ieee80211::registers::{MacInterruptSeen, MacInterruptSeenSet};
use oer_chips_family_platform_interrupt_table::{Here, Pend, PendLine, Router, WithPend};
use oer_portable_hand_over::{AffineSpscQueue, Latch};

use super::{KeeperPendOn, MacEvents, MacRaise, mac_hand_over, wifi_interrupt};

oer_chips_family_platform_interrupt_table::__fake_parts!();
oer_chips_family_platform_interrupt_table::__fake_controller!();

/// What the tests' bank was told.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Ack {
    Raw(Option<u32>),
    Status(MacInterruptSeenSet),
}

/// The sample the bank gives at its next entry, and what it was told.
static FATAL: Mutex<Option<u32>> = Mutex::new(None);
static SEEN: Mutex<MacInterruptSeenSet> = Mutex::new(MacInterruptSeenSet::empty());
static ACKS: Mutex<Vec<Ack>> = Mutex::new(Vec::new());

/// The tests' MAC bank: one sample of RAW (its fatal word) and of STATUS.
pub struct Bank;

impl oer_chips_family_platform_interrupt_table::InterruptSource for Bank {
    const SOURCE: u16 = 3;
}

impl MacEvents for Bank {
    type Raw = Option<u32>;
    type Status = MacInterruptSeenSet;

    fn raw(&self) -> Option<u32> {
        *FATAL.lock().unwrap()
    }

    fn status(&self) -> MacInterruptSeenSet {
        *SEEN.lock().unwrap()
    }

    fn fatal_word(raw: &Option<u32>) -> Option<u32> {
        *raw
    }

    fn seen(status: &MacInterruptSeenSet) -> MacInterruptSeenSet {
        *status
    }

    fn acknowledge_raw(&mut self, raw: Option<u32>) {
        ACKS.lock().unwrap().push(Ack::Raw(raw));
    }

    fn acknowledge_status(&mut self, status: MacInterruptSeenSet) {
        ACKS.lock().unwrap().push(Ack::Status(status));
    }
}

/// The keeper's line of the tests: its pends counted.
pub struct KeeperLine;
static PENDS: AtomicU32 = AtomicU32::new(0);

impl PendLine<0> for KeeperLine {
    const LINE: u8 = 34;
    fn pend(&self, _hart: &oer_portable_riscv::OnHart<0>) {
        PENDS.fetch_add(1, Ordering::Relaxed);
    }
}

/// The MAC entry's part: the bank and what its handler raises.
pub type MacPart = WithPend<Bank, MacRaise<KeeperToken, MacToken, RadioToken, KeeperLine>>;

/// The MAC entry's handler: the port's, with the entry's witness.
pub fn on_mac(part: &mut MacPart, here: Here<'_, MacToken>) {
    wifi_interrupt(&mut part.part, &mut part.pend, here);
}

pub fn on_keeper(_: &mut KeeperPart) {}

oer_chips_family_platform_interrupt_table::interrupt_table! {
    lines: FAKE_LINES,
    handler_attributes: [];
    contexts { radio_executor: 2; keeper: 3; mac: 4; }
    radio: RadioToken = RadioIrq => OnExecutor, line 17, context radio_executor, hart 0, Executor;
    mac: MacToken = MacPart => on_mac, with here, line 21, context mac, hart 0, Hardware;
    keeper: KeeperToken = KeeperPart => on_keeper, line 34, context keeper, hart 0, LevelTask;
}

/// One entry of the MAC line with `fatal` and `seen` sampled: what the bank
/// was told and the keeper's pends it made.
fn enter(fatal: Option<u32>, seen: MacInterruptSeenSet) -> (Vec<Ack>, u32) {
    *FATAL.lock().unwrap() = fatal;
    *SEEN.lock().unwrap() = seen;
    ACKS.lock().unwrap().clear();
    let before = PENDS.load(Ordering::Relaxed);
    MacToken::__handler();
    let acks = ACKS.lock().unwrap().clone();
    (acks, PENDS.load(Ordering::Relaxed) - before)
}

#[test]
fn each_kind_of_sample_is_latched_acknowledged_and_pends_the_keeper_as_it_names() {
    let mut router = Router::<_, 0, _>::install(FakeController::new(0), InterruptTable)
        .expect("a fresh fake installs");
    let tokens = Interrupts::take().expect("the tokens, once");
    let keeper = router
        .bind(tokens.keeper, KeeperPart::default())
        .expect("the keeper binds");
    let (raise, mut seen) = mac_hand_over(
        Box::leak(Box::new(Latch::new())),
        Box::leak(Box::new(AffineSpscQueue::new())),
        Pend::new(&keeper, KeeperLine),
        KeeperPendOn::ReceiveAndAuxiliary,
    );
    let _mac = router
        .bind(
            tokens.mac,
            WithPend {
                part: Bank,
                pend: raise,
            },
        )
        .expect("the MAC entry binds");
    let none = MacInterruptSeenSet::default();

    // A receive: latched, its STATUS sample acknowledged, the keeper pended.
    let rx = MacInterruptSeen::RxSuccess.set();
    assert_eq!(enter(None, rx), (std::vec![Ack::Status(rx)], 1));
    assert_eq!(seen.take(), rx);
    assert_eq!(seen.fatal_word(), None);

    // An auxiliary event pends the keeper too.
    let auxiliary = MacInterruptSeen::Auxiliary.set();
    assert_eq!(
        enter(None, auxiliary),
        (std::vec![Ack::Status(auxiliary)], 1)
    );
    assert_eq!(seen.take(), auxiliary);

    // A transmit's end and an unhandled cause: latched, no pend.
    let other = MacInterruptSeen::TxComplete
        .set()
        .union(MacInterruptSeen::Unhandled.set());
    assert_eq!(enter(None, other), (std::vec![Ack::Status(other)], 0));
    assert_eq!(seen.take(), other);

    // A fatal word with a receive: kept, latched, its RAW sample
    // acknowledged, and the receive still pends.
    assert_eq!(enter(Some(7), rx), (std::vec![Ack::Raw(Some(7))], 1));
    assert_eq!(
        seen.take(),
        rx.union(MacInterruptSeen::FatalAssertion.set())
    );

    // A second fatal word while the first lies: not kept, and said so.
    assert_eq!(enter(Some(9), none), (std::vec![Ack::Raw(Some(9))], 0));
    assert_eq!(
        seen.take(),
        MacInterruptSeen::FatalAssertion
            .set()
            .union(MacInterruptSeen::FatalWordNotKept.set())
    );
    assert_eq!(seen.fatal_word(), Some(7), "the first is kept");

    // Its reader took it: the next is kept again.
    assert_eq!(enter(Some(11), none), (std::vec![Ack::Raw(Some(11))], 0));
    assert_eq!(seen.take(), MacInterruptSeen::FatalAssertion.set());
    assert_eq!(seen.fatal_word(), Some(11));
}

#[test]
fn an_auxiliary_event_pends_the_keeper_only_where_the_composition_names_it() {
    let rx = MacInterruptSeen::RxSuccess.set();
    let auxiliary = MacInterruptSeen::Auxiliary.set();
    let other = MacInterruptSeen::TxComplete.set();
    for pend_on in [KeeperPendOn::ReceiveAndAuxiliary, KeeperPendOn::Receive] {
        assert!(pend_on.pends(rx), "{pend_on:?}: a receive pends");
        assert!(pend_on.pends(rx.union(auxiliary)), "{pend_on:?}: with it");
        assert!(
            !pend_on.pends(other),
            "{pend_on:?}: a transmit's end does not"
        );
    }
    assert!(KeeperPendOn::ReceiveAndAuxiliary.pends(auxiliary));
    assert!(!KeeperPendOn::Receive.pends(auxiliary));
}
