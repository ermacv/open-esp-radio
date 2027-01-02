//! The radio's session of these tests, and the registers of its MAC: it answers the port's
//! questions as they are asked, from the notify itself, unless a case holds one back.

use crate::hooked::at_reset;
use core::cell::{Cell, RefCell};
use core::pin::pin;
use core::task::{Context, Waker};
use oer_soc_espressif_esp32s31_testing_models::regions;
use std::boxed::Box;
use std::rc::Rc;
use std::sync::Arc;
use std::task::Wake;
use std::vec::Vec;

use crate::client::WifiOn;
use crate::hooked::{MacParts, with_mac_parts};
use crate::over_phy::{ClocksAndPhy, clocks_and_phy};
use crate::registers::WifiRxDmaRegisters;
use oer_ip_espressif_wifi_bb_block::channel::PhyChannelWidth;
use oer_ip_espressif_wifi_mac_model::Receiver;
use oer_ip_espressif_wifi_mac_model::activity::{BusyFor, IDLE_BEHIND_A_STOP};
use oer_ip_espressif_wifi_mac_model::interrupts::MacInterruptBank;
use oer_ip_espressif_wifi_mac_model::walker::Reached;
use oer_portable_machine_model::JournalPlaces;
use oer_portable_machine_model::{JournalLog, Unmarked, host_idle::HostIdle};
use oer_portable_memory_dma::arena::Refused;
use oer_portable_time_contracts_settle::{SettleCounter, SettleLimit};
use oer_portable_values_bounded::bits::U32;
use oer_portable_values_counter::{Reading, Ticks};
use oer_protocols_radio_regulatory::QuarterDbm;
use oer_soc_espressif_esp32s31_root::layouts::WifiRxDmaDescriptorControl;
use oer_soc_espressif_esp32s31_testing_models::air::Air;

use super::asks::{Asks, Events};
use crate::link::{Home, Link, NoRadio, PortLink, RfFailed, SessionLink, TuneFailed};

/// The memory that its receive walker reaches is of another arena in each test.
pub(super) type Model = oer_ip_espressif_wifi_mac_model::Mac<Rc<dyn Reached>, Air>;
pub(super) type Log = JournalLog<Model, Unmarked>;
pub(super) type Mac = JournalPlaces<'static, Model, Unmarked>;

/// The port's counter: the time of whatever registers the MAC has now.
#[derive(Clone, Copy)]
pub(super) struct OfNow(&'static Cell<&'static Log>);

impl SettleCounter for OfNow {
    type Counter = <Log as SettleCounter>::Counter;
    fn cycles(&self, limit: SettleLimit) -> Ticks<Self::Counter> {
        self.0.get().cycles(limit)
    }
    fn sample(&self) -> Reading<Self::Counter> {
        self.0.get().sample()
    }
}

/// A question of the port's.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Question {
    Mac,
    Channel,
    Rf,
    Reset,
    Home,
}

/// How the MAC came home.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Went {
    Ended,
    NotReady,
}

/// What failed in the session's pass.
pub(super) const PASS: &str = "a pass";

pub(super) struct Session {
    link: RefCell<SessionLink<Asks, &'static str, Mac>>,
    /// The MAC's registers: a run's own, since the block's reset leaves nothing of the last.
    log: &'static Cell<&'static Log>,
    radio: RefCell<Option<ClocksAndPhy<Mac>>>,
    /// Whether each MAC's ready edge comes.
    ready: Cell<bool>,
    /// What each MAC's receive walker reaches.
    memory: Rc<dyn Reached>,
    /// How often the ring was served.
    pub(super) services: Cell<u32>,
    /// What lands behind the next walk of the ring, before its caller goes on.
    pub(super) behind: RefCell<Option<Vec<u8>>>,
    /// Whether a run keeps the registers of the last, for a test that keeps the queues' model.
    pub(super) keeps: Cell<bool>,
    /// The question that is not answered.
    pub(super) holds: Cell<Option<Question>>,
    /// Whether none is.
    pub(super) held: Cell<bool>,
    /// The question that is let go once: the session's future is dropped with it.
    pub(super) lets_go: Cell<Option<Question>>,
    /// The next question for the MAC is refused.
    pub(super) refuses: Cell<bool>,
    /// The cap of the PHY's on the powers of the next channels.
    pub(super) cap: Cell<Option<QuarterDbm>>,
    /// The next channel is not tuned.
    pub(super) detuned: Cell<bool>,
    /// The next turn of RF fails.
    pub(super) stuck: Cell<bool>,
    /// How each MAC came home.
    pub(super) went: RefCell<Vec<Went>>,
}

