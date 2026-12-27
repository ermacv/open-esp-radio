//! The radio's session of these tests, and the registers of its MAC: it answers the port's
//! questions as they are asked, from the notify itself, unless a case holds one back.

use core::cell::{Cell, RefCell};
use core::pin::pin;
use core::task::{Context, Waker};
use std::boxed::Box;
use std::rc::Rc;
use std::sync::Arc;
use std::task::Wake;
use std::vec::Vec;

use oer_ip_espressif_wifi_mac_model::activity::{BusyFor, MacActivityModel};
use oer_ip_espressif_wifi_mac_model::transmit::MacTransmitQueues;
use oer_ip_espressif_wifi_mac_model::walker::{MacReceiveWalker, Reached};
use oer_portable_machine_model::{Answers, AsWritten, JournalLog, Read, Unmarked, Write};
use oer_portable_memory_dma::arena::Refused;
use oer_portable_time_contracts_settle::{SettleCounter, SettleLimit};
use oer_portable_time_values::Duration;
use oer_portable_values_counter::{Reading, Ticks};
use oer_protocols_radio_regulatory::QuarterDbm;
use oer_soc_espressif_esp32s31_hal::layouts::WifiRxDmaDescriptorControl;
use oer_soc_espressif_esp32s31_hal::radio::domain::RadioDomain;
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::client::{ResetMac, WifiOn};
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::registers::WifiRxDmaRegisters;
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::registers::journal::{
    MacParts, with_mac_parts, words,
};
use oer_soc_espressif_esp32s31_hal::radio::phy::frequency::PhyChannelWidth;
use oer_soc_espressif_esp32s31_hal::radio::phy::registers::journal::{
    JournalPlacement, RadioMemories,
};

use super::asks::Asks;
use crate::link::{Home, Link, NoRadio, PortLink, SessionLink, TuneFailed};

/// The memory that it reaches is of another arena in each test.
type Walker = MacReceiveWalker<Rc<dyn Reached>, Edge>;
pub(super) type Model = MacTransmitQueues<MacActivityModel<Walker>>;
pub(super) type Log = JournalLog<Model, Unmarked>;
pub(super) type Mac = JournalPlacement<'static, Model, Unmarked>;

/// Whether the MAC's ready edge comes.
#[derive(Debug)]
pub(super) struct Edge(Rc<Cell<bool>>);

impl Answers for Edge {
    fn written(&self, write: &Write) {
        AsWritten.written(write);
    }
    fn answer(&self, read: &Read) -> u32 {
        match read.region == words::REGION && read.offset == words::COLD_HANDSHAKE {
            true if self.0.get() => u32::MAX,
            true => 0,
            false => read.written(),
        }
    }
}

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
    Reset,
    Home,
}

/// How the MAC came home.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Went {
    Ended,
    NotReady,
}

