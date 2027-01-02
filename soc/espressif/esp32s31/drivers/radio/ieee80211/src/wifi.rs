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
use core::ops::Deref;
use core::task::{Context, Poll};
use oer_ip_espressif_wifi_mac_block::RxUnitsPerInterrupt;
use oer_ip_espressif_wifi_mac_receive_order::Anomaly;

use crate::places::MacPlaces;
use crate::transmit::ResponseSnr;
use crate::{
    RingRecord,
    client::{OpenMac, ResetMac},
    init::{MacColdStartConfig, MacDelayEntropy},
};
use oer_ip_espressif_modem_pwr_block::MacTime;
use oer_ip_espressif_wifi_mac_block::{
    ChannelBusy,
    events::MacInterruptSeen,
    transmit::{TxInstallation, TxRoom},
};
use oer_portable_memory_dma::arena::{Arena, Brand, HandleSet, Home};
use oer_portable_memory_hand_over::QueueNotify;
use oer_portable_memory_placement::{Occupied, Uncached};
use oer_portable_time_contracts_clock::Clock;
use oer_portable_time_contracts_settle::SettleCounter;
use oer_portable_time_values::{Duration, Instant};
use oer_portable_values_bounded::{Index, Length};
use oer_portable_values_counter::Reading;
use oer_portable_values_power::Dbm;
use oer_protocols_ieee802_wire::IndividualAddress;
use oer_protocols_ieee80211_contracts_lower_mac::{
    Agreement, AgreementSlot, Behind, ChainKey, ControlCommands, Facts, Front, FrontLength,
    GatePort, GroupSlot, HardwareIs, Ieee80211Capabilities, InstalledGroup, InstalledPairwise,
    InterfaceProtection, InterfaceRole, JoinedUnits, Laying, LayingBlock, Layout, LinkCommands,
    MacCounts, NoBuffer, NotLaid, PLACES, PairwiseSlot, PlaceSet, PortBase, PortRates, PortWake,
    Prepared, Publish, Published, QueueNow, ReceiveOff, ReceivePort, Receiving, Rest, RingUnits,
    RxCryptoStatus, RxHead, RxHeader, SentOf, Settlement, Signal, Staged, StagedPlaces, Start,
    SupportedBlockAck, SupportedChannel, Taken, TsfRunning, TsfStopped, TxContender, TxPort,
    TxQueue, TxQueuePlace, TxTypes, ValueCommand, data::Sealed,
};
use oer_protocols_ieee80211_contracts_security::Ccmp128Key;
use oer_protocols_ieee80211_transmit_book::{
    Block, Book, BuffersHome, Chain, Port as BookPort, Room,
};
use oer_protocols_ieee80211_wire::{ccmp::GroupKeyId, channel::Channel};
use oer_protocols_radio_regulatory::PowerLimits;
use oer_soc_espressif_esp32s31_root::layouts::DmaWindow;

pub mod radio;

use radio::{AtRest, Radio, RestParts, Runs};

use crate::{
    ClosedLine, MacSeen, OpenLine, PortEnds, PublishedRing, ServedRing, he,
    life::{Down, LineIs, Needs, Rights, StopRecord},
    link::{PortLink, Questions, StopNeeded},
    powers::{ChannelPowers, PowerTargets},
    received::UnitMeta,
    server::{Ended, Serving},
    staged::{Asked, HeldUnit, LentUnit, PlacesHome, Reception, Staging, Up},
    transmit::{
        AirOut, NoDenial, TX_QUEUES, TxAir, TxCounts, TxDevice, TxLaid, TxMac, TxParts, TxTime,
    },
    walk::Ends,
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
    pub air: Occupied<'p, TxAir<Chain<Q, N>, N>>,
}

/// The receive side's parts: `STAGING` places over the arena of `H`'s brand, and the port's ends of what lies
/// between it and the service of a ring `R`, whose units go down a queue of `DOWN` cells and are joined in `LONG`
/// places of `L` octets.
pub struct RxSide<
    'p,
    H: Home,
    R: ServedRing<Spares: 'static>,
    const BYTES: usize,
    const L: usize,
    const DOWN: usize,
    const LONG: usize,
    const STAGING: usize,
> {
    arena: Arena<H::Brand, BYTES>,
    staging: &'p mut Staging<H, L, STAGING>,
    ends: PortEnds<R::Spares, L, DOWN, LONG>,
    ring: PhantomData<fn() -> R>,
}

