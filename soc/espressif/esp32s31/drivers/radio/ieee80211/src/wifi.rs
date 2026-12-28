//! The port: one type over the parts of the radio's data path, for the installation's life.
//!
//! It gives the engine all it asks of a port ([`DataPlanePort`], [`PortRates`], [`TxPort`]) and its
//! task the facts ([`PortWake`]), for both roles. Every write is answered at once. The parts lie
//! where they were built:
//!
//! - [`TxSide`], the book, the buffers and the queues' air;
//! - [`RxSide`], the arena, the staging places and the ring's server with the port's ends of its
//!   queues;
//! - what the interfaces wrote ([`LinkWrites`]), what asks for a stop ([`Needs`]) and the
//!   contract's rights ([`Rights`]).
//!
//! - what each cold start takes of the platform ([`Cold`]), and its questions to the radio's session
//!   ([`PortLink`]).
//!
//! What the radio's life has beside them is the one state of the port ([`radio`]), from the ring's
//! parts at rest to the run: it starts, moves and stops the radio itself
//! ([`RadioPort`](oer_protocols_ieee80211_contracts_lower_mac::RadioPort)), over the session's four
//! answers.
//!
//! Of a stopped radio every call is answered too: buffers are lent and laid, chains that the reset
//! ended are settled, and a write into the MAC is none, since its reset left it with no key, no
//! rule and no agreement, as a run begins.
//!
//! **Its wakes are pends of its task's line**: the MAC's handler, the ring's server, a loan that
//! comes home and the session each pend it, and a level's task looks at its facts at every entry.
//! So a poll registers no waker.

use core::marker::PhantomData;
use core::mem::MaybeUninit;
use core::num::NonZeroU8;
use core::task::{Context, Poll};

use crate::transmit::ResponseSnr;
use oer_ip_espressif_modem_pwr_block::MacTime;
use oer_ip_espressif_wifi_mac_block::{
    ChannelBusy,
    events::MacInterruptSeen,
    transmit::{TxInstallation, TxRoom},
};
use oer_portable_memory_dma::arena::{Arena, Brand, HandleSet, Held, Home, Loan};
use oer_portable_memory_hand_over::QueueNotify;
use oer_portable_memory_placement::{Occupied, Uncached};
use oer_portable_time_contracts_clock::Clock;
use oer_portable_time_contracts_settle::SettleCounter;
use oer_portable_time_values::{Duration, Instant};
use oer_portable_values_bounded::{Index, Length};
use oer_portable_values_counter::Reading;
use oer_protocols_ieee802_wire::IndividualAddress;
use oer_protocols_ieee80211_contracts_lower_mac::{
    Agreement, AgreementSlot, ChainKey, ControlCommands, Facts, FrontLength, GatePort, GroupSlot,
    HardwareIs, Ieee80211Capabilities, InstalledGroup, InstalledPairwise, InterfaceProtection,
    InterfaceRole, Laying, LayingBlock, Layout, LinkCommands, NoBuffer, NotLaid, PLACES,
    PairwiseSlot, PlaceSet, PortBase, PortRates, PortWake, Publish, Published, QueueNow,
    ReceiveOff, ReceivePort, Receiving, Rest, RingUnits, RxCryptoStatus, RxHead, RxHeader, SentOf,
    Settlement, Signal, Staged, StagedPlaces, SupportedBlockAck, SupportedChannel, Taken,
    TsfRunning, TsfStopped, TxContender, TxPort, TxQueue, TxQueuePlace, TxTypes, ValueCommand,
    Waiting, data::Sealed,
};
use oer_protocols_ieee80211_contracts_security::Ccmp128Key;
use oer_protocols_ieee80211_wire::{ccmp::GroupKeyId, channel::Channel, power::Dbm};
use oer_protocols_radio_regulatory::PowerLimits;
use oer_soc_espressif_esp32s31_hal::layouts::DmaWindow;
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::{
    client::{OpenMac, ResetMac},
    init::{MacColdSources, MacColdStartConfig},
    registers::MacPlacement,
};
use oer_soc_espressif_family_radio_ieee80211_transmit_book::{
    Block, Book, BuffersHome, Chain, Port as BookPort, Room,
};

pub mod radio;

use crate::gather::{Cause, Gather, Looks, begins};
use oer_ip_espressif_wifi_mac_block::events::MacInterruptSeenSet;
use oer_protocols_ieee80211_contracts_lower_mac::{Aggregation, RxEvidence};
use oer_soc_espressif_family_radio_ieee80211_receive_keeper::Down as Unit;
use radio::{AtRest, LastRun, Radio, RestParts, Runs};

use crate::{
    ClosedLine, KeeperRing, MacSeen, OpenLine, PublishedRing, Receive, he,
    life::{Down, LineIs, Needs, Rights},
    link::{PortLink, Questions, StopNeeded},
    powers::{ChannelPowers, PowerTargets},
    received::UnitMeta,
    server::{Ended, Ending, RingServer},
    staged::{Asked, PlacesHome, Reception, Staging, Up},
    transmit::{
        AirOut, NoDenial, TX_QUEUES, TxAir, TxCounts, TxDevice, TxLaid, TxMac, TxParts, TxTime,
    },
    writes::{self, LinkWrites},
};

/// The transmit side's parts, each where it was built: the buffers' outlive an installation, what each
/// queue carries is its own. The book's hardware queues are
/// [`CONTENDER_QUEUES`](crate::transmit::CONTENDER_QUEUES)'.
pub struct TxSide<
    'p,
    Q: TxQueue,
    R,
    B: Brand<Window = DmaWindow>,
    const PLACE: usize,
    const N: usize,
    const BYTES: usize,
    const QUEUES: usize,
> {
    /// The order of the buffers.
    pub book: &'p mut Book<Q, R, TxRoom<B, PLACE, BYTES>, TxLaid<BYTES>, N, TX_QUEUES, QUEUES>,
    /// The buffers' descriptors.
    pub installation: &'p mut TxInstallation<B, PLACE, N, BYTES>,
    /// What each queue carries.
    pub air: Occupied<'p, TxAir<Chain<Q>>>,
}

/// The receive side's parts: `STAGING` places over the arena of `H`'s brand, and the server of a
/// ring whose units go down a queue of `DOWN` cells and are joined in `LONG` places of `L` octets.
pub struct RxSide<
    'p,
    H: Home,
    V: RingServer<L, DOWN, LONG>,
    const BYTES: usize,
    const L: usize,
    const DOWN: usize,
    const LONG: usize,
    const STAGING: usize,
> where
    <V::Ring as KeeperRing>::Spares: 'static,
{
    arena: Arena<H::Brand, BYTES>,
    staging: &'p mut Staging<H, L, STAGING>,
    receive: Receive<V, L, DOWN, LONG>,
    gather: Gather,
}

impl<
    'p,
    H: Home,
    V: RingServer<L, DOWN, LONG, Ring: KeeperRing<Spares = HandleSet<H::Brand>>>,
    const BYTES: usize,
    const L: usize,
    const DOWN: usize,
    const LONG: usize,
    const STAGING: usize,
