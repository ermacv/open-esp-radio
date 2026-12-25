//! The MAC bank's interrupt handler and what it raises: the latch of what it
//! saw, the first fatal word kept, the pend of whoever serves the receive ring
//! and the pend of the port's task.

use oer_portable_memory_hand_over::{
    AffineSpscQueue, AffineSpscReceiver, AffineSpscSender, Latch, LatchRaise, LatchTake,
};
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::registers::{
    MacInterruptSeen, MacInterruptSeenSet,
};
use oer_soc_espressif_esp32s31_hal::system::owner::MacInterruptEventRegisters;
use oer_soc_espressif_esp32s31_hal::types::{ClearedMacInterrupts, MacInterruptSnapshot};
use oer_soc_espressif_family_interrupt_table::{
    Closed, Entry, Here, Leaves, LineByte, Open, Pend, PendLine,
};

/// What a look behind a clear found of the causes that were cleared.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Behind {
    /// Each is down. Another cause may be up.
    Down,
    /// One is up again.
    UpAgain,
}

/// The MAC bank's event words as its handler reads them: samples of STATUS, each acknowledged
/// alone, and RAW beside a fatal assertion. The HAL's event registers are the product's; a test
/// gives its own.
pub trait MacEvents {
    /// A sample of STATUS.
    type Status;
    /// What an acknowledgement cleared.
    type Cleared: Copy;
    /// Sample STATUS.
    fn status(&self) -> Self::Status;
    /// What a sample holds.
    fn seen(status: &Self::Status) -> MacInterruptSeenSet;
    /// Acknowledge a sample.
    fn acknowledge(&mut self, status: Self::Status) -> Self::Cleared;
    /// What a sample behind the clear of `cleared` says of its causes.
    fn behind(status: &Self::Status, cleared: Self::Cleared) -> Behind;
    /// The whole RAW word: what stands beside a fatal assertion.
    fn raw_word(&self) -> u32;
}

impl MacEvents for MacInterruptEventRegisters {
    type Status = MacInterruptSnapshot;
    type Cleared = ClearedMacInterrupts;

    fn status(&self) -> MacInterruptSnapshot {
        self.mac_interrupt_status()
    }

    fn seen(status: &MacInterruptSnapshot) -> MacInterruptSeenSet {
        status.observation().seen()
    }

    fn acknowledge(&mut self, status: MacInterruptSnapshot) -> ClearedMacInterrupts {
        self.acknowledge_mac_interrupts(status)
    }

    fn behind(status: &MacInterruptSnapshot, cleared: ClearedMacInterrupts) -> Behind {
        if status.holds_again(cleared) {
            Behind::UpAgain
        } else {
            Behind::Down
        }
    }

    fn raw_word(&self) -> u32 {
        self.mac_interrupt_raw_word()
    }
}

/// The line of the MAC's handler while it is closed: what a start takes and a stop gives back.
/// The interrupt table's [`Closed`] is the product's.
pub trait ClosedLine: Sized {
    /// The line while it is open; let go, it closes.
    type Open: OpenLine<Closed = Self>;
    /// Open it.
    fn open(self) -> Self::Open;
}

/// The line of the MAC's handler while it is open.
pub trait OpenLine {
    /// The line while it is closed.
    type Closed;
    /// Open it again behind an entry that closed it.
    fn again(&self);
    /// Close it.
    fn close(self) -> Self::Closed;
}

/// No handler and no line: a port that polls its MAC. What its banks raise enters nobody.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NoHandler;

impl ClosedLine for NoHandler {
    type Open = Self;
    fn open(self) -> Self {
        self
    }
}

impl OpenLine for NoHandler {
    type Closed = Self;
    fn again(&self) {}
    fn close(self) -> Self {
        self
    }
}

impl<'l, E: Entry, const HART: u8> ClosedLine for Closed<'l, E, HART>
where
    E::Byte: LineByte<HART>,
{
    type Open = Open<'l, E, HART>;
    fn open(self) -> Open<'l, E, HART> {
        Self::open(self)
    }
}

impl<'l, E: Entry, const HART: u8> OpenLine for Open<'l, E, HART>
where
    E::Byte: LineByte<HART>,
{
    type Closed = Closed<'l, E, HART>;
    fn again(&self) {
        Self::again(self);
    }
    fn close(self) -> Closed<'l, E, HART> {
        Self::close(self)
    }
}

/// A task that the MAC handler of entry `R` pends from its own witness: the interrupt table's
/// [`Pend`] of one.
pub trait HandlerPend<R: Entry> {
    /// Pend it.
    fn pend(&self, here: &Here<'_, R>);
}

impl<T: Entry, R: Entry, X: Entry, L: PendLine<0>> HandlerPend<R> for Pend<T, R, X, L, 0> {
    fn pend(&self, here: &Here<'_, R>) {
        self.from_handler(here);
    }
}

/// What the MAC handler raises: the latch of what it saw, the first fatal
/// word (a queue of depth one: a reservation refused means an earlier word
/// is kept), and two pends: `ring` of the task that serves the receive ring, `port` of the
/// port's. Where the port's task serves the ring itself, both are of its line.
pub struct MacRaise<S, P> {
    seen: LatchRaise<MacInterruptSeenSet>,
    fatal: AffineSpscSender<'static, u32, 1>,
    ring: S,
    port: P,
}

/// What the MAC handler raised, as its reader takes it.
pub struct MacSeen {
    pub(crate) seen: LatchTake<MacInterruptSeenSet>,
    pub(crate) fatal: AffineSpscReceiver<'static, u32, 1>,
}

impl MacSeen {
    /// Empty it for a run that begins: what lies there is an ended run's.
    pub fn begin(&mut self) {
        self.take();
        self.fatal_word();
    }

