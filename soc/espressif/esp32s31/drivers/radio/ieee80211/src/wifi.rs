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
//! What a run has beside them is the one state of the port: the MAC's run, its bank unmasked, the
//! ring served. Whoever starts the radio builds it and gives it whole ([`Port::start`]), and has
//! its parts back at the halt ([`Port::halt`]); the MAC's reset, which the port is shown
//! ([`Port::at_reset`]), ends what the run left in the port. The contract's
//! [`RadioPort`](oer_protocols_ieee80211_contracts_lower_mac::RadioPort) is not implemented: its
//! starts and stops are begun and polled, and these three are what they come to.
//!
//! Of a stopped radio every call is answered too: buffers are lent and laid, chains that the reset
//! ended are settled, and a write into the MAC is none, since its reset left it with no key, no
//! rule and no agreement, as a run begins.
//!
//! **Its wakes are pends of its task's line**: the MAC's handler, the ring's server, a loan that
//! comes home and the session each pend it, and a level's task looks at its facts at every entry.
//! So a poll registers no waker.

use core::future::Future;
use core::mem::MaybeUninit;
use core::num::NonZeroU8;
use core::task::{Context, Poll};

use oer_ip_espressif_wifi_mac_block::{MacAckSnr, TxPowerTable};
use oer_portable_memory_dma::arena::{Arena, Brand, HandleSet, Held, Home, Loan};
use oer_portable_memory_placement::Occupied;
use oer_portable_time_contracts_clock::Clock;
use oer_portable_time_contracts_settle::SettleCounter;
use oer_portable_time_values::Instant;
use oer_portable_values_bounded::{Index, Length};
use oer_protocols_ieee802_wire::IndividualAddress;
use oer_protocols_ieee80211_contracts_lower_mac::{
    AggregatePpdu, Agreement, AgreementSlot, ChainKey, ControlCommands, Facts, FrontLength,
    GatePort, GroupSlot, HardwareIs, Ieee80211Capabilities, InstalledGroup, InstalledPairwise,
    InterfaceProtection, InterfaceRole, Laying, LayingBlock, Layout, LinkCommands, LiveRunning,
    NoBuffer, NotLaid, PLACES, PairwiseSlot, PlaceSet, PortBase, PortRates, PortWake, Publish,
    Published, QueueNow, ReceiveOff, ReceivePort, Receiving, Rest, RingUnits, Running,
    RxCryptoStatus, RxHead, RxHeader, RxMeta, SentOf, Settlement, Signal, SinglePpdu, Staged,
    StagedPlaces, Starting, StopFrom, Stopped, Stopping, SupportedBlockAck, Taken, TsfRunning,
    TsfStopped, TxContender, TxPort, TxQueuePlace, TxTypes, UnitsHome, ValueCommand, Waiting,
    data::Sealed,
};
use oer_protocols_ieee80211_contracts_security::Ccmp128Key;
use oer_protocols_ieee80211_wire::{ccmp::GroupKeyId, channel::Channel};
use oer_soc_espressif_esp32s31_hal::layouts::DmaWindow;
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::{
    client::{HaltedMac, ResetMac},
    dma::receive::WalkerEdge,
    dma::transmit::{TxInstallation, TxRoom},
    init::MacInterruptMask,
    mac::WifiMacHal,
    registers::MacPlacement,
};
use oer_soc_espressif_family_radio_ieee80211_transmit_book::{
    Block, Book, BuffersHome, Chain, Port as BookPort, Room,
};

use crate::{
    BankEnable, KeeperRing, MacSeen, Masked, PortEnds, Receive, Running as Served, he,
    life::{Needs, Rights},
    link::StopNeeded,
    run::MacRun,
    server::{Ended, RingServer},
    staged::{Asked, PlacesHome, Reception, Staging, Up},
    transmit::{NoDenial, TX_QUEUES, TxAir, TxDevice, TxLaid, TxMac, TxParts},
    writes::{self, LinkWrites},
};