> RxSide<'p, H, V, BYTES, L, DOWN, LONG, STAGING>
{
    /// The parts put together. `ROOMS` of the arena's buffers are its transmit side's, and none is
    /// where that has an arena of its own. The others are the ring's, one a staging place and a
    /// reserve, and the queue down has a cell for every one that is not in the ring and for each
    /// long place: so no unit's way down is ever full, and a place is what a unit waits for.
    ///
    /// ```
    /// # use oer_portable_memory_dma::arena::{Arena, HandleSet, Home};
    /// # use oer_portable_memory_placement::{Uncached, UncachedRef, UncachedShared};
    /// # use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::{
    /// #     HalRing, Receive, server::TaskServer, staged::Staging, wifi::RxSide,
    /// # };
    /// # use oer_soc_espressif_esp32s31_hal::radio::ieee80211::registers::WifiRxDmaRegisters;
    /// # oer_portable_memory_dma::arena! {
    /// #     Rx: window oer_soc_espressif_esp32s31_hal::layouts::DmaWindow, count 8, size 128, floor 56,
    /// #         placed by oer_soc_espressif_esp32s31_hal::dma_static in block "doc_side",
    /// #         for oer_portable_memory_placement::Program;
    /// # }
    /// # struct Port;
    /// # static SET: UncachedShared<HandleSet<Rx>> = UncachedShared::placed(HandleSet::new());
    /// # impl Home for Port {
    /// #     type Brand = Rx;
    /// #     const SET: UncachedRef<HandleSet<Rx>> = SET.shared();
    /// #     fn came() {}
    /// # }
    /// type Server = TaskServer<HalRing<Rx, 1024, 2, WifiRxDmaRegisters>, 192>;
    /// // Eight buffers: two in the ring, two staging places, one more, and three rooms of the
    /// // transmit side; and one long place.
    /// pub fn side(
    ///     arena: Arena<Rx, 1024>,
    ///     staging: Uncached<'static, Staging<Port, 192, 2>>,
    ///     receive: Receive<Server, 192, 4, 1>,
    /// ) -> RxSide<'static, Port, Server, 1024, 192, 4, 1, 2> {
    ///     RxSide::new::<3>(arena, staging, receive)
    /// }
    /// # let _made: fn(
    /// #     Arena<Rx, 1024>,
    /// #     Uncached<'static, Staging<Port, 192, 2>>,
    /// #     Receive<Server, 192, 4, 1>,
    /// # ) -> RxSide<'static, Port, Server, 1024, 192, 4, 1, 2> = side;
    /// ```
    ///
    /// Another geometry does not build:
    ///
    /// ```compile_fail,E0080
    /// # use oer_portable_memory_dma::arena::{Arena, HandleSet, Home};
    /// # use oer_portable_memory_placement::{Uncached, UncachedRef, UncachedShared};
    /// # use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::{
    /// #     HalRing, Receive, server::TaskServer, staged::Staging, wifi::RxSide,
    /// # };
    /// # use oer_soc_espressif_esp32s31_hal::radio::ieee80211::registers::WifiRxDmaRegisters;
    /// # oer_portable_memory_dma::arena! {
    /// #     Rx: window oer_soc_espressif_esp32s31_hal::layouts::DmaWindow, count 8, size 128, floor 56,
    /// #         placed by oer_soc_espressif_esp32s31_hal::dma_static in block "doc_side",
    /// #         for oer_portable_memory_placement::Program;
    /// # }
    /// # struct Port;
    /// # static SET: UncachedShared<HandleSet<Rx>> = UncachedShared::placed(HandleSet::new());
    /// # impl Home for Port {
    /// #     type Brand = Rx;
    /// #     const SET: UncachedRef<HandleSet<Rx>> = SET.shared();
    /// #     fn came() {}
    /// # }
    /// type Server = TaskServer<HalRing<Rx, 1024, 2, WifiRxDmaRegisters>, 192>;
    /// // A cell too few in the queue down.
    /// pub fn side(
    ///     arena: Arena<Rx, 1024>,
    ///     staging: Uncached<'static, Staging<Port, 192, 2>>,
    ///     receive: Receive<Server, 192, 3, 1>,
    /// ) -> RxSide<'static, Port, Server, 1024, 192, 3, 1, 2> {
    ///     RxSide::new::<3>(arena, staging, receive)
    /// }
    /// # let _made: fn(
    /// #     Arena<Rx, 1024>,
    /// #     Uncached<'static, Staging<Port, 192, 2>>,
    /// #     Receive<Server, 192, 3, 1>,
    /// # ) -> RxSide<'static, Port, Server, 1024, 192, 3, 1, 2> = side;
    /// ```
    ///
    /// The staging runs without the cache, so its places lie in memory that is not cached. The borrow
    /// of another static is none:
    ///
    /// ```compile_fail,E0308
    /// # use oer_portable_memory_dma::arena::Home;
    /// # use oer_portable_memory_placement::{Place, Program, Right, Uncached};
    /// # use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::staged::Staging;
    /// fn places<H: Home>(anywhere: &'static mut Staging<H, 192, 2>) -> Uncached<'static, Staging<H, 192, 2>> {
    ///     anywhere
    /// }
    /// ```
    pub const fn new<const ROOMS: usize>(
        arena: Arena<H::Brand, BYTES>,
        staging: Uncached<'p, Staging<H, L, STAGING>>,
        receive: Receive<V, L, DOWN, LONG>,
    ) -> Self {
        const {
            let ring = <V::Ring as KeeperRing>::DESCRIPTORS;
            let Some(received) = <H::Brand as Brand>::COUNT.checked_sub(ROOMS) else {
                panic!("the arena has the transmit side's rooms");
            };
            let Some(beyond) = received.checked_sub(ring) else {
                panic!("the arena has the ring's buffers");
            };
            if beyond < STAGING {
                panic!("the arena has a buffer a staging place beyond the ring's");
            }
            if DOWN < beyond + LONG {
                panic!("the queue down has a cell for every spare and every long place");
            }
        }
        Self {
            arena,
            staging: staging.into_mut(),
            receive,
            gather: Gather::new(),
        }
    }

    /// What came down joins those that a round is to take.
    #[oer_portable_memory_hot::uncached]
    fn gathers(&mut self, now: Instant) {
        let units = self.receive.ends.down.len();
        if units == 0 {
            return;
        }
        let seen = oer_portable_machine_riscv::cycle32().count();
        // The handler told of the first; the others landed between it and now.
        let first = match oer_portable_machine_riscv::steps::LANDED
            .swap(0, core::sync::atomic::Ordering::Relaxed)
        {
            0 => seen,
            cycle => cycle,
        };
        let step = seen
            .wrapping_sub(first)
            .checked_div(u32::try_from(units).unwrap_or(1))
            .unwrap_or(0);
        let mut landed = first;
        let asks = self.gather.asks();
        while let Ok(down) = self.receive.ends.down.try_receive() {
            let streams = match &down {
                Unit::Rebound { buffer, .. }
                    if asks || oer_portable_machine_riscv::steps::watches() =>
                {
                    let header = self
                        .arena
                        .floor(buffer)
                        .copy::<{ oer_soc_espressif_esp32s31_hal::layouts::WifiRxControlPrefix::SIZE }>();
                    let streams = matches!(
                        crate::received::aggregation(&header),
                        RxEvidence::HardwareObserved(Aggregation::Ampdu)
                    );
                    let number = self
                        .arena
                        .bytes(buffer)
                        .get(22..24)
                        .and_then(|octets| octets.first_chunk::<2>())
                        .map_or(0, |octets| u32::from(u16::from_le_bytes(*octets) >> 4));
                    oer_portable_machine_riscv::steps::event(
                        (if streams { 17 } else { 16 }) | number << 16,
                        oer_soc_espressif_esp32s31_hal::layouts::WifiRxControlPrefix::new(&header)
                            .timestamp()
                            .value(),
                    );
                    streams
                }
                Unit::Joined { place, .. } => {
                    let number = place
                        .get(crate::received::HEADER + 22..crate::received::HEADER + 24)
                        .and_then(|octets| octets.first_chunk::<2>())
                        .map_or(0, |octets| u32::from(u16::from_le_bytes(*octets) >> 4));
                    oer_portable_machine_riscv::steps::event(18 | number << 16, 0);
                    true
                }
                Unit::Rebound { .. } => true,
            };
            self.gather.came(now, streams);
            // As many cells as the queue down has buffers behind it.
            let _full = self.receive.ends.gathered.push_back((down, landed));
            landed = landed.wrapping_add(step);
        }
        self.gather.saw(units, self.receive.ends.gathered.len());
    }
}

