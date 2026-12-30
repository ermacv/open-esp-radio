#![no_std]
#![forbid(unsafe_code)]

//! The ESP32-S31 Wi-Fi port's receive side: the HAL's receive ring served by
//! its keeper, a level's task above the port's, or by the port's own task, and the
//! port's start and stop around it.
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
//! - The way to the MAC's handler is the port's: its line, closed ([`ClosedLine`]) but for as long
//!   as a run listens ([`MacSeen::listen`]). The enables of the MAC's two banks are the MAC's own,
//!   from its run's start to its halt. The power bank stays closed until there is a beat; its
//!   enable is a guard ([`Masked`], [`Unmasked`]) whose drop masks every source ([`power`]).
//! - The MAC's run ([`run`]) is a place whose view offers what its state
//!   allows: the quiet around a move of the channel, the release after it,
//!   and from every state the halt whose end is the block's reset.
//! - Who serves the ring ([`server`]) is a type of the composition's: the keeper over
//!   its level's line
//!   ([`LevelTaskLine`](oer_soc_espressif_family_contracts_platform::LevelTaskLine)),
//!   or the port's task itself.
//! - The port's receive side ([`Receive`]) starts that server with the published ring (the
//!   acceptance point), before the handler's line opens; the stop closes the line, ends the service and
//!   halts the MAC, its banks closed.
//!
//! The keeper runs over its level's raise and wait
//! ([`LevelRun`](oer_soc_espressif_family_contracts_platform::LevelRun)), which the
//! executor implements as it does the line.
//!
//! The keeper is written over [`KeeperRing`], which the HAL's ring
//! implements ([`HalRing`]); the port names no other chip.

#[cfg(test)]
extern crate std;

use core::mem::MaybeUninit;
use oer_ip_espressif_wifi_mac_receive_order::Anomaly;
use oer_portable_memory_dma::arena::{Brand, Handle, HandleSet};
use oer_portable_memory_hand_over::{
    AffineSpscQueue, AffineSpscReceiver, LatchRaise, LatchTake, Lending,
};
use oer_portable_memory_placement::{Occupied, Uncached};
use oer_soc_espressif_family_contracts_platform::LevelRun;
use oer_soc_espressif_family_radio_ieee80211_receive_keeper::{Down, Ends, Served, Spares, Stop};

pub mod capabilities;
pub mod he;
pub mod life;
pub mod link;
mod mac;
mod port;
pub mod power;
pub mod powers;
pub mod received;
mod ring;
pub mod run;
pub mod server;
pub mod staged;
pub mod start;
pub mod transmit;
pub mod wifi;
pub mod writes;
pub use mac::{
    ClosedLine, HandlerPend, HandlerRaise, LOOKS, MacRaise, MacSeen, NoHandler, OpenLine,
    mac_entry, mac_hand_over, wifi_interrupt,
};
pub use port::Receive;
pub use ring::{HalRing, OwnRing, PublishedRing, RingRest};

use oer_ip_espressif_wifi_mac_block::RxUnitsPerInterrupt;
use oer_portable_values_bounded::Set;

/// Whether an originator may be granted A-MSDUs in the aggregates of a receive agreement
/// (`LowerMacCapabilities::rx_amsdu_in_ampdu`): no, as the vendor's station answers: its
/// `libnet80211[ieee80211_ht.o]::ht_recv_action_ba_addba_request` grants them under a switch for
/// tests alone, zero by default.
///
/// It is a decision, and waits for no run. An HT station announces 3 839 octets at the least, so an access
/// point that joins full frames would send most of its units longer than a buffer, and each of those is
/// copied into a long place. What it brings is for short frames, and long ones an A-MPDU joins already.
///
/// SOURCE(esp32s31): beside that, an access point of another make lost each one, acknowledged and never
/// completed (`HW_WIFIMAC_RX_AMSDU_LOST_FROM_MT76_20261101`), where two S31 lose none
/// (`HW_WIFIMAC_RX_AMSDU_MATRIX_20261118`). What it came of is not known.
pub const RX_AMSDU_IN_AMPDU: bool = false;

