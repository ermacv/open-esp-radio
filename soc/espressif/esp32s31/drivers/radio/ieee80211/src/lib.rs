#![no_std]
#![forbid(unsafe_code)]
#![cfg_attr(
    test,
    allow(
        clippy::disallowed_methods,
        clippy::disallowed_macros,
        clippy::disallowed_types,
        clippy::arithmetic_side_effects,
        reason = "test code: what the in-tests options of clippy.toml do not cover"
    )
)]

//! The ESP32-S31 Wi-Fi port's receive side: the HAL's receive ring served by
//! its keeper, a level's task above the port's, and the port's start and
//! stop around it.
//!
//! - The **keeper** ([`keep`]) is a level task's future, started with the
//!   walker enabled by the port's start. It serves the ring once an entry (the walk's
//!   units through [`oer_soc_espressif_family_radio_ieee80211_receive_keeper`]'s queues), and gives the
//!   CPU up until its next entry. Its line is pended by the MAC handler
//!   above it, for a receive, and by the port below it, for spares and
//!   places given back and for its stop. It raises the port's task for
//!   what it sent down.
//! - An **anomaly** of the walk (what the hardware must not do) raises one
//!   indication with no payload ([`Indication`]) and ends the keeper's
//!   service: its outcome keeps it ([`KeeperOutcome`]), given with its end.
//! - Each interrupt bank's enable word is held as a guard ([`Masked`],
//!   [`Unmasked`]) whose drop masks every source.
//! - The MAC's run ([`run`]) is a place whose view offers what its state
//!   allows: the quiet around a move of the channel, the release after it,
//!   and from every state the halt whose end is the block's reset.
//! - The port ([`Receive`]) starts the keeper with the published ring (the
//!   acceptance point) and then publishes the bank's mask; its stop masks
//!   the bank, raises [`Order::Stop`], pends the keeper's line, awaits its
//!   end and retires the line. It works over the platform's contract of a
//!   level task's line
//!   ([`LevelTaskLine`](oer_soc_espressif_family_contracts_platform::LevelTaskLine)),
//!   and the keeper over its level's raise and wait
//!   ([`LevelRun`](oer_soc_espressif_family_contracts_platform::LevelRun)); the
//!   executor implements both.
//!
//! The keeper is written over [`KeeperRing`], which the HAL's ring
//! implements ([`HalRing`]); the port names no other chip.

#[cfg(test)]
extern crate std;

use oer_portable_memory_hand_over::{
    AffineSpscReceiver, AffineSpscSender, Answerer, Asker, LatchRaise, LatchTake,
};
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::init::MacInterruptMask;
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::registers::MacPlacement;
use oer_soc_espressif_esp32s31_hal::system::owner::MacInterruptEnable;
use oer_soc_espressif_family_contracts_platform::LevelRun;
use oer_soc_espressif_family_radio_ieee80211_receive_keeper::{Down, Ends, Place, Served, Stop};
use oer_soc_espressif_family_radio_ieee80211_receive_list::{Anomaly, RebindBlocked};

pub mod link;
mod mac;
mod port;
pub mod received;
mod ring;
pub mod run;
pub mod transmit;
pub use mac::{MacEvents, MacRaise, MacSeen, mac_hand_over, wifi_interrupt};
pub use port::{AtRest, KeeperParts, Receive, Running, Stopped};
pub use ring::{HalRing, RingWords};

use oer_portable_values_bounded::Set;

#[cfg(test)]
mod tests;

oer_portable_values_bounded::members! {
    /// An order of the port to its keeper.
    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    pub enum Order {
        /// End the service: the walker's edge, and the keeper's end.
        Stop,
    }
}

/// What the port orders its keeper, as the orders' latch holds them.
pub type Orders = Set<Order>;