    /// The last step of a run's start: what lies here let go, then the handler's line open. Whom
    /// the handler pends runs before it.
    pub fn listen<L: ClosedLine>(&mut self, line: L) -> L::Open {
        self.begin();
        line.open()
    }

    /// Everything the handler saw since the last take.
    pub fn take(&mut self) -> MacInterruptSeenSet {
        self.seen.take()
    }

    /// The fatal word kept, the place free again for the next.
    pub fn fatal_word(&mut self) -> Option<u32> {
        self.fatal.try_receive().ok()
    }
}

/// The handler's two ends over their places, split once, with the pends of who serves the ring
/// and of the port's task.
pub fn mac_hand_over<S, P>(
    seen: &'static mut Latch<MacInterruptSeenSet>,
    fatal: &'static mut AffineSpscQueue<u32, 1>,
    ring: S,
    port: P,
) -> (MacRaise<S, P>, MacSeen) {
    let (raise, take) = seen.split();
    let (send, receive) = fatal.split();
    (
        MacRaise {
            seen: raise,
            fatal: send,
            ring,
            port,
        },
        MacSeen {
            seen: take,
            fatal: receive,
        },
    )
}

/// What the port's task is pended for: the ends of a chain that the transmit device takes, and
/// each way an entry leaves its line closed. A collision of two queues is none of them: the
/// bank's enable holds its cause closed, and the device has no such end.
const PORTS: MacInterruptSeenSet = MacInterruptSeen::TxComplete
    .set()
    .union(MacInterruptSeen::TxTimeout.set())
    .union(LEFT);

/// How an entry says that its line is closed, which the port answers ([`Needs::look`]).
///
/// [`Needs::look`]: crate::life::Needs::look
const LEFT: MacInterruptSeenSet = MacInterruptSeen::FatalAssertion
    .set()
    .union(MacInterruptSeen::Standing.set())
    .union(MacInterruptSeen::Nothing.set());

/// How often an entry looks at STATUS behind a clear before it says that a cause stands.
///
/// One look tells whether a clear acted: a cleared cause is down at the first read behind the
/// clear, 1 000 of 1 000. SOURCE: HW_WIFIMAC_INTERRUPT_CLEAR_AT_ONCE_20261225. The two more let
/// events of one cause that come close behind each other pass as what they are.
pub const LOOKS: usize = 3;

/// The MAC bank's handler: STATUS sampled, what it holds latched and acknowledged, and pended from
/// this handler's witness (`here`): who serves the ring for a receive (`RxSuccess` or
/// `Auxiliary`), the port's task for a chain's end and for what closes the line. Then STATUS again:
/// another cause that rose meanwhile enters by itself.
///
/// It leaves its line closed ([`Leaves::Stands`]), and says so to the port:
///
/// - at once for a fatal assertion, with the RAW word kept beside it, the first until its reader
///   takes it; a later one is seen as `FatalWordNotKept`. What raises the assertion is not known,
///   nor whether it rises again behind its clear;
/// - for a cause that rose again behind each of [`LOOKS`] clears;
/// - for a first sample that held nothing.
pub fn wifi_interrupt<E, R, S, P>(
    events: &mut E,
    raise: &mut MacRaise<S, P>,
    here: Here<'_, R>,
) -> Leaves
where
    E: MacEvents,
    R: Entry,
    S: HandlerPend<R>,
    P: HandlerPend<R>,
{
    let mut status = events.status();
    let mut seen = E::seen(&status);
    if seen.is_empty() {
        raise.raise(MacInterruptSeen::Nothing.set(), &here);
        return Leaves::Stands;
    }
    for _ in 0..LOOKS {
        if seen.contains(MacInterruptSeen::FatalAssertion) {
            let kept = match raise.fatal.try_reserve() {
                Ok(permit) => {
                    permit.send(events.raw_word());
                    seen
                }
                // A reservation refused: an earlier word is kept.
                Err(_) => seen.union(MacInterruptSeen::FatalWordNotKept.set()),
            };
            raise.raise(kept, &here);
            events.acknowledge(status);
            return Leaves::Stands;
        }
        raise.raise(seen, &here);
        let cleared = events.acknowledge(status);
        status = events.status();
        match E::behind(&status, cleared) {
            Behind::Down => return Leaves::Over,
            Behind::UpAgain => seen = E::seen(&status),
        }
    }
    raise.raise(MacInterruptSeen::Standing.set(), &here);
    Leaves::Stands
}

impl<S, P> MacRaise<S, P> {
    /// Latch `seen`, and pend whom it is for.
    fn raise<R: Entry>(&mut self, seen: MacInterruptSeenSet, here: &Here<'_, R>)
    where
        S: HandlerPend<R>,
        P: HandlerPend<R>,
    {
        self.seen.raise(seen);
        // `Auxiliary` pends the ring's server too, not `RxSuccess` alone (the vendor's
        // choice): for an addressed, acknowledged frame its entry comes first,
        // often with the unit complete in the ring, and the `RxSuccess` entry
        // 11 878 to 12 390 cycles later at 54 Mb/s and 17 170 to 18 408 at
        // 6 Mb/s (37 to 58 us at 320 cycles a us), the time of the response on
        // air.
        // SOURCE: HW_RX_AUXILIARY_BEFORE_RX_SUCCESS_20261202.
        if seen.contains(MacInterruptSeen::RxSuccess) || seen.contains(MacInterruptSeen::Auxiliary)
        {
            self.ring.pend(here);
        }
        if !seen.intersection(PORTS).is_empty() {
            self.port.pend(here);
        }
    }
}

#[cfg(test)]
mod tests;