/// How many units of one PPDU the MAC receives for one interrupt, over a ring of `RING` descriptors and
/// with aggregates of `WINDOW` units at the most: the most of eight, four, two and one that is no more than a
/// quarter of the ring, so that three quarters of it still take what comes until its server runs, nor more
/// than an aggregate has. The rest of a PPDU is told of as it ends, also where its last unit was lost, so no
/// unit waits for another PPDU, and nobody counts or times what lies in the ring.
///
/// Never more than eight, as many as a turn of the network takes: with sixteen over a ring of 32 frames were
/// lost on a board.
///
/// A departure from the vendor, by decision: its `hal_init` stores one. A full frame in aggregates of
/// sixteen at HT40 took the radio's level 17 400 cycles for 32 300, and 20 700 with four; one of them
/// lies some half a millisecond longer in the middle, and a lone frame, a beacon and the group's no
/// longer at all.
///
/// SOURCE(esp32s31): `HW_WIFIMAC_RX_UNITS_PER_INTERRUPT_20261228`.
pub const fn units_per_interrupt<const RING: usize, const WINDOW: usize>() -> RxUnitsPerInterrupt {
    const {
        if RING == 0 || WINDOW == 0 {
            panic!("a ring has a descriptor, and an aggregate a unit");
        }
    }
    let quarter = RING / 4;
    let most = if quarter < WINDOW { quarter } else { WINDOW };
    match most {
        0 | 1 => RxUnitsPerInterrupt::One,
        2 | 3 => RxUnitsPerInterrupt::Two,
        4..=7 => RxUnitsPerInterrupt::Four,
        _ => RxUnitsPerInterrupt::Eight,
    }
}

oer_soc_espressif_family_contracts_layout::uncached_static! {
    /// MEASURE: see `measure`.
    pub static MEASURE: [core::sync::atomic::AtomicU32; 20] = [const { core::sync::atomic::AtomicU32::new(0) }; 20], shared, in "measure_words";
}
/// MEASURE: entries, longest cycles, those of 256, 512 and 1024 us, all cycles / 1024; units at one look; spares at
/// the last look, least spares, no buffer in all, with spares, the MAC's word before; loans now, most loans.
pub mod measure {
    use core::sync::atomic::Ordering::Relaxed;
    fn with<R>(word: usize, of: impl FnOnce(&core::sync::atomic::AtomicU32) -> R) -> R {
        let words = super::MEASURE.shared();
        let [first, ..] = &*words;
        of(words.get(word).unwrap_or(first))
    }
    fn load(word: usize) -> u32 {
        with(word, |at| at.load(Relaxed))
    }
    fn store(word: usize, value: u32) {
        with(word, |at| at.store(value, Relaxed));
    }
    pub fn add(word: usize, by: u32) {
        store(word, load(word).wrapping_add(by));
    }
    pub fn most(word: usize, value: u32) {
        if value > load(word) {
            store(word, value);
        }
    }
    pub fn take(word: usize) -> u32 {
        with(word, |at| at.swap(0, Relaxed))
    }
    fn now() -> u32 {
        #[cfg(target_arch = "riscv32")]
        return oer_portable_machine_riscv::cycle32().count();
        #[cfg(not(target_arch = "riscv32"))]
        0
    }
    pub fn pass(cycles: u32) {
        add(0, 1);
        most(1, cycles);
        add(5, cycles / 1024);
        // The next look is an entry's first.
        store(14, 0);
    }
    /// From one look at the ring to the next of one entry.
    pub fn round() {
        let now = now() | 1;
        let before = with(14, |at| at.swap(now, Relaxed));
        if before != 0 {
            let apart = now.wrapping_sub(before);
            most(15, apart);
            for (word, us) in [(2, 256), (3, 512), (4, 1024)] {
                add(word, u32::from(apart >= us * 320));
            }
        }
        add(16, 1);
    }
    /// The spares are told as their number and one, and so none is a zero.
    pub fn look(spares: usize) {
        let told = spares as u32 + 1;
        store(7, told);
        let least = load(8);
        if least == 0 || told < least {
            store(8, told);
        }
    }
    pub fn mac(no_buffer: u16) {
        let now = u32::from(no_buffer);
        let lacked = now.wrapping_sub(with(11, |at| at.swap(now, Relaxed))) & 0xffff;
        add(9, lacked);
        if load(7) > 1 {
            add(10, lacked);
        }
    }
    pub fn lent() {
        add(12, 1);
        most(13, load(12));
    }
    pub fn home(units: usize) {
        add(12, (units as u32).wrapping_neg());
    }
}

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
    pub served: Served,
    /// The walk's end: `Ok`, or the anomaly the order observed.
    pub end: Result<(), Anomaly<C>>,
}

/// The ring a keeper serves: its walker's edge, and one service over the
/// keeper's queues. The port's start enables the walker and the MAC's receive
/// before the keeper's start.
pub trait KeeperRing {
    /// The proof the walker is enabled.
    type Enabled;
    /// The walker's edge, which the MAC's stop request takes.
    type Edge;
    /// Where the spares of its buffers rest.
    type Spares: Spares;
    /// A descriptor's control word, as an anomaly keeps it.
    type Control: Copy;
    /// Its descriptors: the most units that may have landed and are not served.
    const DESCRIPTORS: usize;