oer_portable_values_bounded::members! {
    /// What the keeper indicates to the port. An indication carries no
    /// payload; what was observed is the keeper's outcome
    /// ([`KeeperOutcome`]), given with its end.
    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    pub enum Indicated {
        /// The walk saw what the hardware must not do.
        Anomaly,
    }
}

/// The keeper's indications to the port, as their latch holds them.
pub type Indication = Set<Indicated>;

/// One service of a ring: what the keeper served and the walk's end.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Service<C> {
    /// The keeper's report of the service.
    pub served: Served<RebindBlocked>,
    /// The walk's end: `Ok`, or the anomaly the order observed.
    pub end: Result<(), Anomaly<C>>,
}

/// The ring a keeper serves: its walker's edge, its state read for the
/// port, and one service over the keeper's queues. The port's start enables
/// the walker and the MAC's receive before the keeper's start.
pub trait KeeperRing<const W: usize> {
    /// The proof the walker is enabled.
    type Enabled;
    /// The walker's edge, which the MAC's stop request takes.
    type Edge;
    /// A buffer's handle.
    type Buffer;
    /// A descriptor's control word, as an anomaly keeps it.
    type Control: Copy;

    /// The walker's edge.
    fn stop(&mut self, enabled: Self::Enabled) -> Self::Edge;
    /// The ring's state as `W` words, read for its port's question.
    fn report(&mut self) -> [u32; W];
    /// One service of the ring over `ends`.
    fn serve<
        const L: usize,
        const LONGEST: usize,
        const DOWN: usize,
        const SPARES: usize,
        const PLACES: usize,
    >(
        &mut self,
        ends: &mut Ends<'static, 'static, Self::Buffer, L, LONGEST, DOWN, SPARES, PLACES>,
    ) -> Service<Self::Control>;
}

/// What the keeper counted over its run: its diagnostic record, returned
/// with its end.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct KeeperRecord {
    /// Its entries.
    pub entries: u32,
    /// Single units rebound and sent down.
    pub rebound: u32,
    /// Chains joined and sent down.
    pub joined: u32,
    /// Chains longer than a place, discarded.
    pub longer: u32,
    /// Services that left a unit for want of a spare.
    pub no_spare: u32,
    /// Services that left a chain for want of a place.
    pub no_place: u32,
    /// Services that found the down queue full.
    pub down_full: u32,
    /// Services that left a unit for the walk's reason.
    pub blocked: u32,
}

/// How a keeper's run ended.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum KeeperOutcome<C> {
    /// Its stop, with no anomaly seen.
    Stopped,
    /// Its stop, after the anomaly it kept: nothing was served after it.
    AfterAnomaly(Anomaly<C>),
}

impl KeeperRecord {
    /// A service counted.
    fn count(&mut self, served: &Served<RebindBlocked>) {
        self.rebound = self.rebound.saturating_add(served.rebound);
        self.joined = self.joined.saturating_add(served.joined);
        self.longer = self.longer.saturating_add(served.longer);
        let stop = match served.stop {
            Stop::Walked => None,
            Stop::DownFull => Some(&mut self.down_full),
            Stop::NoSpare => Some(&mut self.no_spare),
            Stop::NoPlace => Some(&mut self.no_place),
            Stop::Blocked(_) => Some(&mut self.blocked),
        };
        if let Some(count) = stop {
            *count = count.saturating_add(1);
        }
    }
}

/// What a keeper is started with: the ring in its place (a handle), the
/// walker's start, its ends of the queues and latches, and the pend of the
/// port's task, a datum its future makes its raise of.
pub struct KeeperStart<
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
    /// The published ring.
    pub ring: R,
    /// The proof its walker is enabled.
    pub walker: R::Enabled,
    /// The keeper's ends of the three queues.
    pub ends: Ends<'static, 'static, R::Buffer, L, LONGEST, DOWN, SPARES, PLACES>,
    /// What the port orders.
    pub orders: LatchTake<Orders>,
    /// The keeper's indication.
    pub indication: LatchRaise<Indication>,
    /// The pend of the port's task.
    pub pend: P,
    /// The port's question of the ring's state.
    pub question: Answerer<W>,
}

