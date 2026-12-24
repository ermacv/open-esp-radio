//! The port's receive side over its keeper: the port's own state, its start and
//! its stop, over the keeper's line as the platform's contract gives it
//! ([`LevelTaskLine`](oer_soc_espressif_family_contracts_platform::LevelTaskLine)).

use oer_portable_memory_hand_over::{LatchRaise, LatchTake};
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::init::MacInterruptMask;
use oer_soc_espressif_family_contracts_platform::LevelTaskLine;
use oer_soc_espressif_family_radio_ieee80211_receive_keeper::Ends;

use crate::{
    BankEnable, Indication, KeeperEnd, KeeperOutcome, KeeperRecord, KeeperRing, KeeperStart,
    MacSeen, Masked, Order, Orders, PortEnds, Unmasked,
};

/// What the keeper's start takes beside the ring, while it is at rest.
pub struct KeeperParts<
    B: 'static,
    P,
    const L: usize,
    const LONGEST: usize,
    const DOWN: usize,
    const SPARES: usize,
    const PLACES: usize,
> {
    /// The keeper's ends of the three queues.
    pub ends: Ends<'static, 'static, B, L, LONGEST, DOWN, SPARES, PLACES>,
    /// What the port orders.
    pub orders: LatchTake<Orders>,
    /// The keeper's indication.
    pub indication: LatchRaise<Indication>,
    /// The pend of the port's task, which the keeper's future makes its
    /// raise of from its own level.
    pub pend: P,
}

/// The keeper at rest: the proof of its rest and what its start takes beside
/// the ring.
pub struct AtRest<
    K: LevelTaskLine,
    B: 'static,
    P,
    const L: usize,
    const LONGEST: usize,
    const DOWN: usize,
    const SPARES: usize,
    const PLACES: usize,
> {
    resting: K::Resting,
    keeper: KeeperParts<B, P, L, LONGEST, DOWN, SPARES, PLACES>,
}

impl<
    K: LevelTaskLine,
    B: 'static,
    P,
    const L: usize,
    const LONGEST: usize,
    const DOWN: usize,
    const SPARES: usize,
    const PLACES: usize,
> AtRest<K, B, P, L, LONGEST, DOWN, SPARES, PLACES>
{
    /// The keeper at rest, as the composition's claim makes it once.
    pub fn new(
        resting: K::Resting,
        keeper: KeeperParts<B, P, L, LONGEST, DOWN, SPARES, PLACES>,
    ) -> Self {
        Self { resting, keeper }
    }
}

/// The keeper running: the MAC bank unmasked. The field is the port's: only its
/// operations take it.
#[must_use = "a running keeper is stopped by the port's stop"]
pub struct Running<'e, E: BankEnable> {
    unmasked: Unmasked<'e, E>,
}

/// What the port's stop gives back: the bank masked, the keeper at rest,
/// the ring with the walker's edge, the keeper's record and its outcome.
pub struct Stopped<
    'e,
    E: BankEnable,
    K: LevelTaskLine,
    R: KeeperRing,
    P,
    const L: usize,
    const LONGEST: usize,
    const DOWN: usize,
    const SPARES: usize,
    const PLACES: usize,
> where
    R::Buffer: 'static,
{
    /// The bank, masked.
    pub bank: Masked<'e, E>,
    /// The keeper at rest.
    pub at: AtRest<K, R::Buffer, P, L, LONGEST, DOWN, SPARES, PLACES>,
    /// The ring, in its place.
    pub ring: R,
    /// The walker's edge.
    pub edge: R::Edge,
    /// What the keeper counted.
    pub record: KeeperRecord,
    /// How its run ended.
    pub outcome: KeeperOutcome<R::Control>,
}

/// The port's receive side: its keeper's line and its ends of the queues and
/// the latches. Its own level's wait is its task's, made in its task's future,
/// and given to the call that waits. It stays in its owner's place.
pub struct Receive<
    K: LevelTaskLine,
    B: 'static,
    const L: usize,
    const DOWN: usize,
    const SPARES: usize,
    const PLACES: usize,
