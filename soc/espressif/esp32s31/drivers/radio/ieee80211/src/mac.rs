//! The MAC bank's interrupt handler and what it raises: the latch of what it
//! saw, the first fatal word kept, the pend of whoever serves the receive ring
//! and the pend of the port's task.

use oer_ip_espressif_wifi_mac_block::events::{
    Behind, MacEvents, MacInterruptSeen, MacInterruptSeenSet,
};
use oer_portable_memory_hand_over::{
    AffineSpscQueue, AffineSpscReceiver, AffineSpscSender, Latch, LatchRaise, LatchTake,
};
use oer_soc_espressif_family_interrupt_table::{
    Closed, Entry, Here, Leaves, LineByte, Open, Pend, PendLine,
};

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

/// What the port's task is pended for: the ends of a chain that the transmit device takes, a lost
/// collision of two queues among them, and each way an entry leaves its line closed.
const PORTS: MacInterruptSeenSet = MacInterruptSeen::TxComplete
    .set()
    .union(MacInterruptSeen::TxTimeout.set())
    .union(MacInterruptSeen::TxQueueCollision.set())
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

/// Who hears what an entry over the MAC's bank saw.
pub trait HandlerRaise {
    /// It saw `seen`.
    fn raise(&mut self, seen: MacInterruptSeenSet);
    /// It saw `seen`, a fatal assertion among them. `word` reads the RAW word beside it, for a place
    /// that is free to keep it.
    fn raise_fatal(&mut self, seen: MacInterruptSeenSet, word: impl FnOnce() -> u32);
}

/// The MAC bank's handler: one entry over it ([`mac_entry`]), which pends from this handler's witness
/// (`here`): who serves the ring for a receive (`Received`), the port's task for a
/// chain's end and for what closes the line.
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
    mac_entry(events, &mut Witnessed { raise, here })
}

/// One entry over the MAC's bank: STATUS sampled, what it holds raised and acknowledged. Then STATUS
/// again: another cause that rose meanwhile enters by itself.
///
/// It leaves its line closed ([`Leaves::Stands`]), and says so to the port:
///
/// - at once for a fatal assertion, with the RAW word kept beside it, the first until its reader
///   takes it; a later one is seen as `FatalWordNotKept`. What raises the assertion is not known,
///   nor whether it rises again behind its clear;
/// - for a cause that rose again behind each of [`LOOKS`] clears;
/// - for a first sample that held nothing.
///
/// Where it parts from the vendor's handler: the pair `mac-interrupt` (`tools/vendor/run`).
pub fn mac_entry<E: MacEvents, H: HandlerRaise>(events: &mut E, hears: &mut H) -> Leaves {
    let mut status = events.status();
    let mut seen = E::seen(&status);
    if seen.is_empty() {
        hears.raise(MacInterruptSeen::Nothing.set());
        return Leaves::Stands;
    }
    for _ in 0..LOOKS {
        if seen.contains(MacInterruptSeen::FatalAssertion) {
            hears.raise_fatal(seen, || events.raw_word());
            events.acknowledge(status);
            return Leaves::Stands;
        }
        hears.raise(seen);
        let cleared = events.acknowledge(status);
        status = events.status();
        match E::behind(&status, cleared) {
            Behind::Down => return Leaves::Over,
            Behind::UpAgain => seen = E::seen(&status),
        }
    }
    hears.raise(MacInterruptSeen::Standing.set());
    Leaves::Stands
}

/// The raise of a handler, by the witness of its entry.
struct Witnessed<'r, 'call, S, P, R> {
    raise: &'r mut MacRaise<S, P>,
    here: Here<'call, R>,
}

impl<S, P, R> HandlerRaise for Witnessed<'_, '_, S, P, R>
where
    R: Entry,
    S: HandlerPend<R>,
    P: HandlerPend<R>,
{
    fn raise(&mut self, seen: MacInterruptSeenSet) {
        self.raise.raise(seen, &self.here);
    }

    fn raise_fatal(&mut self, seen: MacInterruptSeenSet, word: impl FnOnce() -> u32) {
        let kept = match self.raise.fatal.try_reserve() {
            Ok(permit) => {
                permit.send(word());
                seen
            }
            // A reservation refused: an earlier word is kept.
            Err(_) => seen.union(MacInterruptSeen::FatalWordNotKept.set()),
        };
        self.raise.raise(kept, &self.here);
    }
}

impl<S, P> MacRaise<S, P> {
    /// Latch `seen`, and pend whom it is for.
    fn raise<R: Entry>(&mut self, seen: MacInterruptSeenSet, here: &Here<'_, R>)
    where
        S: HandlerPend<R>,
        P: HandlerPend<R>,
    {
        self.seen.raise(seen);
        #[cfg(target_arch = "riscv32")]
        oer_portable_machine_riscv::passes::tick(if seen.contains(MacInterruptSeen::Received) {
            6
        } else if seen.contains(MacInterruptSeen::Nothing) {
            7
        } else {
            8
        });
        #[cfg(target_arch = "riscv32")]
        if !seen
            .intersection(
                MacInterruptSeen::TxComplete
                    .set()
                    .union(MacInterruptSeen::TxTimeout.set())
                    .union(MacInterruptSeen::TxQueueCollision.set()),
            )
            .is_empty()
        {
            oer_portable_machine_riscv::passes::chain_ended();
        }
        // The unit lies in the ring as its cause rises, and none rises behind the answer.
        // SOURCE: HW_WIFIMAC_RECEIVE_BY_5_AND_24_20261229, HW_WIFIMAC_HE_RECEIVE_BY_24_20261230.
        if seen.contains(MacInterruptSeen::Received) {
            self.ring.pend(here);
        }
        if !seen.intersection(PORTS).is_empty() {
            self.port.pend(here);
        }
    }
}

#[cfg(test)]
pub(crate) mod tests;