/// What a keeper's end gives back: everything its start took, the walker's
/// edge for its start, what it counted and its outcome.
pub struct KeeperEnd<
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
    /// The ring, in its place.
    pub ring: R,
    /// The walker's edge.
    pub edge: R::Edge,
    /// The keeper's ends of the three queues.
    pub ends: Ends<'static, 'static, R::Buffer, L, LONGEST, DOWN, SPARES, PLACES>,
    /// What the port orders.
    pub orders: LatchTake<Orders>,
    /// The keeper's indication.
    pub indication: LatchRaise<Indication>,
    /// The pend of the port's task.
    pub pend: P,
    /// The port's question of the ring's state.
    pub question: Answerer<W>,
    /// What it counted.
    pub record: KeeperRecord,
    /// How its run ended.
    pub outcome: KeeperOutcome<R::Control>,
}

/// The keeper: at each entry the port's question of the ring's state
/// answered and one service, until the port's stop, which makes the
/// walker's edge and ends it. It raises the port for what a service sent
/// down, for an answer, and once for an anomaly. After the anomaly it
/// serves nothing more and raises nothing more for it (the port learns of
/// it from the indication); it still answers the port's question and waits
/// for its stop. No timer and no wait but the next entry. Its raise of the
/// port is made by `raise` from the pend its start carries, and given back
/// as that pend with its end.
pub async fn keep<
    R: KeeperRing<W>,
    P,
    U: LevelRun + Into<P>,
    const L: usize,
    const LONGEST: usize,
    const DOWN: usize,
    const SPARES: usize,
    const PLACES: usize,
    const W: usize,
>(
    start: KeeperStart<R, P, L, LONGEST, DOWN, SPARES, PLACES, W>,
    raise: impl FnOnce(P) -> U,
) -> KeeperEnd<R, P, L, LONGEST, DOWN, SPARES, PLACES, W>
where
    R::Buffer: 'static,
{
    let KeeperStart {
        mut ring,
        walker,
        mut ends,
        mut orders,
        indication,
        pend,
        mut question,
    } = start;
    // The raise of the port's task, made in this future from its own level.
    let raise = raise(pend);
    let enabled = walker;
    let mut record = KeeperRecord::default();
    let outcome = loop {
        if orders.take().contains(Order::Stop) {
            break KeeperOutcome::Stopped;
        }
        record.entries = record.entries.saturating_add(1);
        answer(&mut ring, &raise, &mut question);
        if let Err(anomaly) = entry(&mut ring, &mut ends, &mut record, &raise) {
            indication.raise(Indicated::Anomaly.set());
            // The port is raised once, for the unit and the anomaly both.
            raise.raise();
            // Nothing more is served: the questions answered until the stop.
            loop {
                raise.next_entry().await;
                if orders.take().contains(Order::Stop) {
                    break;
                }
                record.entries = record.entries.saturating_add(1);
                answer(&mut ring, &raise, &mut question);
            }
            break KeeperOutcome::AfterAnomaly(anomaly);
        }
        raise.next_entry().await;
    };
    let edge = ring.stop(enabled);
    KeeperEnd {
        ring,
        edge,
        ends,
        orders,
        indication,
        pend: raise.into(),
        question,
        record,
        outcome,
    }
}

/// The port's question of the ring's state, when one is out: answered, and
/// the port raised for it.
fn answer<R: KeeperRing<W>, U: LevelRun, const W: usize>(
    ring: &mut R,
    raise: &U,
    question: &mut Answerer<W>,
) {
    if let Some(permit) = question.question() {
        permit.answer(ring.report());
        raise.raise();
    }
}

