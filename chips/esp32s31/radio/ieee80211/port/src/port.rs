//! The port's receive side over its keeper: the port's own state, its start
//! and stop, and its question of the ring's state, over the keeper's line
//! as the port uses it ([`KeeperLine`]).

use core::future::Future;

use oer_chips_esp32s31_hal::radio::ieee80211::init::MacInterruptMask;
use oer_portable_hand_over::{Answerer, Ask, LatchRaise, LatchTake};
use oer_portable_receive_keeper::Ends;

use crate::{
    BankEnable, Indication, KeeperEnd, KeeperOutcome, KeeperRecord, KeeperRing, KeeperStart,
    Masked, Orders, PortEnds, Unmasked,
};

/// The keeper's line as the port uses it: a start with the proof of its
/// rest, a pend, its end awaited, and its retirement, which gives the proof
/// of rest again. The composition implements it over its level task's line
/// and pend; the hart's proof is its own.
pub trait KeeperLine {
    /// The proof that the port runs where the line's operations may.
    type Hart;
    /// The proof of the keeper's rest.
    type Resting;
    /// The proof of the keeper's end.
    type Ended;
    /// What the keeper is started with.
    type Start;
    /// What its end gives back.
    type Output;

    /// Start the keeper with `start`: the line enabled and pended.
    fn start(&mut self, resting: Self::Resting, start: Self::Start, hart: &Self::Hart);
    /// Pend the keeper's line.
    fn pend(&self, hart: &Self::Hart);
    /// The keeper's end: its output, once its future returned.
    fn ended(&mut self) -> impl Future<Output = (Self::Ended, Self::Output)>;
    /// Retire the ended keeper: its line disabled; the proof of its rest.
    fn retire(&mut self, ended: Self::Ended, hart: &Self::Hart) -> Self::Resting;
}

/// What the keeper's start takes beside the ring, while it is at rest.
pub struct KeeperParts<
    B: 'static,
    U,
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
    /// The raise of the port's task.
    pub raise: U,
    /// The port's question of the ring's state.
    pub question: Answerer<W>,
}

/// The keeper at rest: the proof of its rest, what its start takes beside
/// the ring, and the port's permit to ask, which only a start hands to
/// [`Running`].
pub struct AtRest<
    K: KeeperLine,
    B: 'static,
    U,
    const L: usize,
    const LONGEST: usize,
    const DOWN: usize,
    const SPARES: usize,
    const PLACES: usize,
    const W: usize,
> {
    resting: K::Resting,
    keeper: KeeperParts<B, U, L, LONGEST, DOWN, SPARES, PLACES, W>,
    ask: Ask,
}

impl<
    K: KeeperLine,
    B: 'static,
    U,
    const L: usize,
    const LONGEST: usize,
    const DOWN: usize,
    const SPARES: usize,
    const PLACES: usize,
    const W: usize,
> AtRest<K, B, U, L, LONGEST, DOWN, SPARES, PLACES, W>
{
    /// The keeper at rest, as the composition's claim makes it once.
    pub fn new(
        resting: K::Resting,
        keeper: KeeperParts<B, U, L, LONGEST, DOWN, SPARES, PLACES, W>,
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
    K: KeeperLine,
    R: KeeperRing<W>,
    U,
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
    pub at: AtRest<K, R::Buffer, U, L, LONGEST, DOWN, SPARES, PLACES, W>,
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
/// the latches and the question. It stays in its owner's place.
pub struct Receive<
    K: KeeperLine,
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
    K: KeeperLine,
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
    /// keeper started with it (the acceptance point), then the bank's mask
    /// published. Refuses nothing.
    pub fn start<'e, E: BankEnable, R: KeeperRing<W, Buffer = B>, U, const LONGEST: usize>(
        &mut self,
        at: AtRest<K, B, U, L, LONGEST, DOWN, SPARES, PLACES, W>,
        ring: R,
        walker: R::Enabled,
        bank: Masked<'e, E>,
        mask: MacInterruptMask,
        hart: &K::Hart,
    ) -> Running<'e, E>
    where
        K: KeeperLine<Start = KeeperStart<R, U, L, LONGEST, DOWN, SPARES, PLACES, W>>,
    {
        let AtRest {
            resting,
            keeper:
                KeeperParts {
                    ends,
                    orders,
                    indication,
                    raise,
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
                raise,
                question,
            },
            hart,
        );
        let unmasked = bank.publish(mask);
        Running { unmasked, ask }
    }

    /// The port's stop: the bank masked first, the stop ordered and the
    /// keeper's line pended, its end awaited and its line retired; the
    /// indication its life raised taken, since its outcome says it. Refuses
    /// nothing: what the keeper sent down before its end is still down, for
    /// its reader to give back.
    pub async fn stop<'e, E: BankEnable, R: KeeperRing<W, Buffer = B>, U, const LONGEST: usize>(
        &mut self,
        running: Running<'e, E>,
        hart: &K::Hart,
    ) -> Stopped<'e, E, K, R, U, L, LONGEST, DOWN, SPARES, PLACES, W>
    where
        K: KeeperLine<
                Start = KeeperStart<R, U, L, LONGEST, DOWN, SPARES, PLACES, W>,
                Output = KeeperEnd<R, U, L, LONGEST, DOWN, SPARES, PLACES, W>,
            >,
    {
        let Running { unmasked, ask } = running;
        let bank = unmasked.mask();
        self.ends.orders.raise(Orders::STOP);
        self.line.pend(hart);
        let (ended, end) = self.line.ended().await;
        let resting = self.line.retire(ended, hart);
        let Indication(_) = self.ends.indication.take();
        let KeeperEnd {
            ring,
            edge,
            ends,
            orders,
            indication,
            raise,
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
                    raise,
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
    /// run holds: its line pended, and its one answer awaited; the run back
    /// with the permit.
    pub async fn report<'e, E: BankEnable>(
        &mut self,
        running: Running<'e, E>,
        hart: &K::Hart,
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
            oer_portable_memory::next_entry().await;
        }
    }
}

#[cfg(test)]
mod tests;