    /// The walker's edge.
    fn stop(&mut self, enabled: Self::Enabled) -> Self::Edge;
    /// One service of the ring over `ends`.
    fn serve<const L: usize, const LONGEST: usize, const DOWN: usize, const PLACES: usize>(
        &mut self,
        ends: &mut Ends<'static, 'static, Self::Spares, L, LONGEST, DOWN, PLACES>,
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
    fn count(&mut self, served: &Served) {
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
    R: KeeperRing + 'static,
    P: 'static,
    const L: usize,
    const LONGEST: usize,
    const DOWN: usize,
    const PLACES: usize,
> where
    R::Spares: 'static,
{
    /// The published ring.
    pub ring: R,
    /// The proof its walker is enabled.
    pub walker: R::Enabled,
    /// Where the spares rest, and the keeper's ends of the two queues.
    pub ends: Ends<'static, 'static, R::Spares, L, LONGEST, DOWN, PLACES>,
    /// What the port orders.
    pub orders: LatchTake<Orders>,
    /// The keeper's indication.
    pub indication: LatchRaise<Indication>,
    /// The pend of the port's task.
    pub pend: P,
    /// Where its end goes.
    pub end: &'static mut MaybeUninit<KeeperEnd<R, P, L, LONGEST, DOWN, PLACES>>,
}

/// What a keeper's end gives back: everything its start took, the walker's
/// edge for its start, what it counted and its outcome.
pub struct KeeperEnd<
    R: KeeperRing + 'static,
    P: 'static,
    const L: usize,
    const LONGEST: usize,
    const DOWN: usize,
    const PLACES: usize,
> where
    R::Spares: 'static,
{
    /// The ring, in its place.
    pub ring: R,
    /// The walker's edge.
    pub edge: R::Edge,
    /// Where the spares rest, and the keeper's ends of the two queues.
    pub ends: Ends<'static, 'static, R::Spares, L, LONGEST, DOWN, PLACES>,
    /// What the port orders.
    pub orders: LatchTake<Orders>,
    /// The keeper's indication.
    pub indication: LatchRaise<Indication>,
    /// The pend of the port's task.
    pub pend: P,
    /// What it counted.
    pub record: KeeperRecord,
    /// How its run ended.
    pub outcome: KeeperOutcome<R::Control>,
    /// Where its start lay.
    pub start: &'static mut MaybeUninit<KeeperStart<R, P, L, LONGEST, DOWN, PLACES>>,
}

/// The keeper: one service at each entry, until the port's stop, which makes
/// the walker's edge and ends it. It raises the port for what a service sent
/// down, and once for an anomaly. After the anomaly it serves nothing more and
/// raises nothing more for it (the port learns of it from the indication); it
/// waits for its stop. No timer and no wait but the next entry. Its raise of
/// the port is made by `raise` from the pend its start carries, and given back
/// as that pend with its end.
///
/// Its future lies in the place of its level's task, which alone drops it, once it
/// has returned: it is awaited to its end, which the port's stop asks. Its start and its end cross
/// the level as the handles of their places.
pub async fn keep<
    R: KeeperRing + 'static,
    P: 'static,
    U: LevelRun + Into<P>,
    const L: usize,
    const LONGEST: usize,
    const DOWN: usize,
    const PLACES: usize,
>(
    start: Occupied<'static, KeeperStart<R, P, L, LONGEST, DOWN, PLACES>>,
    raise: impl FnOnce(P) -> U,
) -> Occupied<'static, KeeperEnd<R, P, L, LONGEST, DOWN, PLACES>>
where
    R::Spares: 'static,
{
    let (
        KeeperStart {
            mut ring,
            walker,
            mut ends,
            mut orders,
            indication,
            pend,
            end,
        },
        start,
    ) = start.vacate();
    // The raise of the port's task, made in this future from its own level.
    let raise = raise(pend);
    let enabled = walker;
    let mut record = KeeperRecord::default();
    let outcome = loop {
        if orders.take().contains(Order::Stop) {
            break KeeperOutcome::Stopped;
        }
        record.entries = record.entries.saturating_add(1);
        if let Err(anomaly) = entry(&mut ring, &mut ends, &mut record, &raise) {
            indication.raise(Indicated::Anomaly.set());
            // The port is raised once, for the unit and the anomaly both.
            raise.raise();
            // Nothing more is served: the stop awaited.
            loop {
                raise.next_entry().await;
                if orders.take().contains(Order::Stop) {
                    break;
                }
                record.entries = record.entries.saturating_add(1);
            }
            break KeeperOutcome::AfterAnomaly(anomaly);
        }
        raise.next_entry().await;
    };
    let edge = ring.stop(enabled);
    Occupied::fill(
        end,
        KeeperEnd {
            ring,
            edge,
            ends,
            orders,
            indication,
            pend: raise.into(),
            record,
            outcome,
            start,
        },
    )
}

/// One entry's service: the ring served and counted, the port raised for
/// what went down; the walk's anomaly given back.
#[oer_portable_memory_hot::uncached]
fn entry<
    R: KeeperRing,
    U: LevelRun,
    const L: usize,
    const LONGEST: usize,
    const DOWN: usize,
    const PLACES: usize,
>(
    ring: &mut R,
    ends: &mut Ends<'static, 'static, R::Spares, L, LONGEST, DOWN, PLACES>,
    record: &mut KeeperRecord,
    raise: &U,
) -> Result<(), Anomaly<R::Control>> {
    let (_, sent) = server::service(ring, ends, record)?;
    if sent == server::Sent::Units {
        raise.raise();
    }
    Ok(())
}

/// The port's ends of what goes between the ring's server and it. A long place comes down with its
/// way home. [`ReceiveQueues::open`] alone gives them, with the server's.
pub struct PortEnds<S: Spares + 'static, const L: usize, const DOWN: usize> {
    /// Units down.
    pub(crate) down: AffineSpscReceiver<'static, Down<'static, S::Buffer, L>, DOWN>,
    /// Where the spares rest.
    pub(crate) spares: &'static S,
}

/// What lies between the ring's server and the port, in its place: the units on their way down in
/// `DOWN` cells, the set of the ring's spares, and the way home of `PLACES` long places of `L`
/// octets. Both sides reach it without the cache, so it opens in memory that is not cached alone.
pub struct ReceiveQueues<
    S: Spares + 'static,
    const L: usize,
    const DOWN: usize,
    const PLACES: usize,
> {
    down: AffineSpscQueue<Down<'static, S::Buffer, L>, DOWN>,
    spares: S,
    lent: Lending<&'static mut [u8; L], PLACES>,
}

impl<B: Brand, const L: usize, const DOWN: usize, const PLACES: usize>
    ReceiveQueues<HandleSet<B>, L, DOWN, PLACES>
{
    /// With nothing in it.
    pub const fn new() -> Self {
        Self {
            down: AffineSpscQueue::new(),
            spares: HandleSet::new(),
            lent: Lending::new(),
        }
    }

    /// The server's ends and the port's, `spares` at rest and `long` at home.
    pub fn open<const LONGEST: usize>(
        state: Uncached<'static, Self>,
        long: [&'static mut [u8; L]; PLACES],
        spares: impl Iterator<Item = Handle<B>>,
    ) -> (
        Ends<'static, 'static, HandleSet<B>, L, LONGEST, DOWN, PLACES>,
        PortEnds<HandleSet<B>, L, DOWN>,
    ) {
        let Self {
            down,
            spares: rest,
            lent,
        } = state.into_mut();
        let rest = &*rest;
        for spare in spares {
            rest.put(spare);
        }
        let (sender, receiver) = down.split();
        (
            Ends {
                down: sender,
                spares: rest,
                places: lent.of(long),
            },
            PortEnds {
                down: receiver,
                spares: rest,
            },
        )
    }
}

impl<B: Brand, const L: usize, const DOWN: usize, const PLACES: usize> Default
    for ReceiveQueues<HandleSet<B>, L, DOWN, PLACES>
{
    fn default() -> Self {
        Self::new()
    }
}

impl<S: Spares + 'static, const L: usize, const DOWN: usize> PortEnds<S, L, DOWN> {
    /// The units that are down, for who serves the port itself.
    pub const fn down(&self) -> &AffineSpscReceiver<'static, Down<'static, S::Buffer, L>, DOWN> {
        &self.down
    }

    /// Where the spares rest.
    pub const fn spares(&self) -> &'static S {
        self.spares
    }

    /// Every unit that is down goes back unread: its buffer to the spares, its long place home.
    pub(crate) fn bring_home(&self) {
        while let Ok(down) = self.down.try_receive() {
            match down {
                Down::Rebound { buffer, .. } => self.spares.put(buffer),
                Down::Joined { place, .. } => place.give_back(),
            }
        }
    }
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

/// A bank's enable word as its port holds it (the power bank's): a borrow of the word,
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
