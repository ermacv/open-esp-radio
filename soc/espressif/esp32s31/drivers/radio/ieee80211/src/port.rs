//! The port's receive side over its keeper: the port's own state, its start
//! and stop, and its question of the ring's state, over the keeper's line
//! as the platform's contract gives it
//! ([`LevelTaskLine`](oer_soc_espressif_family_contracts_platform::LevelTaskLine)).

use oer_portable_memory_hand_over::{Answerer, Ask, LatchRaise, LatchTake};
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::init::MacInterruptMask;
use oer_soc_espressif_family_contracts_platform::{LevelTaskLine, LevelWait};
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
    const W: usize,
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
    /// The port's question of the ring's state.
    pub question: Answerer<W>,
}

/// The keeper at rest: the proof of its rest, what its start takes beside
/// the ring, and the port's permit to ask, which only a start hands to
/// [`Running`].
pub struct AtRest<
    K: LevelTaskLine,
    B: 'static,
    P,
    const L: usize,
    const LONGEST: usize,
    const DOWN: usize,
    const SPARES: usize,
    const PLACES: usize,
    const W: usize,
> {
    resting: K::Resting,
    keeper: KeeperParts<B, P, L, LONGEST, DOWN, SPARES, PLACES, W>,
    ask: Ask,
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
    const W: usize,
> AtRest<K, B, P, L, LONGEST, DOWN, SPARES, PLACES, W>
{
    /// The keeper at rest, as the composition's claim makes it once.
    pub fn new(
        resting: K::Resting,
        keeper: KeeperParts<B, P, L, LONGEST, DOWN, SPARES, PLACES, W>,
        ask: Ask,
    ) -> Self {
        Self {
            resting,
            keeper,
            ask,
        }
    }
}

/// The keeper running: the MAC bank unmasked, and the port's permit to
/// ask. Its fields are the port's: only its operations take them.
#[must_use = "a running keeper is stopped by the port's stop"]
pub struct Running<'e, E: BankEnable> {
    unmasked: Unmasked<'e, E>,
    ask: Ask,
}

/// What the port's stop gives back: the bank masked, the keeper at rest,
/// the ring with the walker's edge, the keeper's record and its outcome.
pub struct Stopped<
    'e,
    E: BankEnable,
    K: LevelTaskLine,
    R: KeeperRing<W>,
    P,
    const L: usize,
    const LONGEST: usize,
    const DOWN: usize,
    const SPARES: usize,
    const PLACES: usize,
    const W: usize,
> where
    R::Buffer: 'static,
{
    /// The bank, masked.
    pub bank: Masked<'e, E>,
    /// The keeper at rest.
    pub at: AtRest<K, R::Buffer, P, L, LONGEST, DOWN, SPARES, PLACES, W>,
    /// The ring, in its place.
    pub ring: R,
    /// The walker's edge.
    pub edge: R::Edge,
    /// What the keeper counted.
    pub record: KeeperRecord,
    /// How its run ended.
    pub outcome: KeeperOutcome<R::Control>,
}

/// The port's receive side: its keeper's line and its ends of the queues,
/// the latches and the question. Its own level's wait is its task's, made
/// in its task's future, and given to the call that waits. It stays in its owner's place.
pub struct Receive<
    K: LevelTaskLine,
    B: 'static,
    const L: usize,
    const DOWN: usize,
    const SPARES: usize,
    const PLACES: usize,
    const W: usize,
> {
    line: K,
    /// The port's ends; the units down are its reader's to take and give
    /// back.
    pub ends: PortEnds<B, L, DOWN, SPARES, PLACES, W>,
}

impl<
    K: LevelTaskLine,
    B: 'static,
    const L: usize,
    const DOWN: usize,
    const SPARES: usize,
    const PLACES: usize,
    const W: usize,
> Receive<K, B, L, DOWN, SPARES, PLACES, W>
{
    /// The port over its keeper's line and its ends.
    pub fn new(line: K, ends: PortEnds<B, L, DOWN, SPARES, PLACES, W>) -> Self {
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
        R: KeeperRing<W, Buffer = B>,
        P,
        const LONGEST: usize,
    >(
        &mut self,
        at: AtRest<K, B, P, L, LONGEST, DOWN, SPARES, PLACES, W>,
        ring: R,
        walker: R::Enabled,
        (bank, seen): (Masked<'e, E>, &mut MacSeen),
        mask: MacInterruptMask,
        hart: &K::Hart,
    ) -> Running<'e, E>
    where
        K: LevelTaskLine<Start = KeeperStart<R, P, L, LONGEST, DOWN, SPARES, PLACES, W>>,
    {
        let AtRest {
            resting,
            keeper:
                KeeperParts {
                    ends,
                    orders,
                    indication,
                    pend,
                    question,
                },
            ask,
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
                question,
            },
            hart,
        );
        seen.begin();
        let unmasked = bank.publish(mask);
        Running { unmasked, ask }
    }

    /// The port's stop: the bank masked first, the stop ordered and the
    /// keeper's line pended, its end awaited and its line retired; the
    /// indication its life raised taken, since its outcome says it. Refuses
    /// nothing: what the keeper sent down before its end is still down, for
    /// its reader to give back.
    pub async fn stop<'e, E: BankEnable, R: KeeperRing<W, Buffer = B>, P, const LONGEST: usize>(
        &mut self,
        running: Running<'e, E>,
        hart: &K::Hart,
    ) -> Stopped<'e, E, K, R, P, L, LONGEST, DOWN, SPARES, PLACES, W>
    where
        K: LevelTaskLine<
                Start = KeeperStart<R, P, L, LONGEST, DOWN, SPARES, PLACES, W>,
                Output = KeeperEnd<R, P, L, LONGEST, DOWN, SPARES, PLACES, W>,
            >,
    {
        let Running { unmasked, ask } = running;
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
            question,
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
                    question,
                },
                ask,
            },
            ring,
            edge,
            record,
            outcome,
        }
    }

    /// The ring's state, asked of the running keeper with the permit its
    /// run holds: its line pended, and its one answer awaited through `own`,
    /// the waiting task's own level; the run back with the permit.
    pub async fn report<'e, E: BankEnable>(
        &mut self,
        running: Running<'e, E>,
        hart: &K::Hart,
        own: &impl LevelWait,
    ) -> ([u32; W], Running<'e, E>) {
        let Running { unmasked, ask } = running;
        let mut asked = self.ends.question.ask(ask);
        self.line.pend(hart);
        loop {
            match self.ends.question.answer(asked) {
                Ok((words, ask)) => return (words, Running { unmasked, ask }),
                Err(out) => asked = out,
            }
            // The keeper's answer raises this task.
            own.next_entry().await;
        }
    }
}

#[cfg(test)]
mod tests;