/// The transmit side's parts, each where it was built. The book's hardware queues are
/// [`CONTENDER_QUEUES`](crate::transmit::CONTENDER_QUEUES)'.
pub struct TxSide<
    'p,
    'id,
    Caps,
    Q,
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
    pub installation: Occupied<'p, TxInstallation<B, PLACE, N, BYTES>>,
    /// What each queue carries.
    pub air: Occupied<'p, TxAir<'id, Caps, Chain<Q>>>,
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
    /// # static SET: HandleSet<Rx> = HandleSet::new();
    /// # impl Home for Port {
    /// #     type Brand = Rx;
    /// #     const SET: &'static HandleSet<Rx> = &SET;
    /// #     fn came() {}
    /// # }
    /// type Server = TaskServer<HalRing<Rx, 1024, 2, WifiRxDmaRegisters>, 192>;
    /// // Eight buffers: two in the ring, two staging places, one more, and three rooms of the
    /// // transmit side; and one long place.
    /// pub fn side(
    ///     arena: Arena<Rx, 1024>,
    ///     staging: &'static mut Staging<Port, 192, 2>,
    ///     receive: Receive<Server, 192, 4, 1>,
    /// ) -> RxSide<'static, Port, Server, 1024, 192, 4, 1, 2> {
    ///     RxSide::new::<3>(arena, staging, receive)
    /// }
    /// # let _made: fn(
    /// #     Arena<Rx, 1024>,
    /// #     &'static mut Staging<Port, 192, 2>,
    /// #     Receive<Server, 192, 4, 1>,
    /// # ) -> RxSide<'static, Port, Server, 1024, 192, 4, 1, 2> = side;
    /// ```
    ///
    /// Another geometry does not build:
    ///
    /// ```compile_fail,E0080
    /// # use oer_portable_memory_dma::arena::{Arena, HandleSet, Home};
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
    /// # static SET: HandleSet<Rx> = HandleSet::new();
    /// # impl Home for Port {
    /// #     type Brand = Rx;
    /// #     const SET: &'static HandleSet<Rx> = &SET;
    /// #     fn came() {}
    /// # }
    /// type Server = TaskServer<HalRing<Rx, 1024, 2, WifiRxDmaRegisters>, 192>;
    /// // A cell too few in the queue down.
    /// pub fn side(
    ///     arena: Arena<Rx, 1024>,
    ///     staging: &'static mut Staging<Port, 192, 2>,
    ///     receive: Receive<Server, 192, 3, 1>,
    /// ) -> RxSide<'static, Port, Server, 1024, 192, 3, 1, 2> {
    ///     RxSide::new::<3>(arena, staging, receive)
    /// }
    /// # let _made: fn(
    /// #     Arena<Rx, 1024>,
    /// #     &'static mut Staging<Port, 192, 2>,
    /// #     Receive<Server, 192, 3, 1>,
    /// # ) -> RxSide<'static, Port, Server, 1024, 192, 3, 1, 2> = side;
    /// ```
    pub const fn new<const ROOMS: usize>(
        arena: Arena<H::Brand, BYTES>,
        staging: &'p mut Staging<H, L, STAGING>,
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
            staging,
            receive,
        }
    }

    /// [`ReceiveSide::service`], the units down staged by `stage`.
    fn service_by<E: BankEnable>(
        &mut self,
        served: Option<&mut Served<'_, E, V::Serving>>,
        hart: &V::Hart,
        stage: impl FnOnce(
            &Arena<H::Brand, BYTES>,
            &mut Staging<H, L, STAGING>,
            &PortEnds<HandleSet<H::Brand>, L, DOWN, LONG>,
        ) -> (StagedPlaces, Up),
    ) -> (StagedPlaces, Emptied) {
        let Self {
            arena,
            staging,
            receive,
        } = self;
        let mut served = served;
        if let Some(served) = served.as_deref_mut() {
            receive.serve(served);
        }
        let (staged, up) = stage(arena, staging, &receive.ends);
        if let (Some(served), Up::Something) = (served, up) {
            // A server in the port's own task answers that it left units for want of what went up
            // now: the port's next look at its facts serves them.
            let _: Rest = receive.went_up(served, hart);
        }
        let emptied = match receive.ends.down.is_empty() {
            true => Emptied::Yes,
            false => Emptied::No,
        };
        (staged, emptied)
    }
}

/// What a port asks of its receive side, whatever serves its ring: [`RxSide`]'s operations under
/// names that say no geometry.
pub trait ReceiveSide {
    /// The ring served.
    type Ring: KeeperRing<Edge = WalkerEdge>;
    /// The proof that the port runs where the server's operations may.
    type Hart;
    /// The server at rest.
    type Resting;
    /// The server at work.
    type Serving;
    /// The owner of a taken unit's buffer: it borrows nothing.
    type Held: 'static;
    /// A unit lent to the network.
    type Lent;
    /// The staging places.
    const STAGING: usize;
    /// The most units that may have landed and that no round staged.
    const UNITS: RingUnits;