/// One entry's service: the ring served and counted, the port raised for
/// what went down; the walk's anomaly given back.
#[oer_portable_memory_hot::hot(1)]
fn entry<
    R: KeeperRing<W>,
    U: LevelRun,
    const L: usize,
    const LONGEST: usize,
    const DOWN: usize,
    const SPARES: usize,
    const PLACES: usize,
    const W: usize,
>(
    ring: &mut R,
    ends: &mut Ends<'static, 'static, R::Buffer, L, LONGEST, DOWN, SPARES, PLACES>,
    record: &mut KeeperRecord,
    raise: &U,
) -> Result<(), Anomaly<R::Control>> {
    let Service { served, end } = ring.serve(ends);
    record.count(&served);
    if end.is_ok() && (served.rebound != 0 || served.joined != 0) {
        raise.raise();
    }
    end
}

/// The port's ends of its keeper's queues and latches.
pub struct PortEnds<
    B: 'static,
    const L: usize,
    const DOWN: usize,
    const SPARES: usize,
    const PLACES: usize,
    const W: usize,
> {
    /// Units down.
    pub down: AffineSpscReceiver<'static, Down<'static, B, L>, DOWN>,
    /// Spares up.
    pub spares: AffineSpscSender<'static, B, SPARES>,
    /// Long places up.
    pub places: AffineSpscSender<'static, Place<'static, L>, PLACES>,
    /// The orders to the keeper.
    pub orders: LatchRaise<Orders>,
    /// The keeper's indication.
    pub indication: LatchTake<Indication>,
    /// The port's question of the ring's state.
    pub question: Asker<W>,
}

/// What a bank's enable word is to its guard: a mask published, and every
/// source masked.
pub trait BankEnable {
    /// What a publication names.
    type Mask;
    /// Publish `mask`.
    fn publish(&mut self, mask: Self::Mask);
    /// Mask every source; nothing is acknowledged.
    fn mask_all(&mut self);
}

impl<M: MacPlacement> BankEnable for MacInterruptEnable<M> {
    type Mask = MacInterruptMask;

    fn publish(&mut self, mask: MacInterruptMask) {
        self.publish_mac_interrupt_mask(mask);
    }
    fn mask_all(&mut self) {
        self.mask_all_mac_interrupts();
    }
}

/// A bank's enable word as its port holds it (the MAC bank's, the power
/// bank's): a borrow of the word,
/// masked or unmasked, whose drop masks every source (a store and its
/// fence, no wait). The two states are [`Masked`] and [`Unmasked`]; a
/// transition moves the bank whole, so the borrow is taken once, when the
/// port takes the word, and a way out of any scope masks it.
struct Bank<'e, E: BankEnable> {
    enable: &'e mut E,
}

impl<E: BankEnable> Drop for Bank<'_, E> {
    fn drop(&mut self) {
        self.enable.mask_all();
    }
}

/// A bank masked.
#[must_use = "the bank is the port's: masked until its mask is published"]
pub struct Masked<'e, E: BankEnable>(Bank<'e, E>);

/// A bank unmasked: its events reach their handler until it is masked
/// again or dropped.
#[must_use = "the bank is masked again when its guard ends"]
pub struct Unmasked<'e, E: BankEnable>(Bank<'e, E>);

impl<'e, E: BankEnable> Masked<'e, E> {
    /// Take the enable word: every source masked, the one known state a
    /// publication begins from.
    pub fn take(enable: &'e mut E) -> Self {
        enable.mask_all();
        Self(Bank { enable })
    }

    /// Publish `mask`: the bank unmasked.
    pub fn publish(self, mask: E::Mask) -> Unmasked<'e, E> {
        let Self(bank) = self;
        bank.enable.publish(mask);
        Unmasked(bank)
    }
}

impl<'e, E: BankEnable> Unmasked<'e, E> {
    /// Mask every source: the bank masked.
    pub fn mask(self) -> Masked<'e, E> {
        let Self(bank) = self;
        bank.enable.mask_all();
        Masked(bank)
    }
}