> {
    line: K,
    /// The port's ends; the units down are its reader's to take and give
    /// back.
    pub ends: PortEnds<B, L, DOWN, SPARES, PLACES>,
}

impl<
    K: LevelTaskLine,
    B: 'static,
    const L: usize,
    const DOWN: usize,
    const SPARES: usize,
    const PLACES: usize,
> Receive<K, B, L, DOWN, SPARES, PLACES>
{
    /// The port over its keeper's line and its ends.
    pub fn new(line: K, ends: PortEnds<B, L, DOWN, SPARES, PLACES>) -> Self {
        Self { line, ends }
    }

    /// Pend the keeper: spares or places went up.
    pub fn pend(&self, hart: &K::Hart) {
        self.line.pend(hart);
    }

    /// The port's start over the published ring, its walker enabled: the
    /// keeper started with it (the acceptance point), what the handler latched
    /// in an ended run let go (`seen`), then the bank's mask published. The
    /// bank is masked since before the MAC's cold preparation: the handler has
    /// no keeper to pend until here. Refuses nothing.
    pub fn start<
        'e,
        E: BankEnable<Mask = MacInterruptMask>,
        R: KeeperRing<Buffer = B>,
        P,
        const LONGEST: usize,
    >(
        &mut self,
        at: AtRest<K, B, P, L, LONGEST, DOWN, SPARES, PLACES>,
        ring: R,
        walker: R::Enabled,
        (bank, seen): (Masked<'e, E>, &mut MacSeen),
        mask: MacInterruptMask,
        hart: &K::Hart,
    ) -> Running<'e, E>
    where
        K: LevelTaskLine<Start = KeeperStart<R, P, L, LONGEST, DOWN, SPARES, PLACES>>,
    {
        let AtRest {
            resting,
            keeper:
                KeeperParts {
                    ends,
                    orders,
                    indication,
                    pend,
                },
        } = at;
        self.line.start(
            resting,
            KeeperStart {
                ring,
                walker,
                ends,
                orders,
                indication,
                pend,
            },
            hart,
        );
        seen.begin();
        let unmasked = bank.publish(mask);
        Running { unmasked }
    }

    /// The port's stop: the bank masked first, the stop ordered and the
    /// keeper's line pended, its end awaited and its line retired; the
    /// indication its life raised taken, since its outcome says it. Refuses
    /// nothing: what the keeper sent down before its end is still down, for
    /// its reader to give back.
    pub async fn stop<'e, E: BankEnable, R: KeeperRing<Buffer = B>, P, const LONGEST: usize>(
        &mut self,
        running: Running<'e, E>,
        hart: &K::Hart,
    ) -> Stopped<'e, E, K, R, P, L, LONGEST, DOWN, SPARES, PLACES>
    where
        K: LevelTaskLine<
                Start = KeeperStart<R, P, L, LONGEST, DOWN, SPARES, PLACES>,
                Output = KeeperEnd<R, P, L, LONGEST, DOWN, SPARES, PLACES>,
            >,
    {
        let Running { unmasked } = running;
        let bank = unmasked.mask();
        self.ends.orders.raise(Order::Stop.set());
        self.line.pend(hart);
        let (ended, end) = self.line.ended().await;
        let resting = self.line.retire(ended, hart);
        // The stop empties the latch: an anomaly raised before it is
        // answered by this stop.
        self.ends.indication.take();
        let KeeperEnd {
            ring,
            edge,
            ends,
            orders,
            indication,
            pend,
            record,
            outcome,
        } = end;
        Stopped {
            bank,
            at: AtRest {
                resting,
                keeper: KeeperParts {
                    ends,
                    orders,
                    indication,
                    pend,
                },
            },
            ring,
            edge,
            record,
            outcome,
        }
    }
}

#[cfg(test)]
mod tests;