    /// [`Receive::start`].
    fn start<'e, E: BankEnable<Mask = MacInterruptMask>>(
        &mut self,
        at: Self::Resting,
        ring: (Self::Ring, <Self::Ring as KeeperRing>::Enabled),
        bank: (Masked<'e, E>, &mut MacSeen),
        mask: MacInterruptMask,
        hart: &Self::Hart,
    ) -> Served<'e, E, Self::Serving>;
    /// [`Receive::stop`].
    fn stop<'e, E: BankEnable>(
        &mut self,
        served: Served<'e, E, Self::Serving>,
        hart: &Self::Hart,
    ) -> impl Future<Output = crate::Stopped<'e, E, Self::Resting, Self::Ring>>;
    /// [`Staging::stop`].
    fn at_reset(&mut self);
    /// [`Receive::needs_stop`].
    fn needs_stop<E: BankEnable>(&mut self, served: &mut Served<'_, E, Self::Serving>) -> Signal;
    /// Whether a round has work: a loan came home, or a place is free for a unit that is down. The
    /// ring of a port that serves it itself is served for the answer; `None`: no ring is served.
    fn has_work<E: BankEnable>(
        &mut self,
        served: Option<&mut Served<'_, E, Self::Serving>>,
    ) -> Signal;
    /// [`Staging::home`], what came home taken first.
    fn home(&mut self) -> Result<PlacesHome<'_>, usize>;
    /// [`Staging::open`].
    fn open(&mut self) -> usize;
    /// The ring served, and what is down staged ([`Staging::stage`]); whether the queue down is
    /// empty behind it.
    fn service<E: BankEnable>(
        &mut self,
        served: Option<&mut Served<'_, E, Self::Serving>>,
        reception: &impl Reception,
        hart: &Self::Hart,
    ) -> (StagedPlaces, Emptied);
    /// [`Staging::take`].
    fn take(&mut self, place: Index<PLACES>) -> Option<Taken<Self::Held>>;
    /// [`Staging::unit`].
    fn unit(&self, place: Index<PLACES>) -> &Staged<RxMeta>;
    /// [`Arena::held_bytes`].
    fn held<'s>(&'s self, held: &'s Self::Held) -> &'s [u8];
    /// [`Arena::held_bytes_mut`].
    fn held_mut<'s>(&'s mut self, held: &'s mut Self::Held) -> &'s mut [u8];
    /// [`Staging::joined`].
    fn joined(&self, place: Index<PLACES>) -> &[u8];
    /// [`Staging::joined_mut`].
    fn joined_mut(&mut self, place: Index<PLACES>) -> &mut [u8];
    /// [`Staging::lend`].
    fn lend(&mut self, place: Index<PLACES>, held: Self::Held) -> Self::Lent;
    /// [`Staging::close`], and whoever serves the ring told of what went up.
    fn close<E: BankEnable>(
        &mut self,
        served: Option<&Served<'_, E, Self::Serving>>,
        back: PlaceSet,
        hart: &Self::Hart,
    ) -> Rest;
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
    V: RingServer<L, DOWN, LONG, Ring: KeeperRing<Spares = HandleSet<H::Brand>, Edge = WalkerEdge>>,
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

    fn start<'e, E: BankEnable<Mask = MacInterruptMask>>(
        &mut self,
        at: V::Resting,
        (ring, walker): (V::Ring, <V::Ring as KeeperRing>::Enabled),
        bank: (Masked<'e, E>, &mut MacSeen),
        mask: MacInterruptMask,
        hart: &V::Hart,
    ) -> Served<'e, E, V::Serving> {
        self.receive.start(at, ring, walker, bank, mask, hart)
    }

    async fn stop<'e, E: BankEnable>(
        &mut self,
        served: Served<'e, E, V::Serving>,
        hart: &V::Hart,
    ) -> crate::Stopped<'e, E, V::Resting, V::Ring> {
        self.receive.stop(served, hart).await
    }

    fn at_reset(&mut self) {
        self.staging.stop(&self.receive.ends);
    }

    fn needs_stop<E: BankEnable>(&mut self, served: &mut Served<'_, E, V::Serving>) -> Signal {
        self.receive.needs_stop(served)
    }

    fn has_work<E: BankEnable>(
        &mut self,
        served: Option<&mut Served<'_, E, V::Serving>>,
    ) -> Signal {
        if self.staging.came_home().is_raised() {
            return Signal::Raised;
        }
        if !self.staging.has_room().is_raised() {
            return Signal::Quiet;
        }
        if let Some(served) = served {
            self.receive.serve(served);
        }
        match self.receive.ends.down.is_empty() {
            true => Signal::Quiet,
            false => Signal::Raised,
        }
    }

    fn home(&mut self) -> Result<PlacesHome<'_>, usize> {
        self.staging.open(self.receive.ends.spares);
        self.staging.home()
    }

    fn open(&mut self) -> usize {
        self.staging.open(self.receive.ends.spares)
    }

    fn service<E: BankEnable>(
        &mut self,
        served: Option<&mut Served<'_, E, V::Serving>>,
        reception: &impl Reception,
        hart: &V::Hart,
    ) -> (StagedPlaces, Emptied) {
        self.service_by(served, hart, |arena, staging, ends| {
            staging.stage(arena, ends, reception)
        })
    }

    fn take(&mut self, place: Index<PLACES>) -> Option<Taken<Held<H>>> {
        self.staging.take(&self.arena, place)
    }

    fn unit(&self, place: Index<PLACES>) -> &Staged<RxMeta> {
        self.staging.unit(place)
    }

    fn held<'s>(&'s self, held: &'s Held<H>) -> &'s [u8] {
        self.arena.held_bytes(held)
    }

    fn held_mut<'s>(&'s mut self, held: &'s mut Held<H>) -> &'s mut [u8] {
        self.arena.held_bytes_mut(held)
    }

    fn joined(&self, place: Index<PLACES>) -> &[u8] {
        self.staging.joined(place)
    }

    fn joined_mut(&mut self, place: Index<PLACES>) -> &mut [u8] {
        self.staging.joined_mut(place)
    }

    fn lend(&mut self, place: Index<PLACES>, held: Held<H>) -> Loan<H, BYTES> {
        self.staging.lend(&self.arena, place, held)
    }

    fn close<E: BankEnable>(
        &mut self,
        served: Option<&Served<'_, E, V::Serving>>,
        back: PlaceSet,
        hart: &V::Hart,
    ) -> Rest {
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
    type Mac: MacPlacement;
    /// The MAC's own bank.
    type Bank: BankEnable<Mask = MacInterruptMask>;
    /// The power bank.
    type Power: BankEnable;
}

