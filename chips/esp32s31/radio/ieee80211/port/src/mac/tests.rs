extern crate std;

use std::boxed::Box;
use std::cell::Cell;
use std::vec::Vec;

use oer_chips_esp32s31_hal::radio::ieee80211::registers::{MacInterruptSeen, MacInterruptSeenSet};
use oer_portable_hand_over::{AffineSpscQueue, Latch};

use super::{MacEvents, MacRaise, MacSeen, mac_hand_over, wifi_interrupt};

/// What the tests' bank was told.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Ack {
    Raw(Option<u32>),
    Status(MacInterruptSeenSet),
}

/// The tests' bank: one sample of RAW (its fatal word) and of STATUS.
struct Bank {
    fatal: Option<u32>,
    seen: MacInterruptSeenSet,
    acks: Vec<Ack>,
}

impl MacEvents for Bank {
    type Raw = Option<u32>;
    type Status = MacInterruptSeenSet;

    fn raw(&self) -> Option<u32> {
        self.fatal
    }

    fn status(&self) -> MacInterruptSeenSet {
        self.seen
    }

    fn fatal_word(raw: &Option<u32>) -> Option<u32> {
        *raw
    }

    fn seen(status: &MacInterruptSeenSet) -> MacInterruptSeenSet {
        *status
    }

    fn acknowledge_raw(&mut self, raw: Option<u32>) {
        self.acks.push(Ack::Raw(raw));
    }

    fn acknowledge_status(&mut self, status: MacInterruptSeenSet) {
        self.acks.push(Ack::Status(status));
    }
}

/// The keeper's pends, counted.
#[derive(Default)]
struct Keeper(Cell<u32>);

fn ends() -> (MacRaise<Keeper>, MacSeen) {
    mac_hand_over(
        Box::leak(Box::new(Latch::new())),
        Box::leak(Box::new(AffineSpscQueue::new())),
        Keeper::default(),
    )
}

fn enter(raise: &mut MacRaise<Keeper>, fatal: Option<u32>, seen: MacInterruptSeenSet) -> Vec<Ack> {
    let mut bank = Bank {
        fatal,
        seen,
        acks: Vec::new(),
    };
    wifi_interrupt(&mut bank, raise, |keeper| keeper.0.set(keeper.0.get() + 1));
    bank.acks
}

fn pends(raise: &MacRaise<Keeper>) -> u32 {
    raise.keeper.0.get()
}

#[test]
fn a_receive_is_latched_acknowledged_by_status_and_pends_the_keeper() {
    let (mut raise, mut seen) = ends();
    let sample = MacInterruptSeen::RxSuccess.set();
    assert_eq!(enter(&mut raise, None, sample), [Ack::Status(sample)]);
    assert_eq!(seen.take(), sample);
    assert_eq!(seen.fatal_word(), None);
    assert_eq!(pends(&raise), 1);
}

#[test]
fn an_auxiliary_event_pends_the_keeper_too() {
    let (mut raise, mut seen) = ends();
    let sample = MacInterruptSeen::Auxiliary.set();
    assert_eq!(enter(&mut raise, None, sample), [Ack::Status(sample)]);
    assert_eq!(seen.take(), sample);
    assert_eq!(pends(&raise), 1);
}

#[test]
fn a_transmit_end_is_latched_and_acknowledged_without_pending_the_keeper() {
    let (mut raise, mut seen) = ends();
    let sample = MacInterruptSeen::TxComplete
        .set()
        .union(MacInterruptSeen::Unhandled.set());
    assert_eq!(enter(&mut raise, None, sample), [Ack::Status(sample)]);
    assert_eq!(seen.take(), sample);
    assert_eq!(pends(&raise), 0);
}

#[test]
fn a_fatal_word_is_kept_latched_and_its_raw_sample_acknowledged() {
    let (mut raise, mut seen) = ends();
    let sample = MacInterruptSeen::RxSuccess.set();
    assert_eq!(enter(&mut raise, Some(7), sample), [Ack::Raw(Some(7))]);
    assert_eq!(
        seen.take(),
        sample.union(MacInterruptSeen::FatalAssertion.set())
    );
    assert_eq!(seen.fatal_word(), Some(7));
    assert_eq!(pends(&raise), 1, "the receive sampled with it still pends");
}

#[test]
fn a_second_fatal_word_while_the_first_lies_is_not_kept_and_says_so() {
    let (mut raise, mut seen) = ends();
    let none = MacInterruptSeenSet::default();
    enter(&mut raise, Some(7), none);
    assert_eq!(enter(&mut raise, Some(9), none), [Ack::Raw(Some(9))]);
    assert_eq!(
        seen.take(),
        MacInterruptSeen::FatalAssertion
            .set()
            .union(MacInterruptSeen::FatalWordNotKept.set())
    );
    assert_eq!(seen.fatal_word(), Some(7), "the first is kept");
    // Its reader took it: the next is kept again.
    enter(&mut raise, Some(11), none);
    assert_eq!(seen.take(), MacInterruptSeen::FatalAssertion.set());
    assert_eq!(seen.fatal_word(), Some(11));
    assert_eq!(pends(&raise), 0);
}