std::thread_local! {
    /// The session of the test that this thread runs.
    static OF_TEST: RefCell<Option<Rc<Session>>> = const { RefCell::new(None) };
}

/// The session's waker: a notify runs it.
struct Asked;
impl Wake for Asked {
    fn wake(self: Arc<Self>) {
        let session = OF_TEST.with_borrow(Clone::clone);
        if let Some(session) = session {
            session.answers();
        }
    }
}

impl Session {
    /// The session and the port's ends of its link.
    pub(super) fn new(memory: Rc<dyn Reached>) -> (Rc<Self>, PortLink<Asks, &'static str, Mac>) {
        let link = Box::leak(Box::new(Link::new(|| Asks)));
        let (port, session) = link.split();
        let log = registers(Rc::clone(&memory));
        let session = Rc::new(Self {
            link: RefCell::new(session),
            log: Box::leak(Box::new(Cell::new(log))),
            radio: RefCell::new(None),
            ready: Cell::new(true),
            memory,
            services: Cell::new(0),
            behind: RefCell::new(None),
            keeps: Cell::new(false),
            holds: Cell::new(None),
            held: Cell::new(false),
            lets_go: Cell::new(None),
            refuses: Cell::new(false),
            cap: Cell::new(None),
            detuned: Cell::new(false),
            stuck: Cell::new(false),
            went: RefCell::new(Vec::new()),
        });
        OF_TEST.set(Some(Rc::clone(&session)));
        session.answers();
        (session, port)
    }