/// What a port asks of its receive side, whatever serves its ring: [`RxSide`]'s operations under
/// names that say no geometry.
pub trait ReceiveSide {
    /// The ring served.
    type Ring: PublishedRing;
    /// The proof that the port runs where the server's operations may.
    type Hart;
    /// The server at rest.
    type Resting;
    /// The server at work.
    type Serving;
    /// Its stop under way.
    type Stops;
    /// The owner of a taken unit's buffer: it borrows nothing.
    type Held: 'static;
    /// A unit lent to the network.
    type Lent: AsRef<[u8]>;
    /// The staging places.
    const STAGING: usize;
    /// The most units that may have landed and that no round staged.
    const UNITS: RingUnits;

    /// [`PublishedRing::publish`], for the units that the long places hold.
    fn publish<Q>(
        &self,
        rest: <Self::Ring as PublishedRing>::Rest,
        mac: &mut OpenMac<<Self::Ring as PublishedRing>::Mac, Q>,
    ) -> (Self::Ring, <Self::Ring as KeeperRing>::Enabled);
    /// [`Receive::start`].
    fn start(
        &mut self,
        at: Self::Resting,
        ring: (Self::Ring, <Self::Ring as KeeperRing>::Enabled),
        hart: &Self::Hart,
    ) -> Self::Serving;
    /// [`Receive::stop`].
    fn stop(
        &mut self,
        served: Self::Serving,
        hart: &Self::Hart,
    ) -> Ending<Ended<Self::Resting, Self::Ring>, Self::Stops>;
    /// [`Receive::poll_ended`].
    ///
    /// # Errors
    ///
    /// The stop is under way still.
    fn poll_ended(
        &mut self,
        stops: Self::Stops,
        hart: &Self::Hart,
        cx: &mut Context<'_>,
    ) -> Result<Ended<Self::Resting, Self::Ring>, Self::Stops>;
    /// [`Staging::stop`].
    fn at_reset(&mut self);
    /// [`Receive::needs_stop`].
    fn needs_stop(&mut self, served: &mut Self::Serving) -> Signal;
    /// [`Receive::came`].
    fn came(&mut self, served: &mut Self::Serving);
    /// Whether a round has work: a place is free for a unit that is down, or a loan came home that
    /// somebody waits for ([`Facts::rx`](oer_protocols_ieee80211_contracts_lower_mac::Facts::rx)). The
    /// ring of a port that serves it itself is served for the answer where a walk is owed
    /// ([`Receive::look`]); `None`: no ring is served.
    fn has_work(
        &mut self,
        served: Option<&mut Self::Serving>,
        now: Instant,
        beside: bool,
    ) -> Signal;
    /// Whether what lies down may wait on, a landing taken by the ring's service alone; `None`: nobody
    /// knows without a whole look.
    fn waits_on(&mut self, served: &mut Self::Serving, now: Instant) -> Option<bool>;
    /// The units that are down.
    fn down(&self) -> usize;
    /// [`Staging::began`].
    fn began(&self, place: Index<PLACES>) -> u32;
    /// The measure.
    fn gather(&mut self) -> &mut Gather;
    /// When it goes without another word.
    fn due(&self) -> Option<Instant>;
    /// [`Staging::home`], what came home taken first.
    fn home(&mut self) -> Result<PlacesHome<'_>, usize>;
    /// [`Staging::open`].
    fn open(&mut self) -> usize;
    /// The ring served, and what is down staged ([`Staging::stage`]) as `staged` says; whether the queue down is
    /// empty behind it.
    fn service(
        &mut self,
        served: &mut Self::Serving,
        reception: &impl Reception,
        hart: &Self::Hart,
        staged: &mut StagedPlaces,
    ) -> Emptied;
    /// [`Staging::take`].
    fn take(&mut self, place: Index<PLACES>) -> Option<Taken<Self::Held>>;
    /// [`Staging::unit`].
    fn unit(&self, place: Index<PLACES>) -> &Staged<UnitMeta>;
    /// [`Arena::held_bytes`].
    fn held<'s>(&'s self, held: &'s Self::Held) -> &'s [u8];
    /// [`Staging::joined`].
    fn joined(&self, place: Index<PLACES>) -> &[u8];
    /// [`Staging::lend`].
    fn lend(&mut self, place: Index<PLACES>, held: Self::Held) -> Self::Lent;
    /// [`Staging::close`], and whoever serves the ring told of what went up.
    fn close(&mut self, served: Option<&Self::Serving>, back: PlaceSet, hart: &Self::Hart) -> Rest;
}

/// Whether the queue down is empty behind a service.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Emptied {
    /// Nothing lies in it.
    Yes,
    /// A unit waits for a place.
    No,
}

impl<
    H: Home,
    V: RingServer<L, DOWN, LONG, Ring: PublishedRing<Spares = HandleSet<H::Brand>>>,
    const BYTES: usize,
    const L: usize,
    const DOWN: usize,
    const LONG: usize,
    const STAGING: usize,