/// The MAC's bank and the ring's server at work, of the receive side `W`.
type ServedBy<'e, C, W> = Served<'e, <C as PortTypes>::Bank, <W as ReceiveSide>::Serving>;

/// The radio, as the port has it.
enum Radio<'e, C: PortTypes, W: ReceiveSide> {
    /// It is stopped: the MAC is at its reset, on its way there or away.
    Stopped,
    /// It runs.
    Runs {
        mac: MacRun<'e, C::Power, C::Mac>,
        served: ServedBy<'e, C, W>,
        powers: &'e TxPowerTable,
    },
}

/// What a run is started with: everything that whoever starts the radio made of the MAC.
pub struct Begun<'e, C: PortTypes, W: ReceiveSide> {
    /// The MAC's run, its receive released.
    pub mac: MacRun<'e, C::Power, C::Mac>,
    /// The published ring, and its walker enabled.
    pub ring: (W::Ring, <W::Ring as KeeperRing>::Enabled),
    /// The ring's server at rest.
    pub at: W::Resting,
    /// The MAC's bank, masked, and what is published of it.
    pub bank: (Masked<'e, C::Bank>, MacInterruptMask),
    /// The powers of the PHY's calibration.
    pub powers: &'e TxPowerTable,
    /// The channel tuned.
    pub channel: Channel,
}

/// What a halted run gives back.
pub struct Halted<'e, C: PortTypes, W: ReceiveSide> {
    /// The MAC, for its block's reset.
    pub mac: HaltedMac<C::Mac>,
    /// The power bank, masked.
    pub power: Masked<'e, C::Power>,
    /// The MAC's bank, masked.
    pub bank: Masked<'e, C::Bank>,
    /// The ring's server at rest, the ring and what was served; the walker's edge is spent.
    pub at: W::Resting,
    /// The ring, for its release over the MAC at its reset.
    pub ring: W::Ring,
    /// What was served.
    pub record: crate::KeeperRecord,
    /// How the service ended.
    pub outcome: crate::KeeperOutcome<<W::Ring as KeeperRing>::Control>,
}

/// The port of one installation `'id`, over the transmit side `T` ([`TxSide`]) and the receive
/// side `W` ([`RxSide`]).
pub struct Port<'e, 'id, C: PortTypes, T, W: ReceiveSide> {
    rights: Rights<'id>,
    tx: T,
    rx: W,
    writes: LinkWrites,
    needs: Needs,
    seen: MacSeen,
    session: StopNeeded,
    counter: C::Counter,
    clock: C::Clock,
    hart: W::Hart,
    /// The channel of the run, or the last one's.
    channel: Channel,
    /// The instant at which the round that is open began.
    round: Instant,
    radio: Radio<'e, C, W>,
}