    /// The journal of the registers that the MAC has now.
    pub(super) fn log(&self) -> &'static Log {
        self.log.get()
    }

    pub(super) fn counter(&self) -> OfNow {
        OfNow(self.log)
    }

    /// The walker's registers of the MAC that is lent.
    pub(super) fn walker(&self) -> WifiRxDmaRegisters<Mac> {
        self.parts().walker
    }

    /// The MAC's receive walker.
    pub(super) fn receiver(&self) -> &'static Receiver<Rc<dyn Reached>, Air> {
        self.log().answers().receiver()
    }

    /// What the radio hears.
    pub(super) fn air(&self) -> &'static Air {
        &self.interrupts().rest
    }

    /// The MAC's first interrupt bank.
    pub(super) fn interrupts(&self) -> &'static MacInterruptBank<Air> {
        self.log().answers().interrupts()
    }

    /// The same bank's words that the MAC's handler has.
    pub(super) fn events(&self) -> Events {
        self.parts().events
    }

    fn parts(&self) -> MacParts<'static, JournalLog<Model>> {
        with_mac_parts(self.log(), |parts| parts)
    }

    /// The MAC's registers, for a test's own steps.
    pub(super) fn access(&self) -> crate::registers::RadioAccess<Mac> {
        self.parts().access
    }

    /// The PHY failed under the run: the port is told that a stop is needed.
    pub(super) fn needs_stop(&self) {
        self.link.borrow_mut().run.stop.raise(PASS);
    }

    /// Whether the MAC's ready edge comes from now on.
    pub(super) fn edge(&self, comes: bool) {
        self.ready.set(comes);
        self.log().answers().ready().comes(edge(comes));
    }

    /// The MAC does not go idle before its reset.
    pub(super) fn stays_busy(&self) {
        self.log().answers().activity().stay(BusyFor::Ever);
    }

    fn holds(&self, question: Question) -> bool {
        self.held.get() || self.holds.get() == Some(question)
    }

    /// Whether `question` is let go now.
    fn let_go(&self, question: Question) -> bool {
        let lets_go = self.lets_go.get() == Some(question);
        if lets_go {
            self.lets_go.set(None);
        }
        lets_go
    }

    /// Answer what is asked and not held back.
    pub(super) fn answers(&self) {
        // Called from its own answers' wakes too: whoever answers goes on.
        let Ok(mut link) = self.link.try_borrow_mut() else {
            return;
        };
        let waker = Waker::from(Arc::new(Asked));
        let mut cx = Context::from_waker(&waker);
        let SessionLink { mac, run } = &mut *link;
        loop {
            let mut answered = false;
            if !self.holds(Question::Mac)
                && let core::task::Poll::Ready(reply) = pin!(mac.next()).poll(&mut cx)
            {
                if self.let_go(Question::Mac) {
                    drop(reply);
                    continue;
                }
                answered = true;
                reply.give(match self.refuses.take() {
                    true => Err(NoRadio::Tracking),
                    false => {
                        *self.radio.borrow_mut() = Some(clocks_and_phy(self.log()));
                        Ok(at_reset(self.parts().access))
                    }
                });
            }
            if !self.holds(Question::Channel)
                && let core::task::Poll::Ready(reply) = pin!(run.channel.next()).poll(&mut cx)
            {
                if self.let_go(Question::Channel) {
                    drop(reply);
                    continue;
                }
                answered = true;
                reply.give(match self.detuned.take() {
                    true => Err(TuneFailed),
                    false => Ok(self.cap.get()),
                });
            }
            if !self.holds(Question::Rf)
                && let core::task::Poll::Ready(reply) = pin!(run.rf.next()).poll(&mut cx)
            {
                if self.let_go(Question::Rf) {
                    drop(reply);
                    continue;
                }
                answered = true;
                reply.give(match self.stuck.take() {
                    true => Err(RfFailed),
                    false => Ok(()),
                });
            }
            if !self.holds(Question::Reset)
                && let core::task::Poll::Ready(reply) = pin!(run.reset.next()).poll(&mut cx)
            {
                if self.let_go(Question::Reset) {
                    drop(reply);
                    continue;
                }
                answered = true;
                let mut radio = self.radio.borrow_mut();
                let radio = radio.as_mut().expect("the MAC was lent by it");
                let width = PhyChannelWidth::Mhz20;
                reply.answer(|mac| (WifiOn::opened(radio, &()).reset_halted(mac, width), ()));
            }
            if !self.holds(Question::Home)
                && let core::task::Poll::Ready(reply) = pin!(run.home.next()).poll(&mut cx)
            {
                if self.let_go(Question::Home) {
                    drop(reply);
                    continue;
                }
                answered = true;
                self.went.borrow_mut().push(reply.look(|home| match home {
                    Home::Ended(_) => Went::Ended,
                    Home::NotReady(_) => Went::NotReady,
                }));
                if !self.keeps.get() {
                    let log = registers(Rc::clone(&self.memory));
                    log.answers().ready().comes(edge(self.ready.get()));
                    self.log.set(log);
                }
                reply.give(());
            }
            if !answered {
                return;
            }
        }
    }
}

/// The MAC's ready edge at the first look, or never.
const fn edge(comes: bool) -> HostIdle {
    match comes {
        true => HostIdle::AtFirstRead,
        false => HostIdle::NeverAfterCommand,
    }
}

/// The registers of a MAC that no port has, with their journal: a test's own steps.
pub(super) fn apart() -> (&'static Log, crate::registers::RadioAccess<Mac>) {
    let log = registers(Rc::new(Nowhere));
    let parts = with_mac_parts(log, |parts| parts);
    (log, parts.access)
}

/// The memory of a MAC that has no ring.
pub(super) struct Nowhere;

impl Reached for Nowhere {
    fn descriptor(&self, _: u32) -> Option<(WifiRxDmaDescriptorControl, u32)> {
        None
    }
    fn complete(&self, _: u32, _: &[u8], _: WifiRxDmaDescriptorControl) -> Result<(), Refused> {
        Err(Refused::Outside)
    }
}

/// A MAC's registers at its reset.
fn registers(memory: Rc<dyn Reached>) -> &'static Log {
    let busy = BusyFor::Time(IDLE_BEHIND_A_STOP);
    let log = Log::new(Model::at_reset(
        regions::wifi_mac::REGION,
        memory,
        busy,
        // The device decides nothing by them.
        oer_ip_espressif_wifi_mac_model::transmit::Unrecorded::ZERO,
        // The MAC's time wraps early in a run. No code of ours reads the receiver's status beside the noise floor.
        Air::new(u32::MAX - 4, U32::ZERO),
    ));
    Box::leak(Box::new(log))
}
