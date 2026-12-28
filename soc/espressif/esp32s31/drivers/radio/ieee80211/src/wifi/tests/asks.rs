//! Who asks the port's task to run, and by which code: the MAC's handler, entered through an
//! interrupt table of the tests; a loan that comes home; the session. Each request is counted where
//! the driver or the memory makes it, and nothing here makes one.

use core::cell::{Cell, RefCell};
use core::task::Context;
use std::boxed::Box;
use std::sync::{Arc, Mutex, Once, PoisonError};
use std::task::{Wake, Waker};

use oer_portable_memory_hand_over::QueueNotify;
use oer_protocols_ieee80211_testing_conformance::Asked;
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::registers::MacInterruptEventRegisters;
use oer_soc_espressif_family_interrupt_table::{Entry, Here, Leaves, Router};

use crate::mac::tests::{FakeController, InterruptTable, WholePart, WholeToken, tokens};
use crate::mac::{HandlerPend, MacRaise, wifi_interrupt};

use super::session::Mac;

/// The words of the MAC's first interrupt bank that its handler has.
pub(super) type Events = MacInterruptEventRegisters<Mac>;

std::thread_local! {
    /// The requests since they were asked for last, of the test that this thread runs.
    static ASKED: Cell<u32> = const { Cell::new(0) };
    /// What the MAC's handler raises in, and its bank's words.
    static HANDLER: RefCell<Option<(MacRaise<Asks, Asks>, Events)>> = const { RefCell::new(None) };
}

/// A request that the port's task runs: what pends its line in an image.
#[derive(Clone, Copy, Debug)]
pub(super) struct Asks;

impl Asks {
    /// The task is asked to run.
    pub(super) fn ask() {
        ASKED.set(ASKED.get() + 1);
    }

    /// The waker of the port's task, which pends its line.
    pub(super) fn waker() -> Waker {
        Waker::from(Arc::new(Self))
    }

    /// Whether it was since this was asked last.
    pub(super) fn taken() -> Asked {
        match ASKED.take() {
            0 => Asked::Nothing,
            _ => Asked::ToRun,
        }
    }
}

impl Wake for Asks {
    fn wake(self: Arc<Self>) {
        Self::ask();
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

/// The driver's handler over the bank and the raise of this thread's test.
pub(crate) fn entered(here: Here<'_, WholeToken>) -> Leaves {
    HANDLER.with_borrow_mut(|handler| {
        let (raise, events) = handler.as_mut().expect("a bench has its handler");
        wifi_interrupt(events, raise, here)
    })
}

/// The handler of a new bench raises in `raise`, over the bank of `events`.
pub(super) fn listens(raise: MacRaise<Asks, Asks>, events: Events) {
    HANDLER.set(Some((raise, events)));
}

/// The MAC's line enters the handler, over the bank of `events`: a MAC that was reset has new ones.
pub(super) fn enters(events: Events) {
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
        handler.as_mut().expect("a bench has its handler").1 = events;
    });
    let _line = LINE.lock().unwrap_or_else(PoisonError::into_inner);
    oer_soc_espressif_family_interrupt_table::__enter!(WholeToken);
}