> ReceiveSide for RxSide<'_, H, V, BYTES, L, DOWN, LONG, STAGING>
{
    type Ring = V::Ring;
    type Hart = V::Hart;
    type Resting = V::Resting;
    type Serving = V::Serving;
    type Stops = V::Stops;
    type Held = Held<H>;
    type Lent = Loan<H, BYTES>;
    const STAGING: usize = STAGING;
    const UNITS: RingUnits = {
        // A unit in each descriptor, and one in each cell of the queue down.
        let units = <V::Ring as KeeperRing>::DESCRIPTORS.saturating_add(DOWN);
        match Index::<256>::new(units) {
            Ok(units) => match NonZeroU8::new(units.to_u8()) {
                Some(units) => RingUnits::new(units),
                None => panic!("a ring has a descriptor at least"),
            },
            Err(_) => panic!("the ring and the queue down are counted by an octet"),
        }
    };

    fn publish<Q>(
        &self,
        rest: <V::Ring as PublishedRing>::Rest,
        mac: &mut OpenMac<<V::Ring as PublishedRing>::Mac, Q>,
    ) -> (V::Ring, <V::Ring as KeeperRing>::Enabled) {
        <V::Ring as PublishedRing>::publish::<L, _>(rest, mac)
    }

    fn start(
        &mut self,
        at: V::Resting,
        (ring, walker): (V::Ring, <V::Ring as KeeperRing>::Enabled),
        hart: &V::Hart,
    ) -> V::Serving {
        self.receive.start(at, ring, walker, hart)
    }

    fn stop(
        &mut self,
        served: V::Serving,
        hart: &V::Hart,
    ) -> Ending<Ended<V::Resting, V::Ring>, V::Stops> {
        self.receive.stop(served, hart)
    }

    fn poll_ended(
        &mut self,
        stops: V::Stops,
        hart: &V::Hart,
        cx: &mut Context<'_>,
    ) -> Result<Ended<V::Resting, V::Ring>, V::Stops> {
        self.receive.poll_ended(stops, hart, cx)
    }

    fn at_reset(&mut self) {
        self.staging.stop(&self.receive.ends);
    }

    fn needs_stop(&mut self, served: &mut V::Serving) -> Signal {
        self.receive.needs_stop(served)
    }

    fn came(&mut self, served: &mut V::Serving) {
        self.receive.came(served);
    }

    #[oer_portable_memory_hot::uncached]
    fn has_work(&mut self, served: Option<&mut V::Serving>, now: Instant, beside: bool) -> Signal {
        // Who waits for a buffer that came home: a unit without a place, and of a radio that does not
        // run whoever waits for all of its memory. A ring that stands without a spare waits for a
        // place too: the arena has a buffer a staging place beyond the ring's (`RxSide::new`), so
        // with no spare and no unit down every place holds one. Nobody else waits: the next round
        // takes it.
        if !self.staging.has_room().is_raised() {
            return self.staging.came_home();
        }
        let nobody_down = match &served {
            Some(_) => Signal::Quiet,
            None => self.staging.came_home(),
        };
        if let Some(served) = served {
            let began = begins();
            self.receive.look(served);
            self.gather.counts.ends(0, began);
        }
        self.gathers(now);
        let units = self.receive.ends.gathered.len();
        match self.gather.goes(now, units, beside) {
            true => Signal::Raised,
            false => nobody_down,
        }
    }

    #[oer_portable_memory_hot::uncached]
    fn waits_on(&mut self, served: &mut V::Serving, now: Instant) -> Option<bool> {
        if !self.staging.has_room().is_raised() {
            return None;
        }
        self.receive.look(served);
        self.gathers(now);
        let units = self.receive.ends.gathered.len();
        Some(!self.gather.goes(now, units, false))
    }

    fn down(&self) -> usize {
        self.receive.ends.gathered.len()
    }

    fn began(&self, place: Index<PLACES>) -> u32 {
        self.staging.began(place)
    }

    fn gather(&mut self) -> &mut Gather {
        &mut self.gather
    }

    fn due(&self) -> Option<Instant> {
        self.gather.until()
    }

    fn home(&mut self) -> Result<PlacesHome<'_>, usize> {
        self.staging.open(self.receive.ends.spares);
        self.staging.home()
    }

    #[oer_portable_memory_hot::uncached]
    fn open(&mut self) -> usize {
        self.staging.open(self.receive.ends.spares)
    }

    #[oer_portable_memory_hot::uncached]
    fn service(
        &mut self,
        served: &mut V::Serving,
        reception: &impl Reception,
        hart: &V::Hart,
        staged: &mut StagedPlaces,
    ) -> Emptied {
        let began = begins();
        self.receive.serve(served);
        self.gather.counts.ends(0, began);
        let Some(now) = self.gather.at else {
            return Emptied::No;
        };
        self.gathers(now);
        let Self {
            arena,
            staging,
            receive,
            gather,
        } = self;
        let before = receive.ends.gathered.len();
        let began = begins();
        let up = staging.stage(arena, &mut receive.ends, reception, staged);
        gather.counts.ends(1, began);
        gather.served(now, before.saturating_sub(receive.ends.gathered.len()));
        let taken = u32::try_from(staging.taken()).unwrap_or(u32::MAX);
        gather.counts.most_staged = gather.counts.most_staged.max(taken);
        if up == Up::Something {
            // A server in the port's own task answers that it left units for want of what went up
            // now: the port's next look at its facts serves them.
            let _: Rest = receive.went_up(served, hart);
        }
        match receive.ends.down.is_empty() && receive.ends.gathered.is_empty() {
            true => Emptied::Yes,
            false => Emptied::No,
        }
    }

    fn take(&mut self, place: Index<PLACES>) -> Option<Taken<Held<H>>> {
        self.staging.take(&self.arena, place)
    }

    fn unit(&self, place: Index<PLACES>) -> &Staged<UnitMeta> {
        self.staging.unit(place)
    }

    fn held<'s>(&'s self, held: &'s Held<H>) -> &'s [u8] {
        self.arena.held_bytes(held)
    }

    fn joined(&self, place: Index<PLACES>) -> &[u8] {
        self.staging.joined(place)
    }

    fn lend(&mut self, place: Index<PLACES>, held: Held<H>) -> Loan<H, BYTES> {
        let landed = self.staging.landed(place);
        self.gather.offered(
            oer_portable_machine_riscv::cycle32()
                .count()
                .wrapping_sub(landed),
        );
        self.staging.lend(&self.arena, place, held)
    }

    #[oer_portable_memory_hot::uncached]
    fn close(&mut self, served: Option<&V::Serving>, back: PlaceSet, hart: &V::Hart) -> Rest {
        let (rest, up) = self.staging.close(&self.receive.ends, back);
        let left = match (served, up) {
            (Some(served), Up::Something) => self.receive.went_up(served, hart),
            (None, _) | (_, Up::Nothing) => Rest::Signal,
        };
        match (rest, left) {
            (Rest::Signal, Rest::Signal) => Rest::Signal,
            (Rest::Round, _) | (_, Rest::Round) => Rest::Round,
        }
    }
}