impl<
    'p,
    H: Home,
    R: ServedRing<Spares = HandleSet<H::Brand>>,
    const BYTES: usize,
    const L: usize,
    const DOWN: usize,
    const LONG: usize,
    const STAGING: usize,
> RxSide<'p, H, R, BYTES, L, DOWN, LONG, STAGING>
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
    /// #     HalRing, PortEnds, staged::Staging, wifi::RxSide,
    /// # };
    /// # use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::registers::WifiRxDmaRegisters;
    /// # oer_portable_memory_dma::arena! {
    /// #     Rx: window oer_soc_espressif_esp32s31_root::layouts::DmaWindow, count 16, size 128, floor 56,
    /// #         placed by oer_soc_espressif_esp32s31_root::dma_static in block "doc_side",
    /// #         for oer_portable_memory_placement::Program;
    /// # }
    /// # struct Port;
    /// # static SET: UncachedShared<HandleSet<Rx>> = UncachedShared::placed(HandleSet::new());
    /// # impl Home for Port {
    /// #     type Brand = Rx;
    /// #     const SET: UncachedRef<HandleSet<Rx>> = SET.shared();
    /// # }
    /// type Ring = HalRing<Rx, 2048, 10, WifiRxDmaRegisters>;
    /// // Sixteen buffers: ten in the ring, two staging places, one more, and three rooms of the
    /// // transmit side; and one long place.
    /// pub fn side(
    ///     arena: Arena<Rx, 2048>,
    ///     staging: Uncached<'static, Staging<Port, 192, 2>>,
    ///     ends: PortEnds<HandleSet<Rx>, 192, 4, 1>,
    /// ) -> RxSide<'static, Port, Ring, 2048, 192, 4, 1, 2> {
    ///     RxSide::new::<3>(arena, staging, ends)
    /// }
    /// # let _made: fn(
    /// #     Arena<Rx, 2048>,
    /// #     Uncached<'static, Staging<Port, 192, 2>>,
    /// #     PortEnds<HandleSet<Rx>, 192, 4, 1>,
    /// # ) -> RxSide<'static, Port, Ring, 2048, 192, 4, 1, 2> = side;
    /// ```
    ///
    /// Another geometry does not build:
    ///
    /// ```compile_fail,E0080
    /// # use oer_portable_memory_dma::arena::{Arena, HandleSet, Home};
    /// # use oer_portable_memory_placement::{Uncached, UncachedRef, UncachedShared};
    /// # use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::{
    /// #     HalRing, PortEnds, staged::Staging, wifi::RxSide,
    /// # };
    /// # use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::registers::WifiRxDmaRegisters;
    /// # oer_portable_memory_dma::arena! {
    /// #     Rx: window oer_soc_espressif_esp32s31_root::layouts::DmaWindow, count 16, size 128, floor 56,
    /// #         placed by oer_soc_espressif_esp32s31_root::dma_static in block "doc_side",
    /// #         for oer_portable_memory_placement::Program;
    /// # }
    /// # struct Port;
    /// # static SET: UncachedShared<HandleSet<Rx>> = UncachedShared::placed(HandleSet::new());
    /// # impl Home for Port {
    /// #     type Brand = Rx;
    /// #     const SET: UncachedRef<HandleSet<Rx>> = SET.shared();
    /// # }
    /// type Ring = HalRing<Rx, 2048, 10, WifiRxDmaRegisters>;
    /// // A cell too few in the queue down.
    /// pub fn side(
    ///     arena: Arena<Rx, 2048>,
    ///     staging: Uncached<'static, Staging<Port, 192, 2>>,
    ///     ends: PortEnds<HandleSet<Rx>, 192, 3, 1>,
    /// ) -> RxSide<'static, Port, Ring, 2048, 192, 3, 1, 2> {
    ///     RxSide::new::<3>(arena, staging, ends)
    /// }
    /// # let _made: fn(
    /// #     Arena<Rx, 2048>,
    /// #     Uncached<'static, Staging<Port, 192, 2>>,
    /// #     PortEnds<HandleSet<Rx>, 192, 3, 1>,
    /// # ) -> RxSide<'static, Port, Ring, 2048, 192, 3, 1, 2> = side;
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
        ends: PortEnds<HandleSet<H::Brand>, L, DOWN, LONG>,
    ) -> Self {
        const {
            let ring = R::DESCRIPTORS;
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
            ends,
            ring: PhantomData,
        }
    }
}

