//! Who asks the port's task to run, and by which code: the MAC's handler, entered through an
//! interrupt table of the tests; a loan that comes home; the session. Each request is counted where
//! the driver or the memory makes it, and nothing here makes one.

use core::cell::{Cell, RefCell};
use core::task::Context;
use std::boxed::Box;
use std::sync::{Mutex, Once, PoisonError};

use oer_ip_espressif_wifi_mac_block::events::MacInterruptSeenSet;
use oer_portable_memory_hand_over::QueueNotify;
use oer_protocols_ieee80211_testing_conformance::Asked;
use oer_soc_espressif_family_interrupt_table::{Entry, Here, Leaves, Router};

use crate::mac::tests::{FakeController, InterruptTable, WholePart, WholeToken, tokens};
use crate::mac::{Behind, HandlerPend, MacEvents, MacRaise, wifi_interrupt};

std::thread_local! {
    /// The requests since they were asked for last, of the test that this thread runs.
    static ASKED: Cell<u32> = const { Cell::new(0) };
    /// What the MAC's handler raises in, and what its bank shows at the next entry.
    static HANDLER: RefCell<Option<(MacRaise<Asks, Asks>, Bank)>> = const { RefCell::new(None) };
}

/// A request that the port's task runs: what pends its line in an image.
#[derive(Clone, Copy, Debug)]
pub(super) struct Asks;

impl Asks {
    /// The task is asked to run.
    pub(super) fn ask() {
        ASKED.set(ASKED.get() + 1);
    }

    /// Whether it was since this was asked last.
    pub(super) fn taken() -> Asked {
        match ASKED.take() {
            0 => Asked::Nothing,
            _ => Asked::ToRun,
        }
    }
}

/// The session's: its task polls at every entry, so nobody registers.
impl QueueNotify for Asks {
    fn register(&self, _: &mut Context<'_>) {}
    fn notify(&self) {
        Self::ask();
    }
}

impl<R: Entry> HandlerPend<R> for Asks {
    fn pend(&self, _: &Here<'_, R>) {
        Self::ask();
    }
}

/// The MAC's bank: it shows this until it is acknowledged.
struct Bank(MacInterruptSeenSet);

impl MacEvents for Bank {
    type Status = MacInterruptSeenSet;
    type Cleared = MacInterruptSeenSet;

    fn status(&self) -> MacInterruptSeenSet {
        self.0
    }
    fn seen(status: &MacInterruptSeenSet) -> MacInterruptSeenSet {
        *status
    }
    fn acknowledge(&mut self, status: MacInterruptSeenSet) -> MacInterruptSeenSet {
        self.0 = MacInterruptSeenSet::EMPTY;
        status
    }
    fn behind(status: &MacInterruptSeenSet, cleared: MacInterruptSeenSet) -> Behind {
        match status.intersection(cleared).is_empty() {
            true => Behind::Down,
            false => Behind::UpAgain,
        }
    }
    fn raw_word(&self) -> u32 {
        0xfa7a1
    }
}

/// The driver's handler over the bank and the raise of this thread's test.
pub(crate) fn entered(here: Here<'_, WholeToken>) -> Leaves {
    HANDLER.with_borrow_mut(|handler| {
        let (raise, bank) = handler.as_mut().expect("a bench has its handler");
        wifi_interrupt(bank, raise, here)
    })
}

/// The handler of a new bench raises in `raise`.
pub(super) fn listens(raise: MacRaise<Asks, Asks>) {
    HANDLER.set(Some((raise, Bank(MacInterruptSeenSet::EMPTY))));
}

/// The MAC raises `seen`, and its line enters the handler.
pub(super) fn rises(seen: MacInterruptSeenSet) {
    static BOUND: Once = Once::new();
    /// The line enters once at a time, and the tests run beside each other.
    static LINE: Mutex<()> = Mutex::new(());
    BOUND.call_once(|| {
        let token = tokens(|tokens| tokens.whole.take()).expect("bound once");
        let router: &'static _ = Box::leak(Box::new(Router::<_, 0, _>::install(
            FakeController::<0>::new(),
            InterruptTable,
        )));
        Box::leak(Box::new(router.bind(token, WholePart)));
    });
    HANDLER.with_borrow_mut(|handler| {
        let (_, bank) = handler.as_mut().expect("a bench has its handler");
        bank.0 = seen;
    });
    let _line = LINE.lock().unwrap_or_else(PoisonError::into_inner);
    oer_soc_espressif_family_interrupt_table::__enter!(WholeToken);
}