/// The names of what a port is made over: the capabilities and the layout it serves, its counter,
/// its clock and its registers' placement with its two banks.
pub trait PortTypes {
    /// The port's capabilities.
    type Caps: Ieee80211Capabilities;
    /// The layout of its installation.
    type Layout: Layout;
    /// What its settles are counted on.
    type Counter: SettleCounter + Copy;
    /// The clock of the instants that its caller gives it: the composition's, by which the port says
    /// when the access point's TSF was zero.
    type Clock: Clock;
    /// Where its registers lie.
    type Mac: MacPlacement + 'static;
    /// What the session pends the port's task by.
    type Notify: QueueNotify + 'static;
    /// What a cold start of the MAC asks of the platform.
    type Platform: MacColdSources;
    /// The powers that the PHY is calibrated for.
    type Targets: PowerTargets;
    /// The line of the MAC's handler, closed.
    type Line: ClosedLine;
}

/// What each cold start of the MAC takes, held for the port's life.
pub struct Cold<P> {
    /// What the platform answers it.
    pub platform: P,
    /// Its addresses.
    pub mac: MacColdStartConfig,
    /// How long its ready edge may take from the request; the vendor waits forever.
    pub ready_within: Duration,
}

/// What the port of a radio is made over beside its transmit side, in a place of its own: it outlives
/// the installations, each of whose ports borrows it. Between two of them the radio rests in it, by
/// the first one's release.
pub struct PortParts<C: PortTypes, W: ReceiveSide> {
    asks: Questions<C::Notify, C::Mac>,
    cold: Cold<C::Platform>,
    /// The powers of the run's channel, or of the last one's.
    powers: ChannelPowers<C::Targets>,
    last: LastRun<W::Ring>,
    rx: W,
    writes: LinkWrites,
    needs: Needs,
    seen: MacSeen,
    session: StopNeeded,
    counter: C::Counter,
    clock: C::Clock,
    hart: W::Hart,
    /// The channel of the run, or the last one's.
    channel: SupportedChannel<C::Caps>,
    radio: Radio<C, W>,
}

impl<C: PortTypes, W: ReceiveSide> PortParts<C, W> {
    /// The parts of a stopped radio, built in `place`, which is not cached, for the ring's server is
    /// among them, and where they stay for the program's life: the
    /// receive side and what a start takes (`rest`), what each cold start asks and the PHY's targets
    /// with the board's limits, what the MAC's handler latches and the session's link, the settles'
    /// counter, the clock and the proof of the hart that the ports run on. `channel` is what a port
    /// answers before the first start.
    pub fn build<'p>(
        place: Uncached<'p, MaybeUninit<Self>>,
        (rx, rest): (W, RestParts<C, W>),
        (cold, targets, limits): (Cold<C::Platform>, C::Targets, PowerLimits),
        (seen, session): (MacSeen, PortLink<C::Notify, C::Mac>),
        (counter, clock, hart): (C::Counter, C::Clock, W::Hart),
        channel: SupportedChannel<C::Caps>,
    ) -> Occupied<'p, Self> {
        crate::transmit::entries::serves::<C::Layout>();
        let (asks, way, session) = session.questions();
        let parts = Self {
            asks,
            cold,
            powers: ChannelPowers::new(targets, limits, channel.permitted()),
            last: LastRun::before_any(),
            rx,
            writes: LinkWrites::new(),
            needs: Needs::new(),
            seen,
            session,
            counter,
            clock,
            hart,
            channel,
            radio: Radio::Rests(AtRest::new(rest, way, Down::never_started())),
        };
        Occupied::fill(place.into_mut(), parts)
    }
}

/// The port of one installation `'id`, over the transmit side `T` ([`TxSide`]) and the receive
/// side `W` ([`RxSide`]): the installation's rights, and its parts where they lie.
pub struct Port<'r, 'id, C: PortTypes, T, W: ReceiveSide> {
    rights: Rights<'id>,
    tx: T,
    parts: &'r mut PortParts<C, W>,
}

impl<'r, 'id, C: PortTypes, T, W: ReceiveSide> Port<'r, 'id, C, T, W> {
    /// The port of a new installation, by its `rights`, over its transmit side and the `parts`.
    ///
    /// Whoever has the parts has them of a radio that rests: an installation's scope returns with
    /// its release alone
    /// ([`Released`](oer_protocols_ieee80211_contracts_lower_mac::Released)).
    ///
    /// The image's set of capabilities lies in the port's ([`crate::capabilities`]), or it does not build.
    pub const fn over(rights: Rights<'id>, tx: T, parts: &'r mut PortParts<C, W>) -> Self {
        crate::capabilities::narrowed::<C::Caps>();
        Self { rights, tx, parts }
    }

    /// What was served in the last run that ended, and how.
    pub const fn last_run(&self) -> &LastRun<W::Ring> {
        &self.parts.last
    }

    /// How long the primary channel was busy, this board's own frames among it: two readings give the
    /// time between them. `None`: no radio runs, whose MAC counts nothing.
    pub fn channel_busy(&mut self) -> Option<Reading<ChannelBusy>> {
        Some(self.parts.radio.runs()?.mac.open().mac().channel_busy())
    }

    /// The ring gone over, whatever was said, and no engine told: how many units are down.
    pub fn watch(&mut self, now: Instant) -> usize {
        if let Some(Runs { served, .. }) = self.parts.radio.runs() {
            self.parts.rx.came(served);
            let _waits = self.parts.rx.waits_on(served, now);
        }
        self.parts.rx.down()
    }

    /// The raw bits 2, 3, 4 and 9, taken.
    pub fn take_reception_ends(&mut self) -> u32 {
        match self.parts.radio.runs() {
            Some(runs) => runs.mac.open().mac_mut().take_reception_ends(),
            None => 0,
        }
    }

    /// The causes 5 and 24.
    pub fn close_auxiliaries(&mut self, closed: bool) {
        if let Some(runs) = self.parts.radio.runs() {
            runs.mac.open().mac_mut().close_auxiliary_causes(closed);
        }
    }

    /// The two octets.
    pub fn receive_sizes(&mut self, sizes: [u8; 2]) {
        if let Some(runs) = self.parts.radio.runs() {
            runs.mac.open().mac_mut().receive_sizes(sizes);
        }
    }

    /// The units that found no place in the ring, counted by the MAC.
    pub fn ring_full(&mut self) -> Option<u16> {
        Some(
            self.parts
                .radio
                .runs()?
                .mac
                .open()
                .mac()
                .receive_buffer_full_count(),
        )
    }

    /// The measure.
    pub fn gather(&mut self) -> &mut Gather {
        self.parts.rx.gather()
    }

    /// The running MAC, for a write of a link or an interface, with what the port keeps of them.
    /// `None` has one meaning: the stop came first, and the reset it ends in takes every key,
    /// agreement, rule and TSF with it, so there is nothing left to write. None comes before a
    /// start: the data flows by the proof of a run (`Running`), and an installation stops it
    /// before the port.
    fn writes(&mut self) -> Option<(&mut LinkWrites, &mut OpenMac<C::Mac>)> {
        let runs = self.parts.radio.runs()?;
        Some((&mut self.parts.writes, runs.mac.open()))
    }
}