impl<'e, 'id, C: PortTypes, T, W: ReceiveSide> Port<'e, 'id, C, T, W> {
    /// The port of a stopped radio, built in `place`, where it stays for its installation's life:
    /// over the installation's `rights` and its parts, what the MAC's handler latches, the
    /// session's indication, the settles' counter, the clock and the proof of the hart that it runs
    /// on.
    /// `channel` is what it answers before its first start.
    pub fn build<'p>(
        place: &'p mut MaybeUninit<Self>,
        rights: Rights<'id>,
        (tx, rx): (T, W),
        (seen, session): (MacSeen, StopNeeded),
        (counter, clock, hart): (C::Counter, C::Clock, W::Hart),
        channel: Channel,
    ) -> Occupied<'p, Self> {
        crate::transmit::entries::serves::<C::Layout>();
        let port = Self {
            rights,
            tx,
            rx,
            writes: LinkWrites::new(),
            needs: Needs::new(),
            seen,
            session,
            counter,
            clock,
            hart,
            channel,
            round: Instant::EPOCH,
            radio: Radio::Stopped,
        };
        Occupied::fill(place, port)
    }

    /// A start begins, before the session is asked for the MAC: what an ended run indicated is let
    /// go.
    pub fn begin(&mut self, stopped: Stopped<'id>) -> Starting<'id> {
        self.needs.begin(&mut self.seen, &mut self.session);
        self.rights.start(stopped)
    }

    /// The radio runs, as `begun`: the ring is served and the MAC's bank published. Refuses
    /// nothing.
    pub fn start(
        &mut self,
        starting: Starting<'id>,
        begun: Begun<'e, C, W>,
    ) -> (Running<'id>, LiveRunning<'id>) {
        let Begun {
            mac,
            ring,
            at,
            bank: (bank, mask),
            powers,
            channel,
        } = begun;
        self.writes = LinkWrites::new();
        self.channel = channel;
        let served = self
            .rx
            .start(at, ring, (bank, &mut self.seen), mask, &self.hart);
        self.radio = Radio::Runs {
            mac,
            served,
            powers,
        };
        self.rights.started(starting)
    }

    /// A stop begins: what asked for it has its answer.
    pub fn stop(&mut self, from: StopFrom<'id>) -> Stopping<'id> {
        self.needs.answered();
        self.rights.stop(from)
    }

    /// Halt the radio: the MAC's bank masked first, the ring's service ended and what it sent down
    /// brought home, then the MAC halted. The chains on the air end with the block's reset
    /// ([`Self::at_reset`]). `None`: no run was started.
    pub async fn halt(&mut self) -> Option<Halted<'e, C, W>> {
        let Radio::Runs { mac, served, .. } = core::mem::replace(&mut self.radio, Radio::Stopped)
        else {
            return None;
        };
        let crate::Stopped {
            bank,
            ended:
                Ended {
                    at,
                    ring,
                    edge,
                    record,
                    outcome,
                },
        } = self.rx.stop(served, &self.hart).await;
        let (mac, power) = mac.halt(&bank, edge, &self.counter);
        Some(Halted {
            mac,
            power,
            bank,
            at,
            ring,
            record,
            outcome,
        })
    }

    /// The MAC's block was reset, which ended every chain and took every key, rule and agreement:
    /// the radio is stopped. What was staged and not read goes back, and the places of dropped
    /// units are free.
    pub fn at_reset(&mut self, stopping: Stopping<'id>, mac: &ResetMac<C::Mac>) -> Stopped<'id>
    where
        T: TransmitSide,
    {
        self.tx.ended_by_reset(mac);
        self.rx.at_reset();
        self.writes = LinkWrites::new();
        self.rights.stopped(stopping, mac)
    }

    /// Whether every unit and every transmit buffer is home. Asked of a stopped radio, behind the
    /// last round: what it takes home it tells to none.
    pub fn units_home(&mut self) -> Option<UnitsHome<'id>>
    where
        T: TransmitSide,
    {
        let places = self.rx.home().ok()?;
        let buffers = self.tx.home().ok()?;
        Some(self.rights.units_home(buffers, places))
    }

    /// The running MAC, for a write of a link or an interface, with what the port keeps of them.
    /// `None`: the radio is stopped, and the MAC holds nothing to write or to take back.
    fn writes(&mut self) -> Option<(&mut LinkWrites, WifiMacHal<'_, C::Mac>)> {
        match &mut self.radio {
            Radio::Runs { mac, .. } => Some((&mut self.writes, mac.access().wifi_mac_hal())),
            Radio::Stopped => None,
        }
    }
}

/// What the end of a run asks of a transmit side.
pub trait TransmitSide {
    /// [`TxAir::ended_by_reset`].
    fn ended_by_reset<M: MacPlacement>(&mut self, mac: &ResetMac<M>);
    /// [`Book::home`].
    fn home(&self) -> Result<BuffersHome<'_>, usize>;
    /// [`TxAir::nothing_out`], as the closing of the gate asks it.
    fn nothing_out(&self) -> Poll<()>;
}

impl<
    Caps,
    Q,
    R,
    B: Brand<Window = DmaWindow>,
    const PLACE: usize,
    const N: usize,
    const BYTES: usize,
    const QUEUES: usize,
> TransmitSide for TxSide<'_, '_, Caps, Q, R, B, PLACE, N, BYTES, QUEUES>
where
    Q: TxQueuePlace<QUEUES>,
    R: Copy + Default,
{
    fn ended_by_reset<M: MacPlacement>(&mut self, mac: &ResetMac<M>) {
        self.air.ended_by_reset(mac);
    }

    fn home(&self) -> Result<BuffersHome<'_>, usize> {
        self.book.home().map_err(Length::get)
    }

    fn nothing_out(&self) -> Poll<()> {
        match self.air.nothing_out() {
            Ok(_) => Poll::Ready(()),
            Err(_) => Poll::Pending,
        }
    }
}