pub(super) struct Session {
    link: RefCell<SessionLink<Asks, Mac>>,
    /// The MAC's registers: a run's own, since the block's reset leaves nothing of the last.
    log: &'static Cell<&'static Log>,
    memories: Cell<RadioMemories>,
    radio: RefCell<Option<RadioDomain<Mac>>>,
    ready: Rc<Cell<bool>>,
    /// What each MAC's receive walker reaches.
    memory: Rc<dyn Reached>,
    /// How often the ring was served.
    pub(super) services: Cell<u32>,
    /// Whether a run keeps the registers of the last, for a test that keeps the queues' model.
    pub(super) keeps: Cell<bool>,
    /// The question that is not answered.
    pub(super) holds: Cell<Option<Question>>,
    /// Whether none is.
    pub(super) held: Cell<bool>,
    /// The next question for the MAC is refused.
    pub(super) refuses: Cell<bool>,
    /// The cap of the PHY's on the powers of the next channels.
    pub(super) cap: Cell<Option<QuarterDbm>>,
    /// The next channel is not tuned.
    pub(super) detuned: Cell<bool>,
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
    pub(super) fn new(memory: Rc<dyn Reached>) -> (Rc<Self>, PortLink<Asks, Mac>) {
        let link = Box::leak(Box::new(Link::new(|| Asks)));
        let (port, session) = link.split();
        let ready = Rc::new(Cell::new(true));
        let (log, memories) = registers(&ready, Rc::clone(&memory));
        let session = Rc::new(Self {
            link: RefCell::new(session),
            log: Box::leak(Box::new(Cell::new(log))),
            memories: Cell::new(memories),
            radio: RefCell::new(None),
            ready,
            memory,
            services: Cell::new(0),
            keeps: Cell::new(false),
            holds: Cell::new(None),
            held: Cell::new(false),
            refuses: Cell::new(false),
            cap: Cell::new(None),
            detuned: Cell::new(false),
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
    pub(super) fn receiver(&self) -> &'static Walker {
        &self.log().answers().rest.rest
    }

    fn parts(&self) -> MacParts<'static, Model, Unmarked> {
        with_mac_parts(self.log(), self.memories.get(), |parts| parts)
            .expect("each memory holds its block's window")
    }

    /// The MAC's registers, for a test's own steps.
    pub(super) fn access(
        &self,
    ) -> oer_soc_espressif_esp32s31_hal::radio::ieee80211::registers::RadioAccess<Mac> {
        self.parts().access
    }

    /// The PHY failed under the run: the port is told that a stop is needed.
    pub(super) fn needs_stop(&self) {
        self.link.borrow().run.stop.raise();
    }

    /// Whether the MAC's ready edge comes from now on.
    pub(super) fn edge(&self, comes: bool) {
        self.ready.set(comes);
    }

    /// The MAC does not go idle before its reset.
    pub(super) fn stays_busy(&self) {
        self.log().answers().rest.stay(BusyFor::Ever);
    }

    fn holds(&self, question: Question) -> bool {
        self.held.get() || self.holds.get() == Some(question)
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
                && let core::task::Poll::Ready((_, reply)) = pin!(mac.next()).poll(&mut cx)
            {
                answered = true;
                reply.answer(match self.refuses.take() {
                    true => Err(NoRadio::Tracking),
                    false => {
                        let MacParts { radio, access, .. } = self.parts();
                        *self.radio.borrow_mut() = Some(radio);
                        Ok(ResetMac::for_journal(access))
                    }
                });
            }
            if !self.holds(Question::Channel)
                && let core::task::Poll::Ready((_, reply)) = pin!(run.channel.next()).poll(&mut cx)
            {
                answered = true;
                reply.answer(match self.detuned.take() {
                    true => Err(TuneFailed),
                    false => Ok(self.cap.get()),
                });
            }
            if !self.holds(Question::Reset)
                && let core::task::Poll::Ready((mac, reply)) = pin!(run.reset.next()).poll(&mut cx)
            {
                answered = true;
                let mut radio = self.radio.borrow_mut();
                let radio = radio.as_mut().expect("the MAC was lent by it");
                let width = PhyChannelWidth::Mhz20;
                reply.answer(WifiOn::for_journal(radio).reset_halted(mac, width));
            }
            if !self.holds(Question::Home)
                && let core::task::Poll::Ready((home, reply)) = pin!(run.home.next()).poll(&mut cx)
            {
                answered = true;
                self.went.borrow_mut().push(match home {
                    Home::Ended(_) => Went::Ended,
                    Home::NotReady(_) => Went::NotReady,
                });
                if !self.keeps.get() {
                    let (log, memories) = registers(&self.ready, Rc::clone(&self.memory));
                    self.log.set(log);
                    self.memories.set(memories);
                }
                reply.answer(());
            }
            if !answered {
                return;
            }
        }
    }
}

/// The registers of a MAC that no port has, with their journal: a test's own steps.
pub(super) fn apart() -> (
    &'static Log,
    oer_soc_espressif_esp32s31_hal::radio::ieee80211::registers::RadioAccess<Mac>,
) {
    let (log, memories) = registers(&Rc::new(Cell::new(true)), Rc::new(Nowhere));
    let parts =
        with_mac_parts(log, memories, |parts| parts).expect("each memory holds its block's window");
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
fn registers(ready: &Rc<Cell<bool>>, memory: Rc<dyn Reached>) -> (&'static Log, RadioMemories) {
    let busy = BusyFor::Time(Duration::from_micros(3));
    let activity = MacActivityModel::new(
        words::REGION,
        busy,
        MacReceiveWalker::new(words::REGION, memory, Edge(Rc::clone(ready))),
    );
    let mut log = Log::new(MacTransmitQueues::new(
        oer_soc_espressif_esp32s31_testing_models::regions::wifi_mac::REGION,
        activity,
    ));
    let memories = RadioMemories::new(&mut log, 0);
    (Box::leak(Box::new(log)), memories)
}