/// What the end of a run asks of a transmit side.
pub trait TransmitSide {
    /// [`TxAir::ended_by_reset`].
    fn ended_by_reset<M: MacPlacement>(&mut self, mac: &ResetMac<M>);
    /// [`Book::home`].
    fn home(&self) -> Result<BuffersHome<'_>, usize>;
    /// [`TxAir::gate_closes`].
    fn gate_closes(&mut self);
    /// [`TxAir::out`].
    fn out(&self) -> AirOut<'_>;
}

impl<
    Q,
    R,
    B: Brand<Window = DmaWindow>,
    const PLACE: usize,
    const N: usize,
    const BYTES: usize,
    const QUEUES: usize,
> TransmitSide for TxSide<'_, Q, R, B, PLACE, N, BYTES, QUEUES>
where
    Q: TxQueuePlace<QUEUES>,
    R: Copy,
{
    fn ended_by_reset<M: MacPlacement>(&mut self, mac: &ResetMac<M>) {
        self.air.ended_by_reset(mac);
    }

    fn home(&self) -> Result<BuffersHome<'_>, usize> {
        self.book.home().map_err(Length::get)
    }

    fn gate_closes(&mut self) {
        self.air.gate_closes();
    }

    fn out(&self) -> AirOut<'_> {
        self.air.out()
    }
}

/// What the port says of its installation to its staging places.
struct Heard<'p, M: MacPlacement> {
    writes: &'p LinkWrites,
    channel: Channel,
    noise: Dbm,
    mac: &'p OpenMac<M>,
}

impl<M: MacPlacement> Reception for Heard<'_, M> {
    fn asks(&self, head: &RxHead) -> Asked {
        self.writes.asks(head)
    }
    fn verified(&self, header: &RxHeader, began: Reading<MacTime>) -> RxCryptoStatus {
        self.writes
            .verified((header, began), || self.mac.mac_local_time())
    }
    fn channel(&self) -> Channel {
        self.channel
    }
    fn noise(&self) -> Dbm {
        self.noise
    }
}

impl<'id, C: PortTypes, T, W: ReceiveSide> PortBase<'id> for Port<'_, 'id, C, T, W> {
    type Caps = C::Caps;
    type Layout = C::Layout;
}

impl<'id, C: PortTypes, T, W: ReceiveSide> PortRates<'id> for Port<'_, 'id, C, T, W> {
    fn channel(&self) -> Channel {
        self.parts.channel.channel()
    }
}

/// The gate's state is its place's: the port has nothing to write for it, and what waits for the air or
/// is on it is its queues' to say.
impl<'id, C: PortTypes, T: TransmitSide, W: ReceiveSide> GatePort<'id> for Port<'_, 'id, C, T, W> {
    fn gate_opened(&mut self, _: Sealed) {}

    fn begin_close(&mut self, _: Sealed, _: Instant) {
        self.tx.gate_closes();
    }

    fn poll_close(&mut self, _: Sealed, _: Instant) -> Poll<()> {
        match self.tx.out() {
            AirOut::Nothing(_) => Poll::Ready(()),
            // A chain held until the reset asked for the stop, which ends the closing too.
            AirOut::Ends | AirOut::UntilReset => Poll::Pending,
        }
    }
}

impl<'id, C: PortTypes, T, W: ReceiveSide> LinkCommands<'id> for Port<'_, 'id, C, T, W> {
    fn install_pairwise<I: InterfaceRole>(
        &mut self,
        _: Sealed,
        slot: &PairwiseSlot<'id, I>,
        peer: IndividualAddress,
        key: &Ccmp128Key,
    ) {
        if let Some((writes, mac)) = self.writes() {
            let at = ChainKey::Pairwise(slot.at());
            writes.install_pairwise(mac, (I::ROLE, at), peer, key);
        }
    }

    fn remove_pairwise<I: InterfaceRole>(&mut self, _: Sealed, key: &InstalledPairwise<'id, I>) {
        if let Some((writes, mac)) = self.writes() {
            writes.remove_key(mac, I::ROLE, ChainKey::Pairwise(key.at()));
        }
    }

    fn install_group<I: InterfaceRole>(
        &mut self,
        _: Sealed,
        slot: &GroupSlot<'id, I>,
        key_id: GroupKeyId,
        key: &Ccmp128Key,
    ) {
        if let Some((writes, mac)) = self.writes() {
            let at = ChainKey::Group(slot.at());
            writes.install_group(mac, (I::ROLE, at), key_id, key);
        }
    }

    fn remove_group<I: InterfaceRole>(&mut self, _: Sealed, installed: &InstalledGroup<'id, I>) {
        if let Some((writes, mac)) = self.writes() {
            writes.remove_key(mac, I::ROLE, ChainKey::Group(installed.at()));
        }
    }

    fn add_agreement<I: InterfaceRole>(
        &mut self,
        _: Sealed,
        slot: &AgreementSlot<'id, I>,
        agreement: &SupportedBlockAck<C::Caps>,
    ) {
        if let Some((_, mac)) = self.writes() {
            writes::add_agreement(mac, I::ROLE, slot.at(), agreement);
        }
    }

    fn end_agreement<I: InterfaceRole>(&mut self, _: Sealed, agreement: &Agreement<'id, I>) {
        if let Some((_, mac)) = self.writes() {
            writes::end_agreement(mac, I::ROLE, agreement.at(), agreement.tid());
        }
    }
}

impl<'id, C: PortTypes, T, W: ReceiveSide> ControlCommands<'id> for Port<'_, 'id, C, T, W> {
    fn set_receive<I: InterfaceRole>(
        &mut self,
        _: Sealed,
        _: &ReceiveOff<'id, I>,
        address: IndividualAddress,
        rule: &I::Receive<C::Caps>,
        protection: InterfaceProtection,
    ) {
        if let Some((writes, mac)) = self.writes() {
            let receives = (I::receives(rule), protection);
            writes.set_receive(mac, I::ROLE, address, receives);
        }
    }

    fn change_receive<I: InterfaceRole>(
        &mut self,
        _: Sealed,
        _: &Receiving<'id, I>,
        rule: &I::Receive<C::Caps>,
        protection: InterfaceProtection,
    ) {
        if let Some((writes, mac)) = self.writes() {
            writes.change_receive(mac, I::ROLE, (I::receives(rule), protection));
        }
    }

    fn end_receive<I: InterfaceRole>(&mut self, _: Sealed, _: &Receiving<'id, I>) {
        if let Some((writes, mac)) = self.writes() {
            writes.end_receive(mac, I::ROLE);
        }
    }

    /// The MAC writes this TSF into the Timestamp of the interface's Beacons and Probe Responses, and
    /// it goes at the rate of the system timer. SOURCE(esp32s31): HW_AP_BEACON_TIMESTAMP_RUN4_20261110,
    /// HW_SOFTAP_TSF_AND_SYSTIMER_ONE_RATE_20261224.
    ///
    /// Of a stopped radio nothing is written, and its stop takes the TSF's place back.
    fn start_tsf(&mut self, _: Sealed, _: &TsfStopped<'id>) -> Instant {
        if let Some((_, mac)) = self.writes() {
            mac.power_words().reset_and_start_softap_tsf();
        }
        self.parts.clock.now()
    }