/// What the port says of its installation to its staging places.
struct Heard<'p> {
    writes: &'p LinkWrites,
    channel: Channel,
}

impl Reception for Heard<'_> {
    fn asks(&self, head: &RxHead) -> Asked {
        self.writes.asks(head)
    }
    fn verified(&self, header: &RxHeader) -> RxCryptoStatus {
        self.writes.verified(header)
    }
    fn channel(&self) -> Channel {
        self.channel
    }
}

impl<'id, C: PortTypes, T, W: ReceiveSide> PortBase<'id> for Port<'_, 'id, C, T, W> {
    type Caps = C::Caps;
    type Layout = C::Layout;
}

impl<'id, C: PortTypes, T, W: ReceiveSide> PortRates<'id> for Port<'_, 'id, C, T, W> {
    fn channel(&self) -> Channel {
        self.channel
    }
}

/// The gate's state is its place's: the port has nothing to write for it, and what is on the air is
/// its queues' to say.
impl<'id, C: PortTypes, T: TransmitSide, W: ReceiveSide> GatePort<'id> for Port<'_, 'id, C, T, W> {
    fn gate_opened(&mut self, _: Sealed) {}

    fn begin_close(&mut self, _: Sealed, _: Instant) {}

    fn poll_close(&mut self, _: Sealed, _: Instant) -> Poll<()> {
        self.tx.nothing_out()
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
        if let Some((writes, mut mac)) = self.writes() {
            let at = ChainKey::Pairwise(slot.at());
            writes.install_pairwise(&mut mac, (I::ROLE, at), peer, key);
        }
    }

    fn remove_pairwise<I: InterfaceRole>(&mut self, _: Sealed, key: &InstalledPairwise<'id, I>) {
        if let Some((writes, mut mac)) = self.writes() {
            writes.remove_key(&mut mac, I::ROLE, ChainKey::Pairwise(key.at()));
        }
    }

    fn install_group<I: InterfaceRole>(
        &mut self,
        _: Sealed,
        slot: &GroupSlot<'id, I>,
        key_id: GroupKeyId,
        key: &Ccmp128Key,
    ) {
        if let Some((writes, mut mac)) = self.writes() {
            let at = ChainKey::Group(slot.at());
            writes.install_group(&mut mac, (I::ROLE, at), key_id, key);
        }
    }

    fn remove_group<I: InterfaceRole>(&mut self, _: Sealed, installed: &InstalledGroup<'id, I>) {
        if let Some((writes, mut mac)) = self.writes() {
            writes.remove_key(&mut mac, I::ROLE, ChainKey::Group(installed.at()));
        }
    }

    fn add_agreement<I: InterfaceRole>(
        &mut self,
        _: Sealed,
        slot: &AgreementSlot<'id, I>,
        agreement: &SupportedBlockAck<C::Caps>,
    ) {
        if let Some((_, mut mac)) = self.writes() {
            writes::add_agreement(&mut mac, I::ROLE, slot.at(), agreement);
        }
    }