/// What a port asks of its receive side: [`RxSide`]'s operations under names that say no geometry.
pub trait ReceiveSide {
    /// The ring served.
    type Ring: PublishedRing;
    /// The server's ends, while no ring is served.
    type Resting;
    /// The ring at work.
    type Serving;
    /// The owner of a taken unit's octets: it borrows nothing.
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
    ) -> (Self::Ring, <Self::Ring as ServedRing>::Enabled);
    /// [`Serving::start`].
    fn start(
        &mut self,
        at: Self::Resting,
        ring: (Self::Ring, <Self::Ring as ServedRing>::Enabled),
    ) -> Self::Serving;
    /// [`Serving::stop`].
    fn stop(&mut self, served: Self::Serving) -> Ended<Self::Resting, Self::Ring>;
    /// [`Staging::stop`].
    fn at_reset(&mut self);
    /// [`Serving::anomaly`].
    fn anomaly(
        &mut self,
        served: &mut Self::Serving,
    ) -> Option<Anomaly<<Self::Ring as ServedRing>::Control>>;
    /// [`Serving::came`].
    fn came(&mut self, served: &mut Self::Serving);
    /// Whether a round has work: a place is free for a unit that is down, or a loan came home that
    /// somebody waits for ([`Facts::rx`](oer_protocols_ieee80211_contracts_lower_mac::Facts::rx)). The
    /// ring of a port that serves it itself is served for the answer where a walk is owed
    /// ([`Serving::look`]); `None`: no ring is served. Of a loan that is waited for and did not come, the
    /// one that comes next wakes `cx`.
    fn has_work(&mut self, served: Option<&mut Self::Serving>, cx: &Context<'_>) -> Signal;
    /// [`Staging::home`], what came home taken first.
    fn home(&mut self) -> Result<PlacesHome<'_>, usize>;
    /// [`Staging::waits`], of a task that looks at [`Self::home`] behind it.
    fn waits_home(&self, cx: &Context<'_>);
    /// [`Staging::open`], and whoever serves the ring told of what went up.
    fn open(&mut self, served: Option<&mut Self::Serving>) -> usize;
    /// [`Serving::wants_place`].
    fn stands(&mut self, served: &mut Self::Serving) -> Signal;
    /// [`Staging::joined_units`].
    fn joined_units(&self) -> JoinedUnits;
    /// The ring served, and what is down staged ([`Staging::stage`]) as `staged` says; whether the queue down is
    /// empty behind it.
    fn service(
        &mut self,
        served: &mut Self::Serving,
        reception: &impl Reception,
        staged: &mut StagedPlaces,
    ) -> Emptied;
    /// [`Staging::take`].
    fn take(&mut self, place: Index<PLACES>) -> Option<Taken<Self::Held>>;
    /// [`Staging::unit`].
    fn unit(&self, place: Index<PLACES>) -> &Staged<UnitMeta>;
    /// [`Staging::held`].
    fn held<'s>(&'s self, place: Index<PLACES>, held: &'s Self::Held) -> &'s [u8];
    /// [`Staging::lend`].
    fn lend(&mut self, place: Index<PLACES>, held: Self::Held) -> Self::Lent;
    /// [`Staging::close`], and whoever serves the ring told of what went up.
    fn close(&mut self, served: Option<&mut Self::Serving>, back: PlaceSet) -> Rest;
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
    R: PublishedRing<Spares = HandleSet<H::Brand>>,
    const BYTES: usize,
    const L: usize,
    const DOWN: usize,
    const LONG: usize,
    const STAGING: usize,
> ReceiveSide for RxSide<'_, H, R, BYTES, L, DOWN, LONG, STAGING>
{
    type Ring = R;
    type Resting = Ends<'static, 'static, R::Spares, L, L, DOWN, LONG>;
    type Serving = Serving<R, L, DOWN, LONG>;
    type Held = HeldUnit<H, L>;
    type Lent = LentUnit<H, BYTES, L>;
    const STAGING: usize = STAGING;
    const UNITS: RingUnits = {
        // A unit in each descriptor, and one in each cell of the queue down.
        let units = R::DESCRIPTORS.saturating_add(DOWN);
        match Index::<256>::new(units) {
            Ok(units) => match NonZeroU8::new(units.to_u8()) {
                Some(units) => RingUnits::new(units),
                None => panic!("a ring has a descriptor at least"),
            },
            Err(_) => panic!("the ring and the queue down are counted by an octet"),
        }
    };

    fn publish<Q>(&self, rest: R::Rest, mac: &mut OpenMac<R::Mac, Q>) -> (R, R::Enabled) {
        R::publish::<L, _>(rest, mac)
    }

    fn start(&mut self, at: Self::Resting, (ring, walker): (R, R::Enabled)) -> Self::Serving {
        Serving::start(at, ring, walker)
    }

    fn stop(&mut self, served: Self::Serving) -> Ended<Self::Resting, R> {
        served.stop(&self.ends)
    }

    fn at_reset(&mut self) {
        self.staging.stop(&self.ends);
    }

    fn anomaly(
        &mut self,
        served: &mut Self::Serving,
    ) -> Option<Anomaly<<Self::Ring as ServedRing>::Control>> {
        served.anomaly()
    }

    fn came(&mut self, served: &mut Self::Serving) {
        served.came();
    }

    #[oer_portable_memory_uncached::uncached]
    fn has_work(&mut self, served: Option<&mut Self::Serving>, cx: &Context<'_>) -> Signal {
        // Who waits for a buffer that came home: a unit without a place, and of a radio that does not
        // run whoever waits for all of its memory. A ring that stands without a spare waits for a
        // place too: the arena has a buffer a staging place beyond the ring's (`RxSide::new`), so
        // with no spare and no unit down every place holds one. Nobody else waits: the next round
        // takes it.
        if !self.staging.has_room().is_raised() {
            return self.staging.waits_for_one(&self.ends, cx);
        }
        let nobody_down = match &served {
            Some(_) => Signal::Quiet,
            None => self.staging.waits_for_one(&self.ends, cx),
        };
        let stands = served.is_some_and(|served| {
            served.look();
            self.ends.down.is_empty() && served.wants_place().is_raised()
        });
        let ends = &self.ends;
        // A ring that stands for a long place waits for one, whatever is free here.
        if stands {
            return self.staging.waits_for_long(ends, cx);
        }
        match ends.down.is_empty() {
            true => nobody_down,
            false => Signal::Raised,
        }
    }

    fn home(&mut self) -> Result<PlacesHome<'_>, usize> {
        // The radio does not run: nobody serves its ring.
        let _: (usize, Up) = self.staging.open(&mut self.ends);
        self.staging.home()
    }

    fn waits_home(&self, cx: &Context<'_>) {
        self.staging.waits(cx);
    }

    #[oer_portable_memory_uncached::uncached]
    fn stands(&mut self, served: &mut Self::Serving) -> Signal {
        served.wants_place()
    }

    #[oer_portable_memory_uncached::uncached]
    fn open(&mut self, served: Option<&mut Self::Serving>) -> usize {
        let (freed, up) = self.staging.open(&mut self.ends);
        if let (Some(served), Up::Something) = (served, up) {
            // As in `service`: the port's next look serves what was left.
            let _: Rest = served.went_up();
        }
        freed
    }

    fn joined_units(&self) -> JoinedUnits {
        self.staging.joined_units()
    }

    #[oer_portable_memory_uncached::uncached]
    fn service(
        &mut self,
        served: &mut Self::Serving,
        reception: &impl Reception,
        staged: &mut StagedPlaces,
    ) -> Emptied {
        let Self {
            arena,
            staging,
            ends,
            ..
        } = self;
        served.serve();
        let up = staging.stage(arena, ends, reception, staged);
        if up == Up::Something {
            // Units may be left in the ring for want of what went up now: the port's next look at
            // its facts serves them.
            let _: Rest = served.went_up();
        }
        match ends.down.is_empty() {
            true => Emptied::Yes,
            false => Emptied::No,
        }
    }

    fn take(&mut self, place: Index<PLACES>) -> Option<Taken<HeldUnit<H, L>>> {
        self.staging.take::<BYTES, LONG>(&self.arena, place)
    }

    fn unit(&self, place: Index<PLACES>) -> &Staged<UnitMeta> {
        self.staging.unit(place)
    }

    fn held<'s>(&'s self, place: Index<PLACES>, held: &'s HeldUnit<H, L>) -> &'s [u8] {
        self.staging.held(&self.arena, place, held)
    }

    fn lend(&mut self, place: Index<PLACES>, held: HeldUnit<H, L>) -> LentUnit<H, BYTES, L> {
        self.staging.lend(&self.arena, place, held)
    }

    #[oer_portable_memory_uncached::uncached]
    fn close(&mut self, served: Option<&mut Self::Serving>, back: PlaceSet) -> Rest {
        let (rest, up) = self.staging.close(&mut self.ends, back);
        let left = match (served, up) {
            (Some(served), Up::Something) => served.went_up(),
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
    type Mac: MacPlaces + 'static;
    /// What the session pends the port's task by.
    type Notify: QueueNotify + 'static;
    /// What a cold start of the MAC asks of the platform.
    type Platform: MacDelayEntropy;
    /// The powers that the PHY is calibrated for.
    type Targets: PowerTargets;
    /// What fails in the session under a run that goes, as its record names it.
    type Failure: Copy + 'static;
    /// The line of the MAC's handler, closed.
    type Line: ClosedLine;
    /// How many units of one PPDU the MAC receives for one interrupt: the composition's, by its ring and its
    /// receive window ([`units_per_interrupt`](crate::units_per_interrupt)).
    const UNITS_PER_INTERRUPT: RxUnitsPerInterrupt;
}

/// The port's ends of its link to the session.
type LinkOf<C> =
    PortLink<<C as PortTypes>::Notify, <C as PortTypes>::Failure, <C as PortTypes>::Mac>;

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
    /// What was served in the last run that ended.
    last: RingRecord,
    rx: W,
    writes: LinkWrites,
    needs: Needs<<W::Ring as ServedRing>::Control, C::Failure>,
    seen: MacSeen,
    session: StopNeeded<C::Failure>,
    counter: C::Counter,
    clock: C::Clock,
    /// The channel of the run, or the last one's.
    channel: SupportedChannel<C::Caps>,
    radio: Radio<C, W>,
}

impl<C: PortTypes, W: ReceiveSide> PortParts<C, W> {
    /// The parts of a stopped radio, built in `place`, which is not cached, for the ring's server is
    /// among them, and where they stay for the program's life: the
    /// receive side and what a start takes (`rest`), what each cold start asks and the PHY's targets
    /// with the board's limits, what the MAC's handler latches and the session's link, the settles'
    /// counter and the clock. `channel` is what a port
    /// answers before the first start.
    pub fn build<'p>(
        place: Uncached<'p, MaybeUninit<Self>>,
        (rx, rest): (W, RestParts<C, W>),
        (cold, targets, limits): (Cold<C::Platform>, C::Targets, PowerLimits),
        (seen, session): (MacSeen, LinkOf<C>),
        (counter, clock): (C::Counter, C::Clock),
        channel: SupportedChannel<C::Caps>,
    ) -> Occupied<'p, Self> {
        crate::transmit::entries::serves::<C::Layout>();
        let (asks, way, session) = session.questions();
        let parts = Self {
            asks,
            cold,
            powers: ChannelPowers::new(targets, limits, channel.permitted()),
            last: RingRecord::default(),
            rx,
            writes: LinkWrites::new(),
            needs: Needs::new(),
            seen,
            session,
            counter,
            clock,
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
    /// The image's set of capabilities lies in the port's ([`crate::capabilities`]), or it does not build; and
    /// the ring takes the units of an interrupt beside the descriptor it holds and its tail, for the MAC tells
    /// of none before.
    pub const fn over(rights: Rights<'id>, tx: T, parts: &'r mut PortParts<C, W>) -> Self {
        const {
            let ring = <W::Ring as ServedRing>::DESCRIPTORS;
            if ring < C::UNITS_PER_INTERRUPT as usize + 2 {
                panic!("the ring holds every unit that comes before the MAC tells of one");
            }
        }
        crate::capabilities::narrowed::<C::Caps>();
        Self { rights, tx, parts }
    }

    /// What was served in the last run that ended.
    pub const fn last_run(&self) -> &RingRecord {
        &self.parts.last
    }

    /// The stops that it asked for itself, and what was seen at the last: a record, by which nothing is decided.
    pub const fn own_stops(&self) -> &StopRecord<<W::Ring as ServedRing>::Control, C::Failure> {
        self.parts.needs.record()
    }

    /// The units that it joined of several buffers since its parts were made.
    pub fn joined_units(&self) -> JoinedUnits {
        self.parts.rx.joined_units()
    }

    /// MEASURE: the Triggers taken, the answers, their QoS Nulls and the answers withheld.
    pub fn triggers(&mut self) -> Option<[u16; 4]> {
        let said = self
            .parts
            .radio
            .runs()?
            .mac
            .open()
            .mac()
            .he_trigger_based_statistics();
        Some([
            said.rx_trigger_count,
            said.transmission_count,
            said.qos_null_count,
            said.withheld,
        ])
    }

    /// Where the MAC's counters of what it received and did not give stand, read now. `None`: no radio runs.
    pub fn mac_counts(&self) -> Option<MacCounts> {
        let losses = self
            .parts
            .radio
            .run()?
            .mac
            .readings()
            .mac()
            .receive_losses();
        Some(MacCounts {
            spoiled: Reading::new(losses.fcs_error),
            without_a_buffer: Reading::new(losses.buffer_full),
            overflows: Reading::new(losses.fifo_overflow),
        })
    }

    /// How long the primary channel was busy, this board's own frames among it: two readings give the
    /// time between them. `None`: no radio runs, whose MAC counts nothing.
    pub fn channel_busy(&mut self) -> Option<Reading<ChannelBusy>> {
        Some(self.parts.radio.runs()?.mac.open().mac().channel_busy())
    }

    /// MEASURE: what the receiver counted.
    pub fn receive_counts(&mut self) -> Option<[u32; 14]> {
        let counts = self
            .parts
            .radio
            .runs()?
            .mac
            .open()
            .mac()
            .receive_statistics();
        let (first, errors) = (counts.primary, counts.decode_errors);
        Some([
            first.fcs_error.into(),
            first.abort.into(),
            first.signal_field.into(),
            first.end.into(),
            errors.brx.get(),
            errors.nrx.get(),
            errors.nrx_abort.get(),
            errors.nrx_restart.get(),
            errors.nrx_service.get(),
            errors.nrx_unsupported.get(),
            errors.nrx_he_format.get(),
            errors.nrx_ht_sig.get(),
            errors.nrx_he_unsupported.get(),
            errors.nrx_he_sig_a_crc.get(),
        ])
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
    fn ended_by_reset<M: MacPlaces>(&mut self, mac: &ResetMac<M>);
    /// [`Book::home`].
    fn home(&self) -> Result<BuffersHome<'_>, usize>;
    /// [`TxAir::gate_closes`].
    fn gate_closes(&mut self);
    /// [`TxAir::take_back`].
    fn take_back(&mut self);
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
    fn ended_by_reset<M: MacPlaces>(&mut self, mac: &ResetMac<M>) {
        self.air.ended_by_reset(mac);
    }

    fn home(&self) -> Result<BuffersHome<'_>, usize> {
        self.book.home().map_err(Length::get)
    }

    fn gate_closes(&mut self) {
        self.air.gate_closes();
    }

    fn take_back(&mut self) {
        self.air.take_back();
    }

    fn out(&self) -> AirOut<'_> {
        self.air.out()
    }
}

/// What the port says of its installation to its staging places.
struct Heard<'p, M: MacPlaces> {
    writes: &'p LinkWrites,
    channel: Channel,
    noise: Dbm,
    mac: &'p OpenMac<M>,
}