    fn stop_tsf(&mut self, _: Sealed, _: &TsfRunning<'id>) {
        if let Some((_, mac)) = self.writes() {
            mac.power_words().stop_softap_tsf();
        }
    }

    fn set_values(&mut self, values: ValueCommand) {
        if let Some((_, mac)) = self.writes() {
            match values {
                ValueCommand::SetHe(state) => he::set(mac, state),
            }
        }
    }
}

impl<'id, C: PortTypes, T, W: ReceiveSide> ReceivePort<'id> for Port<'_, 'id, C, T, W> {
    type Meta = UnitMeta;
    type Held = W::Held;
    type Lent = W::Lent;
    const STAGING: usize = W::STAGING;
    const RING: RingUnits = W::UNITS;

    fn round_open(&mut self, _: &Sealed, now: Instant) -> usize {
        self.parts.rx.gather().at = Some(now);
        self.parts.rx.open()
    }

    fn round_service(&mut self, _: &Sealed, staged: &mut StagedPlaces) {
        // An installation has no round of a radio that does not run, which receives nothing.
        let Some(runs) = self.parts.radio.runs() else {
            return;
        };
        let mac = runs.mac.open();
        // Before the ring is served: what began before it lies there, or runs yet.
        let began = self.parts.writes.round_begins(|| mac.mac_local_time());
        let heard = Heard {
            writes: &self.parts.writes,
            channel: self.parts.channel.channel(),
            noise: Dbm::new(mac.noise_floor().dbm()),
            mac,
        };
        let served = &mut runs.served;
        let hart = &self.parts.hart;
        let before = self.parts.rx.gather().counts.units;
        let emptied = self.parts.rx.service(served, &heard, hart, staged);
        let took = self.parts.rx.gather().counts.units.wrapping_sub(before);
        let closes = self
            .parts
            .rx
            .gather()
            .closes(usize::try_from(took).unwrap_or(usize::MAX));
        if let Some(closed) = closes {
            runs.mac.open().mac_mut().close_receive_cause(closed);
        }
        if let (Emptied::Yes, Some(began)) = (emptied, began) {
            self.parts.writes.round_emptied(began);
        }
    }

    fn round_take(&mut self, _: &Sealed, place: Index<PLACES>) -> Option<Taken<W::Held>> {
        self.parts.rx.take(place)
    }

    fn round_unit(&self, _: &Sealed, place: Index<PLACES>) -> &Staged<UnitMeta> {
        self.parts.rx.unit(place)
    }

    fn round_held<'s>(&'s self, _: &Sealed, held: &'s W::Held) -> &'s [u8] {
        self.parts.rx.held(held)
    }

    fn round_joined(&self, _: &Sealed, place: Index<PLACES>) -> &[u8] {
        self.parts.rx.joined(place)
    }

    fn round_lend(&mut self, _: &Sealed, place: Index<PLACES>, held: W::Held) -> W::Lent {
        if let Some(runs) = self.parts.radio.runs() {
            let now = runs.mac.open().mac_local_time().count();
            let age = now.wrapping_sub(self.parts.rx.began(place));
            let [sum, most] = &mut self.parts.rx.gather().counts.age;
            *sum = sum.wrapping_add(age);
            *most = (*most).max(age);
        }
        self.parts.rx.lend(place, held)
    }

    fn round_close(&mut self, _: &Sealed, back: PlaceSet) -> Rest {
        let served = self.parts.radio.run().map(|runs| &runs.served);
        self.parts.rx.close(served, back, &self.parts.hart)
    }
}

/// The transmit side's book with the device over it, lent for one call.
type Lent<
    'a,
    'm,
    C,
    Q,
    R,
    B,
    const PLACE: usize,
    const N: usize,
    const BYTES: usize,
    const QUEUES: usize,
> = BookPort<'a, Q, R, Device<'a, 'm, C, Q, B, PLACE, N, BYTES>, N, TX_QUEUES, QUEUES>;

/// The device of the port over `C`.
type Device<'a, 'm, C, Q, B, const PLACE: usize, const N: usize, const BYTES: usize> = TxDevice<
    'a,
    'm,
    <C as PortTypes>::Mac,
    <C as PortTypes>::Caps,
    TxTime<'a, <C as PortTypes>::Counter, <C as PortTypes>::Clock>,
    Needs,
    Chain<Q>,
    B,
    PLACE,
    N,
    BYTES,
>;

impl<
    'id,
    C: PortTypes,
    W: ReceiveSide,
    Q: TxQueuePlace<QUEUES>,
    R: Copy,
    B: Brand<Window = DmaWindow>,
    const PLACE: usize,
    const N: usize,
    const BYTES: usize,
    const QUEUES: usize,
> Port<'_, 'id, C, TxSide<'_, Q, R, B, PLACE, N, BYTES, QUEUES>, W>
{
    /// How often a chain of the run ended without a completion's word, each cause apart: a
    /// diagnostic.
    pub fn transmit_counts(&self) -> TxCounts {
        self.tx.air.counts()
    }

    /// `call` with the book and the device: over the MAC's queues while the radio runs, with none
    /// while it is stopped.
    fn transmit<A>(
        &mut self,
        call: impl FnOnce(&mut Lent<'_, '_, C, Q, R, B, PLACE, N, BYTES, QUEUES>) -> A,
    ) -> A {
        let Self {
            tx:
                TxSide {
                    book,
                    installation,
                    air,
                },
            parts:
                PortParts {
                    needs,
                    counter,
                    clock,
                    radio,
                    powers,
                    ..
                },
            ..
        } = self;
        let mut queues;
        let mac = match radio.runs() {
            Some(runs) => {
                queues = runs.mac.open().transmit();
                TxMac::Runs(&mut queues, powers.table())
            }
            None => TxMac::Stopped,
        };
        let time = TxTime { counter, clock };
        call(&mut BookPort {
            book,
            device: &mut TxDevice {
                mac,
                parts: TxParts {
                    installation,
                    air,
                    counter: &time,
                    indication: needs,
                },
                sends: PhantomData,
            },
        })
    }
}

impl<
    'id,
    C: PortTypes,
    W,
    Q: TxQueue,
    R,
    B: Brand<Window = DmaWindow>,
    const PLACE: usize,
    const N: usize,
    const BYTES: usize,
    const QUEUES: usize,
> TxTypes for Port<'_, 'id, C, TxSide<'_, Q, R, B, PLACE, N, BYTES, QUEUES>, W>
where
    W: ReceiveSide,
{
    type Room = Room<TxRoom<B, PLACE, BYTES>, N>;
    type Block = Block<TxRoom<B, PLACE, BYTES>, N>;
    type Ack = ResponseSnr;
    type BlockAck = ResponseSnr;
    type Denial = NoDenial;
}