    fn end_agreement<I: InterfaceRole>(&mut self, _: Sealed, agreement: &Agreement<'id, I>) {
        if let Some((_, mut mac)) = self.writes() {
            writes::end_agreement(&mut mac, I::ROLE, agreement.at());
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
        if let Some((writes, mut mac)) = self.writes() {
            let receives = (I::receives(rule), protection);
            writes.set_receive(&mut mac, I::ROLE, address, receives);
        }
    }

    fn change_receive<I: InterfaceRole>(
        &mut self,
        _: Sealed,
        _: &Receiving<'id, I>,
        rule: &I::Receive<C::Caps>,
        protection: InterfaceProtection,
    ) {
        if let Some((writes, mut mac)) = self.writes() {
            writes.change_receive(&mut mac, I::ROLE, (I::receives(rule), protection));
        }
    }

    fn end_receive<I: InterfaceRole>(&mut self, _: Sealed, _: &Receiving<'id, I>) {
        if let Some((writes, mut mac)) = self.writes() {
            writes.end_receive(&mut mac, I::ROLE);
        }
    }

    /// The MAC writes this TSF into the Timestamp of the interface's Beacons and Probe Responses, and
    /// it goes at the rate of the system timer. SOURCE(esp32s31): HW_AP_BEACON_TIMESTAMP_RUN4_20261110,
    /// HW_SOFTAP_TSF_AND_SYSTIMER_ONE_RATE_20261224.
    ///
    /// Of a stopped radio nothing is written, and its stop takes the TSF's place back.
    fn start_tsf(&mut self, _: Sealed, _: &TsfStopped<'id>) -> Instant {
        if let Some((_, mut mac)) = self.writes() {
            mac.reset_and_start_access_point_tsf();
        }
        self.clock.now()
    }

    fn stop_tsf(&mut self, _: Sealed, _: &TsfRunning<'id>) {
        if let Some((_, mut mac)) = self.writes() {
            mac.stop_access_point_tsf();
        }
    }

    fn set_values(&mut self, values: ValueCommand) {
        if let Some((_, mut mac)) = self.writes() {
            match values {
                ValueCommand::SetHe(state) => he::set(&mut mac, state),
            }
        }
    }
}

impl<'e, 'id, C: PortTypes, T, W: ReceiveSide> ReceivePort<'id> for Port<'e, 'id, C, T, W> {
    type Meta = RxMeta;
    type Held = W::Held;
    type Lent = W::Lent;
    const STAGING: usize = W::STAGING;
    const RING: RingUnits = W::UNITS;

    fn round_open(&mut self, _: &Sealed, now: Instant) -> usize {
        self.round = now;
        self.writes.round_opened(now);
        self.rx.open()
    }

    fn round_service(&mut self, _: &Sealed) -> StagedPlaces {
        let served = match &mut self.radio {
            Radio::Runs { served, .. } => Some(served),
            Radio::Stopped => None,
        };
        let heard = Heard {
            writes: &self.writes,
            channel: self.channel,
        };
        let (staged, emptied) = self.rx.service(served, &heard, &self.hart);
        if emptied == Emptied::Yes {
            self.writes.round_emptied(self.round);
        }
        staged
    }

    fn round_take(&mut self, _: &Sealed, place: Index<PLACES>) -> Option<Taken<W::Held>> {
        self.rx.take(place)
    }

    fn round_unit(&self, _: &Sealed, place: Index<PLACES>) -> &Staged<RxMeta> {
        self.rx.unit(place)
    }

    fn round_held<'s>(&'s self, _: &Sealed, held: &'s W::Held) -> &'s [u8] {
        self.rx.held(held)
    }

    fn round_held_mut<'s>(&'s mut self, _: &Sealed, held: &'s mut W::Held) -> &'s mut [u8] {
        self.rx.held_mut(held)
    }

    fn round_joined(&self, _: &Sealed, place: Index<PLACES>) -> &[u8] {
        self.rx.joined(place)
    }

    fn round_joined_mut(&mut self, _: &Sealed, place: Index<PLACES>) -> &mut [u8] {
        self.rx.joined_mut(place)
    }

    fn round_lend(&mut self, _: &Sealed, place: Index<PLACES>, held: W::Held) -> W::Lent {
        self.rx.lend(place, held)
    }

    fn round_close(&mut self, _: &Sealed, back: PlaceSet) -> Rest {
        let served = match &self.radio {
            Radio::Runs { served, .. } => Some(served),
            Radio::Stopped => None,
        };
        self.rx.close(served, back, &self.hart)
    }
}

/// The transmit side's book with the device over it, lent for one call.
type Lent<
    'a,
    'm,
    'id,
    C,
    Q,
    R,
    B,
    const PLACE: usize,
    const N: usize,
    const BYTES: usize,
    const QUEUES: usize,
> = BookPort<'a, Q, R, Device<'a, 'm, 'id, C, Q, B, PLACE, N, BYTES>, N, TX_QUEUES, QUEUES>;