impl<M: MacPlaces> Reception for Heard<'_, M> {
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

impl<'id, C: PortTypes, T: TransmitSide, W: ReceiveSide> LinkCommands<'id>
    for Port<'_, 'id, C, T, W>
{
    fn install_pairwise<I: InterfaceRole>(
        &mut self,
        _: Sealed,
        slot: &PairwiseSlot<'id, I>,
        peer: IndividualAddress,
        key: &Ccmp128Key,
    ) {
        self.tx.take_back();
        if let Some((writes, mac)) = self.writes() {
            let at = ChainKey::Pairwise(slot.at());
            writes.install_pairwise(mac, (I::ROLE, at), peer, key);
        }
    }

    fn remove_pairwise<I: InterfaceRole>(&mut self, _: Sealed, key: &InstalledPairwise<'id, I>) {
        self.tx.take_back();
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
        self.tx.take_back();
        if let Some((writes, mac)) = self.writes() {
            let at = ChainKey::Group(slot.at());
            writes.install_group(mac, (I::ROLE, at), key_id, key);
        }
    }

    fn remove_group<I: InterfaceRole>(&mut self, _: Sealed, installed: &InstalledGroup<'id, I>) {
        self.tx.take_back();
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

impl<'id, C: PortTypes, T: TransmitSide, W: ReceiveSide> ControlCommands<'id>
    for Port<'_, 'id, C, T, W>
{
    fn set_receive<I: InterfaceRole>(
        &mut self,
        _: Sealed,
        _: &ReceiveOff<'id, I>,
        address: IndividualAddress,
        rule: &I::Receive<C::Caps>,
        protection: InterfaceProtection,
    ) {
        self.tx.take_back();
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
        self.tx.take_back();
        if let Some((writes, mac)) = self.writes() {
            writes.change_receive(mac, I::ROLE, (I::receives(rule), protection));
        }
    }

    fn end_receive<I: InterfaceRole>(&mut self, _: Sealed, _: &Receiving<'id, I>) {
        self.tx.take_back();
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
        // Without a run it is the last run's, and the next start has none.
        if let ValueCommand::SetPower(network) = values {
            self.parts.powers.limited(network);
        }
        let Some(runs) = self.parts.radio.runs() else {
            return;
        };
        let mac = runs.mac.open();
        match values {
            ValueCommand::SetHe(state) => he::set(mac, state),
            ValueCommand::SetSoundingReport(report) => he::report(mac, report),
            // The next chain takes the table of itself.
            ValueCommand::SetPower(_) => mac.set_powers(self.parts.powers.table()),
        }
    }
}

impl<'id, C: PortTypes, T, W: ReceiveSide> ReceivePort<'id> for Port<'_, 'id, C, T, W> {
    type Meta = UnitMeta;
    type Held = W::Held;
    type Lent = W::Lent;
    const STAGING: usize = W::STAGING;
    const RING: RingUnits = W::UNITS;

    fn round_open(&mut self, _: &Sealed, _: Instant) -> usize {
        let served = self.parts.radio.runs().map(|runs| &mut runs.served);
        self.parts.rx.open(served)
    }

    fn round_service(&mut self, _: &Sealed, staged: &mut StagedPlaces) {
        // A round is opened without a run too, and rightly: the network and the controller let units go when they like,
        // behind the radio's stop as well, and the installation's release waits for them, which `round_open` takes
        // home. The ring is not there then, and that nothing was staged is its true answer, as of an empty one.
        let Some(runs) = self.parts.radio.runs() else {
            return;
        };
        let mac = runs.mac.open();
        // Before the ring is served: what began before it lies there, or runs yet.
        let began = self.parts.writes.round_begins(|| mac.mac_local_time());
        let heard = Heard {
            writes: &self.parts.writes,
            channel: self.parts.channel.channel(),
            noise: Dbm::new(mac.noise_floor().level().dbm()),
            mac,
        };
        let served = &mut runs.served;
        let emptied = self.parts.rx.service(served, &heard, staged);
        if let (Emptied::Yes, Some(began)) = (emptied, began) {
            self.parts.writes.round_emptied(began);
        }
    }

    fn round_stands(&mut self, _: &Sealed) -> Signal {
        match self.parts.radio.runs() {
            Some(runs) => self.parts.rx.stands(&mut runs.served),
            None => Signal::Quiet,
        }
    }

    fn round_take(&mut self, _: &Sealed, place: Index<PLACES>) -> Option<Taken<W::Held>> {
        self.parts.rx.take(place)
    }

    fn round_unit(&self, _: &Sealed, place: Index<PLACES>) -> &Staged<UnitMeta> {
        self.parts.rx.unit(place)
    }

    fn round_held<'s>(&'s self, _: &Sealed, place: Index<PLACES>, held: &'s W::Held) -> &'s [u8] {
        self.parts.rx.held(place, held)
    }

    fn round_lend(&mut self, _: &Sealed, place: Index<PLACES>, held: W::Held) -> W::Lent {
        self.parts.rx.lend(place, held)
    }

    fn round_close(&mut self, _: &Sealed, back: PlaceSet) -> Rest {
        let served = self.parts.radio.runs().map(|runs| &mut runs.served);
        self.parts.rx.close(served, back)
    }
}

/// The transmit side's book with the device over it, lent for one call.
type Lent<
    'a,
    'm,
    C,
    W,
    Q,
    R,
    B,
    const PLACE: usize,
    const N: usize,
    const BYTES: usize,
    const QUEUES: usize,
> = BookPort<'a, Q, R, Device<'a, 'm, C, W, Q, B, PLACE, N, BYTES>, N, TX_QUEUES, QUEUES>;

/// The device of the port over `C`.
type Device<'a, 'm, C, W, Q, B, const PLACE: usize, const N: usize, const BYTES: usize> = TxDevice<
    'a,
    'm,
    <C as PortTypes>::Mac,
    <C as PortTypes>::Caps,
    TxTime<'a, <C as PortTypes>::Counter, <C as PortTypes>::Clock>,
    Needs<<<W as ReceiveSide>::Ring as ServedRing>::Control, <C as PortTypes>::Failure>,
    Chain<Q, N>,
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
        call: impl FnOnce(&mut Lent<'_, '_, C, W, Q, R, B, PLACE, N, BYTES, QUEUES>) -> A,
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
    fn lend(&mut self, queue: Q::Lent, front: FrontLength) -> Result<Self::Room, NoBuffer> {
        self.transmit(|port| port.lend(queue, front))
    }

    fn lay<I: InterfaceRole, E>(
        &mut self,
        room: Self::Room,
        write: impl FnOnce(Q::Lent, Front<'_>) -> Result<Laying<R, BYTES>, E>,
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

    fn disown(&mut self, queue: Q::Lent) {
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
    ) -> Published {
        self.transmit(|port| port.publish(queue, publication))
    }

    fn prepare<'c>(
        &mut self,
        queue: Q,
        publication: &mut impl Publish<'c, R, C::Caps>,
    ) -> Prepared {
        self.transmit(|port| port.prepare(queue, publication))
    }

    fn ready(&self, contender: TxContender) -> Option<Q> {
        self.tx
            .book
            .ready(contender, |hardware| self.tx.air.ready(hardware))
    }

    fn unprepare(&mut self, contender: TxContender) {
        self.transmit(|port| port.unprepare(contender));
    }

    fn settle<E: Settlement<R>>(
        &mut self,
        next: impl FnOnce(Behind<'_, Q, R, SentOf<Self>>) -> Option<Start<C::Caps>>,
        ended: impl FnOnce(Q, SentOf<Self>) -> E,
    ) -> Option<E> {
        self.transmit(|port| port.settle(next, ended))
    }

    fn held(&self) -> impl Deref<Target = Q::Set> {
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

    fn rewrite(&mut self, queue: Q, write: impl FnMut(&mut R, &mut [u8])) {
        self.transmit(|port| port.rewrite(queue, write));
    }

    fn rewrite_head(&mut self, queue: Q, write: impl FnOnce(&mut R, &mut [u8])) {
        self.transmit(|port| port.rewrite_head(queue, write));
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
    /// The facts. What rises pends the task's line, but for a loan that comes home: that wakes who waits for
    /// it, by `cx`.
    fn poll_facts(&mut self, cx: &mut Context<'_>, _: Instant) -> Facts {
        let tx = self.transmit(|port| port.device.has_ended());
        // Before the ring is walked: a unit that lands behind the walk leaves its word for the next
        // look. Taken behind it, the word would go with a walk that had not seen the unit.
        let seen = self.parts.seen.take();
        let (rx, ring) = match self.parts.radio.runs() {
            Some(Runs { served, .. }) => {
                if seen.contains(MacInterruptSeen::Received) {
                    self.parts.rx.came(served);
                }
                (
                    self.parts.rx.has_work(Some(served), cx),
                    self.parts.rx.anomaly(served),
                )
            }
            // A start owes a walk, whatever was said before it.
            None => (self.parts.rx.has_work(None, cx), None),
        };
        let parts = &mut *self.parts;
        let handler = (seen, &mut parts.seen);
        let (needs_stop, is) = parts.needs.look(ring, handler, &mut parts.session);
        if let (Some(runs), LineIs::ToOpen) = (self.parts.radio.run(), is) {
            runs.line.again();
        }
        Facts { tx, rx, needs_stop }
    }

    /// The next look at the ready edge of a MAC that starts, which the start's own poll moves, or the
    /// nearest bound of a chain that has no end yet.
    fn deadline(&self) -> Option<Instant> {
        let start = self.parts.radio.deadline();
        start.into_iter().chain(self.tx.air.deadline()).min()
    }
}

#[cfg(test)]
pub(crate) mod tests;