impl<
    'id,
    C,
    W,
    Q,
    R,
    B: Brand<Window = DmaWindow>,
    const PLACE: usize,
    const N: usize,
    const BYTES: usize,
    const QUEUES: usize,
> TxPort<Q, R, C::Caps, BYTES, N>
    for Port<'_, 'id, C, TxSide<'_, Q, R, B, PLACE, N, BYTES, QUEUES>, W>
where
    C: PortTypes,
    W: ReceiveSide,
    Q: TxQueuePlace<QUEUES>,
    R: Copy,
{
    fn lend(&mut self, queue: Q, front: FrontLength) -> Result<Self::Room, NoBuffer> {
        self.transmit(|port| port.lend(queue, front))
    }

    fn lay<I: InterfaceRole, E>(
        &mut self,
        room: Self::Room,
        write: impl FnOnce(Q, &mut [u8]) -> Result<Laying<R, BYTES>, E>,
    ) -> Result<(), NotLaid<E>> {
        self.transmit(|port| port.lay::<I, E>(room, write))
    }

    fn unused(&mut self, room: Self::Room) {
        self.transmit(|port| port.unused(room));
    }

    fn rooms_out(&self) -> Length<N> {
        self.tx.book.rooms_out()
    }

    fn buffers_free(&self) -> Length<N> {
        self.tx.book.buffers_free()
    }

    fn disown(&mut self, queue: Q) {
        self.transmit(|port| port.disown(queue));
    }

    fn lend_block(&mut self) -> Result<Self::Block, NoBuffer> {
        self.transmit(|port| port.lend_block())
    }

    fn lay_block<I: InterfaceRole, E>(
        &mut self,
        queue: Q,
        block: Self::Block,
        length: Length<BYTES>,
        write: impl FnOnce(&mut [u8]) -> Result<LayingBlock<R>, E>,
    ) -> Result<(), E> {
        self.transmit(|port| port.lay_block::<I, E>(queue, block, length, write))
    }

    fn block_unused(&mut self, block: Self::Block) {
        self.transmit(|port| port.block_unused(block));
    }

    fn publish<'c>(
        &mut self,
        queue: Q,
        publication: &mut impl Publish<'c, R, C::Caps>,
    ) -> Published<R> {
        self.transmit(|port| port.publish(queue, publication))
    }

    fn settle<E: Settlement<R>>(&mut self, ended: impl FnOnce(Q, SentOf<Self>) -> E) -> Option<E> {
        self.transmit(|port| port.settle(ended))
    }

    fn held(&self) -> Q::Set {
        self.tx.book.held()
    }

    fn queue(&self, queue: Q) -> QueueNow<N> {
        self.tx
            .book
            .queue(queue, |hardware| self.tx.air.is(hardware))
    }

    fn air(&self, contender: TxContender) -> HardwareIs {
        self.tx
            .book
            .air(contender, |hardware| self.tx.air.is(hardware))
    }

    fn withdraw(&mut self, queue: Q) -> Option<R> {
        self.transmit(|port| port.withdraw(queue))
    }

    fn rewrite(&mut self, queue: Q, write: impl FnMut(&mut R, Waiting<'_>)) {
        self.transmit(|port| port.rewrite(queue, write));
    }
}

impl<
    'id,
    C,
    W,
    Q,
    R,
    B: Brand<Window = DmaWindow>,
    const PLACE: usize,
    const N: usize,
    const BYTES: usize,
    const QUEUES: usize,
> PortWake<'id> for Port<'_, 'id, C, TxSide<'_, Q, R, B, PLACE, N, BYTES, QUEUES>, W>
where
    C: PortTypes,
    W: ReceiveSide,
    Q: TxQueuePlace<QUEUES>,
    R: Copy,
{
    /// The facts. What rises pends the task's line, so nothing of `cx` is registered.
    fn poll_facts(&mut self, _: &mut Context<'_>, now: Instant) -> Facts {
        let began = begins();
        let tx = self.transmit(|port| port.device.has_ended());
        // Before the ring is walked: a unit that lands behind the walk leaves its word for the next
        // look. Taken behind it, the word would go with a walk that had not seen the unit.
        let kept = core::mem::replace(&mut self.parts.rx.gather().kept, MacInterruptSeenSet::EMPTY);
        let seen = self.parts.seen.take().union(kept);
        let looks = self.parts.rx.gather().looks(now, tx.is_raised());
        let (rx, ring) = match self.parts.radio.runs() {
            Some(Runs { served, mac, .. }) => {
                if seen.contains(MacInterruptSeen::RxSuccess) || looks == Looks::Anyway {
                    self.parts.rx.came(served);
                }
                let works = match looks {
                    Looks::Not => Signal::Quiet,
                    Looks::AsSaid | Looks::Anyway => {
                        self.parts.rx.has_work(Some(served), now, tx.is_raised())
                    }
                };
                if self.parts.rx.gather().opens(now, works.is_raised()) {
                    mac.open().mac_mut().close_receive_cause(false);
                }
                (works, self.parts.rx.needs_stop(served))
            }
            // A start owes a walk, whatever was said before it.
            None => {
                self.parts.rx.gather().cause = Cause::Open;
                (self.parts.rx.has_work(None, now, true), Signal::Quiet)
            }
        };
        let (needs_stop, is) = self.parts.needs.look(ring, seen, &mut self.parts.session);
        if let (Some(runs), LineIs::ToOpen) = (self.parts.radio.run(), is) {
            runs.line.again();
        }
        self.parts.rx.gather().counts.ends(2, began);
        Facts { tx, rx, needs_stop }
    }

    // In the wait of the level's task: a landing alone, which ends no wait.
    #[oer_portable_memory_hot::uncached]
    fn rests(&mut self, now: Instant) -> bool {
        const LANDING: MacInterruptSeenSet = MacInterruptSeen::RxSuccess
            .set()
            .union(MacInterruptSeen::Auxiliary.set());
        if !self.parts.rx.gather().cheap() {
            return false;
        }
        let began = begins();
        let seen = self.parts.seen.take();
        let landed = seen.contains(MacInterruptSeen::RxSuccess) && seen.without(LANDING).is_empty();
        let rests = match self.parts.radio.runs() {
            Some(Runs { served, .. }) if landed => {
                self.parts.rx.came(served);
                self.parts.rx.waits_on(served, now)
            }
            _ => None,
        };
        let gather = self.parts.rx.gather();
        if rests.is_none() {
            gather.kept = gather.kept.union(seen);
        }
        gather.counts.ends(3, began);
        rests == Some(true)
    }

    /// The next look at the ready edge of a MAC that starts, which the start's own poll moves, or the
    /// nearest bound of a chain that has no end yet.
    fn deadline(&self) -> Option<Instant> {
        let start = self.parts.radio.deadline();
        start
            .into_iter()
            .chain(self.tx.air.deadline())
            .chain(self.parts.rx.due())
            .min()
    }
}

#[cfg(test)]
pub(crate) mod tests;