/// The device of the port over `C`.
type Device<'a, 'm, 'id, C, Q, B, const PLACE: usize, const N: usize, const BYTES: usize> =
    TxDevice<
        'a,
        'm,
        'id,
        <C as PortTypes>::Mac,
        <C as PortTypes>::Caps,
        <C as PortTypes>::Counter,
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
    R: Copy + Default,
    B: Brand<Window = DmaWindow>,
    const PLACE: usize,
    const N: usize,
    const BYTES: usize,
    const QUEUES: usize,
> Port<'_, 'id, C, TxSide<'_, 'id, C::Caps, Q, R, B, PLACE, N, BYTES, QUEUES>, W>
{
    /// `call` with the book and the device: over the MAC's queues while the radio runs, with none
    /// while it is stopped.
    fn transmit<A>(
        &mut self,
        call: impl FnOnce(&mut Lent<'_, '_, 'id, C, Q, R, B, PLACE, N, BYTES, QUEUES>) -> A,
    ) -> A {
        let Self {
            tx:
                TxSide {
                    book,
                    installation,
                    air,
                },
            needs,
            counter,
            radio,
            ..
        } = self;
        let mut queues;
        let mac = match radio {
            Radio::Runs { mac, powers, .. } => {
                queues = mac.open().transmit();
                TxMac::Runs(&mut queues, powers)
            }
            Radio::Stopped => TxMac::Stopped,
        };
        call(&mut BookPort {
            book,
            device: &mut TxDevice {
                mac,
                parts: TxParts {
                    installation,
                    air,
                    counter,
                    indication: needs,
                },
            },
        })
    }
}

impl<
    'id,
    C: PortTypes,
    W,
    Q,
    R,
    B: Brand<Window = DmaWindow>,
    const PLACE: usize,
    const N: usize,
    const BYTES: usize,
    const QUEUES: usize,
> TxTypes for Port<'_, 'id, C, TxSide<'_, 'id, C::Caps, Q, R, B, PLACE, N, BYTES, QUEUES>, W>
where
    W: ReceiveSide,
{
    type Room = Room<TxRoom<B, PLACE, BYTES>, N>;
    type Block = Block<TxRoom<B, PLACE, BYTES>, N>;
    type Ack = MacAckSnr;
    type BlockAck = MacAckSnr;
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
> TxPort<Q, R, SinglePpdu<'id, C::Caps>, AggregatePpdu<'id, C::Caps>, BYTES, N>
    for Port<'_, 'id, C, TxSide<'_, 'id, C::Caps, Q, R, B, PLACE, N, BYTES, QUEUES>, W>
where
    C: PortTypes,
    W: ReceiveSide,
    Q: TxQueuePlace<QUEUES>,
    R: Copy + Default,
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

    fn publish<K: Ieee80211Capabilities>(
        &mut self,
        queue: Q,
        publication: &mut impl Publish<R, SinglePpdu<'id, C::Caps>, AggregatePpdu<'id, C::Caps>, K>,
    ) -> Published<R> {
        self.transmit(|port| port.publish(queue, publication))
    }

    fn settle<E: Settlement<R>>(
        &mut self,
        ended: impl FnOnce(Q, SentOf<Self, SinglePpdu<'id, C::Caps>, AggregatePpdu<'id, C::Caps>>) -> E,
    ) -> Option<E> {
        self.transmit(|port| port.settle(ended))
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
> PortWake<'id> for Port<'_, 'id, C, TxSide<'_, 'id, C::Caps, Q, R, B, PLACE, N, BYTES, QUEUES>, W>
where
    C: PortTypes,
    W: ReceiveSide,
    Q: TxQueuePlace<QUEUES>,
    R: Copy + Default,
{
    /// The facts. What rises pends the task's line, so nothing of `cx` is registered.
    fn poll_facts(&mut self, _: &mut Context<'_>, _: Instant) -> Facts {
        let tx = self.transmit(|port| port.device.has_ended());
        let served = match &mut self.radio {
            Radio::Runs { served, .. } => Some(served),
            Radio::Stopped => None,
        };
        let (rx, ring) = match served {
            Some(served) => (self.rx.has_work(Some(served)), self.rx.needs_stop(served)),
            None => (self.rx.has_work::<C::Bank>(None), Signal::Quiet),
        };
        let needs_stop = self.needs.look(ring, &mut self.seen, &mut self.session);
        Facts { tx, rx, needs_stop }
    }

    /// Nothing that the port waits for comes by the clock.
    fn deadline(&self) -> Option<Instant> {
        None
    }
}

#[cfg(test)]
mod tests;
