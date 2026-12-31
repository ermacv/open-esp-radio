//! The radio of a role, written once: the memory of its port, the way to its network, and the task of the data's level.
//!
//! How many peers there are, how many buffers and what the port keeps of them are the role's numbers, and an array's length
//! is no constant of a type parameter's. So the types and the operations over them are a macro's, and each role has them
//! in its own module by one call.

/// The radio of a role: of what its port keeps ([`Layout`](oer_protocols_ieee80211_contracts_lower_mac::Layout)), its
/// peers, the buffers of the engine's own frames, the places and the names of the blocks that its controller has for good,
/// its engine, the radio's ends of its lanes, whose network the bridge has, which of the chip's addresses it is, and
/// the receive agreements that a peer may have.
///
/// The module that calls it has the brands `OfRadio` and `OfUnits` of the lanes, and the engine's type over them.
macro_rules! radio_of_a_role {
    (
        layout: $Layout:ty,
        peers: $peers:expr,
        engine_s_own: $own:expr,
        blocks: [$($at:literal => $block:ident),+],
        engine: $Engine:ident,
        lanes: $RoleEnd:ty,
        network: $interface:expr,
        address: $address:ident,
        agreements: $agreements:expr,
    ) => {
        use core::convert::Infallible;
        use core::marker::PhantomData;
        use core::mem::MaybeUninit;
        use core::num::NonZeroU16;
        use core::task::{Context, Poll};
        use oer_ip_espressif_wifi_mac_block::RxUnitsPerInterrupt;
        use oer_ip_espressif_wifi_mac_block::receive::{
            RxDescriptors, RxRing, RxRingParts, RxTable,
        };
        use oer_ip_espressif_wifi_mac_block::transmit::{TxInstallation, TxRoom, TxTable};
        use oer_portable_crypto_contracts_engine::curve::{Completion, Question};
        use oer_portable_machine_mmio::ChipPlaces;
        use oer_portable_memory_dma::arena::{Arena, Brand, Fresh, HandleSet, Home};
        use oer_portable_memory_dma::placed::Placed;
        use oer_portable_memory_hand_over::exchange::{Answering, Asking, Exchange};
        use oer_portable_memory_hand_over::{AtomicWaker, Circulation, Grant};
        use oer_portable_memory_placement::{
            Ground, Next, Occupied, UncachedRef, pinned, zeroed::zeroed,
        };
        use oer_portable_time_contracts_clock::Timer;
        use oer_portable_time_values::Duration;
        use oer_portable_values_bounded::Index;
        use oer_protocols_bridges_ieee80211_ethernet::Marks;
        use oer_protocols_ieee802_wire::Eui48;
        use oer_protocols_ieee80211_contracts_lower_mac::{Install, PortPools, Signal};
        use oer_protocols_ieee80211_core_datapath::engine::{
            FragmentContext, InterfacePolicy, Peer,
        };
        use oer_protocols_ieee80211_core_datapath::heard::{Shares, UnitDesk};
        use oer_protocols_ieee80211_core_datapath::network::{
            Answer, First, Gives, GivesPlaces, GrantWay, Partial, Receives, Sends, Stands,
        };
        use oer_protocols_ieee80211_core_datapath::plane::BssData;
        use oer_protocols_ieee80211_core_datapath::queues::{QueueSet, TxList};
        use oer_protocols_ieee80211_core_datapath::record::Frame;
        use oer_protocols_ieee80211_core_installation::keeper::Keeper;
        use oer_protocols_ieee80211_core_installation::mover::Mover;
        use oer_protocols_ieee80211_core_security_rsn::sae::token::TokenAsker;
        use oer_protocols_ieee80211_core_upper_mac::fragmentation::LEAST_CONTEXTS;
        use oer_protocols_ieee80211_core_upper_mac::protection::RtsThreshold;
        use oer_protocols_ieee80211_runtime::data::{NetworkReady, NetworkWake};
        use oer_protocols_ieee80211_runtime::heard::{
            ControllerUnits, RadioUnits, UnitLane,
        };
        use oer_protocols_ieee80211_runtime::level::{self, Around, Reads, Up};
        use oer_protocols_ieee80211_runtime::radio;
        use oer_protocols_ieee80211_runtime::secret::{self, Asker};
        use oer_protocols_ieee80211_runtime::station_alone::chains::Counted;
        use oer_protocols_network_contracts_ethernet::{Bringer, FrameSource};
        use oer_protocols_radio_contracts_installation::branded;
        use oer_protocols_radio_regulatory::Mbm;
        use oer_soc_espressif_esp32s31_composition::start::SystemClock;
        use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::life::Rights;
        use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::link::{Link, PortLink};
        use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::received::{
            LONG_PLACE, UnitMeta,
        };
        use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::registers::WifiRxDmaRegisters;
        use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::staged::{
            LentUnit, Staging,
        };
        use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::transmit::{
            CONTENDER_QUEUES, TX_QUEUES, TxAir, TxLaid,
        };
        use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::wifi::{
            Cold, Port, PortParts, PortTypes, ReceiveSide, RxSide, TxSide, radio::RestParts,
        };
        use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::{
            MacSeen, OwnRing, ReceiveQueues, RingRest,
        };
        use oer_soc_espressif_esp32s31_drivers_radio_session::{PhyTargets, Release};
        use oer_soc_espressif_esp32s31_hal::layouts::DmaWindow;
        use oer_soc_espressif_esp32s31_hal::system::cycles::CycleCounter;
        use oer_soc_espressif_family_radio_ieee80211_policy::rate_control::EspressifRateControl;
        use oer_soc_espressif_family_radio_ieee80211_transmit_book::{
            Block, Book, BookPlace, Chain, Room,
        };

        use crate::draws::Draws;
        use crate::memory::{
            COPIES, Caps, DOWN, Fragments, HEARD, IN_CHAINS, LENDING, LENT, MPDU, MSDU, PortOn,
            RECEIVE, RECEIVED, STAGING, TOLD, Table, UNITS,
        };
        use crate::numbers::{Gathering, Gathers, LONG, RING, WINDOW};
        use crate::parts::{self, Identity, Sources};
        use crate::session::{CurveAnswer, Found, RfPolicy, Session};
        use oer_portable_memory_placement::{Rights as ProgramRights, Uncached as Lies};
        use oer_protocols_bridges_ieee80211_ethernet::{self as bridge, RadioEnd as _};
        use oer_protocols_ieee80211_core_datapath::network::Room as HasRoom;
        use oer_protocols_ieee80211_runtime::installation::MachineOf as InstallationOf;
        use oer_protocols_ieee80211_runtime::station_alone::chains::Hears as _;
        use oer_soc_espressif_esp32s31_composition::start::First as FirstRight;

        /// The peers of the engine.
        pub const PEERS: usize = $peers;
        /// The blocks that its controller has for good.
        const GIVEN: usize = [$($at),+].len();
        /// The transmit side's buffers: a chain on the air, one that is gathered meanwhile where it is, the frames of the
        /// engine's own, and those of the controller.
        pub const BUFFERS: usize = IN_CHAINS + $own + GIVEN;
        /// The octets of all of them.
        pub(crate) const PLACE: usize = Buffers::COUNT * Buffers::SIZE;
        const LANE: usize = LENT + PEERS + UNITS + COPIES + 1;
        type Layout = $Layout;

        oer_portable_memory_dma::arena! {
            /// The port's buffers, of both sides.
            pub Buffers: window DmaWindow, count RECEIVED + BUFFERS, size 1_664, floor 56,
                placed by oer_soc_espressif_esp32s31_hal::dma_static in block "wifi_buffers", for OfBuffers;
        }
        oer_soc_espressif_esp32s31_hal::dma_static! {
            static RX_TABLE: RxDescriptors<DmaWindow, RING> = zeroed in block "wifi_rx_table", for OfRxTable;
        }
        oer_soc_espressif_esp32s31_hal::dma_static! {
            static TX_TABLE: TxTable<DmaWindow, BUFFERS> = zeroed in block "wifi_tx_table", for OfTxTable;
        }
        type OfBuffers = FirstRight;
        type OfRxTable = Next<OfBuffers>;
        type OfTxTable = Next<OfRxTable>;
        /// The program's rights behind this package's own.
        pub type OfImage = Next<OfTxTable>;

        /// Where a received unit comes home.
        pub struct Lent;
        oer_soc_espressif_family_contracts_layout::uncached_static! {
            static HOME: HandleSet<Buffers> = HandleSet::new(), shared, in "wifi_home";
        }
        impl Home for Lent {
            type Brand = Buffers;
            const SET: UncachedRef<HandleSet<Buffers>> = HOME.shared();
        }

        /// The ring, where its order lies.
        pub type Ring = RxRing<Buffers, PLACE, RING, WifiRxDmaRegisters>;
        type Served = OwnRing<Buffers, PLACE, RING, ChipPlaces>;
        /// The port's own task serves the ring.
        pub(crate) type RxParts = RxSide<'static, Lent, Served, PLACE, LONG_PLACE, DOWN, LONG, STAGING>;
        pub(crate) type RingParts = RxRingParts<Buffers, PLACE, RING, WifiRxDmaRegisters>;
        pub(crate) type RingAtRest = RingRest<Buffers, PLACE, RING, ChipPlaces>;
        pub(crate) type ServerAtRest = <RxParts as ReceiveSide>::Resting;
        /// Where staged units lie, and what lies between the ring's server and the port.
        pub type Stages = Staging<Lent, LONG_PLACE, STAGING>;
        pub type Between = ReceiveQueues<HandleSet<Buffers>, LONG_PLACE, DOWN, LONG>;

        type Queue = TxList<PEERS>;
        const QUEUES: usize = Queue::COUNT;
        pub(crate) type TxParts<'p> = TxSide<'p, Queue, Frame, Buffers, PLACE, BUFFERS, MPDU, QUEUES>;
        pub(crate) type Air = TxAir<Chain<Queue, BUFFERS>, BUFFERS>;
        type TxBuffer = TxRoom<Buffers, PLACE, MPDU>;
        pub(crate) type TxBook = Book<Queue, Frame, TxBuffer, TxLaid<MPDU>, BUFFERS, TX_QUEUES, QUEUES>;
        type TxBookPlace = BookPlace<Queue, Frame, TxBuffer, TxLaid<MPDU>, BUFFERS, TX_QUEUES, QUEUES>;

        /// What the port is made over.
        pub struct PortOf<'h, T>(PhantomData<fn() -> (&'h (), T)>);
        impl<'h, T: Table> PortTypes for PortOf<'h, T> {
            type Caps = Caps;
            type Layout = Layout;
            type Counter = CycleCounter;
            type Clock = SystemClock;
            type Mac = ChipPlaces;
            type Line = T::Line<'h>;
            type Notify = T::Notify;
            type Platform = Sources;
            type Targets = PhyTargets;
            const UNITS_PER_INTERRUPT: RxUnitsPerInterrupt = TOLD;
        }

        /// The port's parts, which every installation's port borrows.
        pub type Parts<'h, T> = PortParts<PortOf<'h, T>, RxParts>;
        pub(crate) type RolePort<'h, 'p, 'id, T> = Port<'p, 'id, PortOf<'h, T>, TxParts<'p>, RxParts>;

        /// Those of the port's parts, whose type names the lines that the program lends.
        pub const fn parts_octets<T: Table>() -> usize {
            size_of::<Parts<'static, T>>()
        }

        /// A frame's room as it is lent, and a received unit.
        pub(crate) type Lendable = Room<TxBuffer, BUFFERS>;
        /// The room of a frame of a controller's own, encoded whole.
        pub(crate) type OwnFrame = Block<TxBuffer, BUFFERS>;
        pub(crate) type Unit = LentUnit<Lent, PLACE, LONG_PLACE>;
        pub(crate) type Meta = UnitMeta;

        type NetLanes<T> = bridge::Lanes<
            Lendable,
            Unit,
            <T as Table>::Copied,
            PEERS,
            MSDU,
            LENT,
            UNITS,
            COPIES,
            LANE,
            <T as Table>::Notify,
            AtomicWaker,
            <T as Table>::Network,
        >;
        pub(crate) type NetRadio<T> = bridge::Radio<
            'static,
            Lendable,
            Unit,
            <T as Table>::Copied,
            PEERS,
            MSDU,
            LENT,
            UNITS,
            COPIES,
            LANE,
            <T as Table>::Notify,
            AtomicWaker,
            <T as Table>::Network,
        >;
        /// The port that the network behind the radio has.
        pub type NetPort<T> = bridge::Port<
            'static,
            Lendable,
            Unit,
            <T as Table>::Copied,
            PEERS,
            MSDU,
            LENT,
            UNITS,
            COPIES,
            LANE,
            <T as Table>::Notify,
            AtomicWaker,
            <T as Table>::Network,
        >;

        /// The port of the table `T` says of the network's hart what its engine is told ([`Table::Network`]): for a constant of
        /// the table's.
        pub const fn checks_the_network_s_place<T: Table>() {
            const {
                match (<NetPort<T> as FrameSource>::BRINGER, T::Network::PARTIAL) {
                    (Bringer::TakesTheHart, Partial::Waits) | (Bringer::WorksBeside, Partial::Goes) => {}
                    _ => panic!("the network's port and the radio's engine name one place of the network"),
                }
            }
        }

        /// What the data's level and the network write between them: the lanes, and what is said without one. The network
        /// may run on another hart, so it lies in memory that no cache serves, in a static of the image's.
        pub struct Bridge<T: Table> {
            pub(crate) lanes: MaybeUninit<NetLanes<T>>,
            pub(crate) marks: Marks<PEERS>,
        }

        impl<T: Table> Bridge<T> {
            /// The place, empty.
            pub const fn new() -> Self {
                Self {
                    lanes: MaybeUninit::uninit(),
                    marks: Marks::new(),
                }
            }
        }

        impl<T: Table> Default for Bridge<T> {
            fn default() -> Self {
                Self::new()
            }
        }

        type CountedOf<T> = Counted<<T as Table>::Heard>;
        type CountedDesk<T> = Exchange<(), CountedOf<T>, <T as Table>::Notify, AtomicWaker>;
        pub(crate) type CountedAnswers<T> =
            Answering<'static, (), CountedOf<T>, <T as Table>::Notify, AtomicWaker>;
        /// The application's end that asks it.
        pub type CountedAsks<T> = Asking<'static, (), CountedOf<T>, <T as Table>::Notify, AtomicWaker>;

        pub(crate) type HeardLane = UnitLane<Unit, Meta, PEERS, HEARD>;
        const AIR: usize = size_of::<Air>();

        /// The memory that the hardware reads and writes.
        pub struct Dma {
            pub(crate) arena: Arena<Buffers, PLACE>,
            pub(crate) fresh: Fresh<Buffers>,
            pub(crate) rx: RxTable<DmaWindow, RING>,
            pub(crate) tx: Placed<TxTable<DmaWindow, BUFFERS>>,
        }

        impl Dma {
            /// It, for the first of the program's rights, and those behind them.
            pub fn take(rights: ProgramRights<FirstRight>) -> (Self, ProgramRights<OfImage>) {
                let (buffers, rights) = rights.next();
                let (rx, rights) = rights.next();
                let (tx, rights) = rights.next();
                let (arena, fresh) = Arena::claim(buffers);
                let dma = Self {
                    arena,
                    fresh,
                    rx: RxTable::new(RX_TABLE.share(rx)),
                    tx: TX_TABLE.take(tx),
                };
                (dma, rights)
            }
        }

        /// The radio's end of the bridge, for the program's life.
        pub struct Net<T: Table>(pub(crate) &'static mut NetRadio<T>);

        impl<T: Table> NetworkWake for Net<T> {
            fn poll_ready(&mut self, cx: &mut Context<'_>) -> NetworkReady {
                let signal = |ready: Poll<()>| match ready {
                    Poll::Ready(()) => Signal::Raised,
                    Poll::Pending => Signal::Quiet,
                };
                NetworkReady {
                    sends: signal(self.0.poll_sends(cx)),
                    receives: signal(self.0.poll_receives(cx)),
                }
            }
        }

        impl<T: Table> Receives<Unit, PEERS> for Net<T> {
            fn round_begins(&mut self) {
                self.0.round_begins();
            }
            type Cell<'n>
                = <NetRadio<T> as Receives<Unit, PEERS>>::Cell<'n>
            where
                Self: 'n;
            type Places<'n>
                = <NetRadio<T> as Receives<Unit, PEERS>>::Places<'n>
            where
                Self: 'n;

            fn room(&self, peer: Peer<PEERS>) -> HasRoom {
                Receives::<Unit, PEERS>::room(&*self.0, peer)
            }
            fn give(
                &mut self,
                peer: Peer<PEERS>,
                first: First,
                most: NonZeroU16,
            ) -> Gives<Self::Cell<'_>, Self::Places<'_>> {
                Receives::<Unit, PEERS>::give(&mut *self.0, peer, first, most)
            }
            fn places(&mut self, peer: Peer<PEERS>, most: NonZeroU16) -> GivesPlaces<Self::Places<'_>> {
                Receives::<Unit, PEERS>::places(&mut *self.0, peer, most)
            }
        }

        impl<T: Table> Sends<Lendable, PEERS, MSDU> for Net<T> {
            const BUFFERS: usize = LENT;
            type Stands = <T as Table>::Network;

            fn linked(&mut self, peer: Peer<PEERS>, station: Eui48, sleeps: Duration) {
                self.0.linked(peer, station, sleeps);
            }
            fn left(&mut self, peer: Peer<PEERS>) {
                self.0.left(peer);
            }
            fn raised(&mut self) -> QueueSet<PEERS> {
                self.0.raised()
            }
            type Way<'n>
                = <NetRadio<T> as Sends<Lendable, PEERS, MSDU>>::Way<'n>
            where
                Self: 'n;

            fn way(&mut self, peer: Peer<PEERS>) -> GrantWay<Self::Way<'_>> {
                Sends::<Lendable, PEERS, MSDU>::way(&mut *self.0, peer)
            }
            fn answer(&mut self) -> Option<Answer<Lendable, PEERS, MSDU>> {
                self.0.answer()
            }
        }

        /// Where the port and the network behind it lie: what of a role's places is the radio's.
        pub(crate) struct RadioPlaces<T: Table> {
            link: MaybeUninit<Link<T::Notify>>,
            ring: MaybeUninit<RingParts>,
            long: [[u8; LONG_PLACE]; LONG],
            book: TxBookPlace,
            air: Ground<AIR>,
            fragments: Fragments,
            counted: MaybeUninit<CountedDesk<T>>,
            net_radio: MaybeUninit<NetRadio<T>>,
            net_port: MaybeUninit<NetPort<T>>,
            unit_lane: HeardLane,
            secret: secret::Desk,
            making: MaybeUninit<secret::Making<'static>>,
            token: Exchange<Question<TokenAsker>, Completion<TokenAsker>>,
            down: Exchange<Release, ()>,
            /// Tells the controller's task of what goes up its lanes.
            told: AtomicWaker,
        }

        impl<T: Table> RadioPlaces<T> {
            /// The places, empty.
            pub(crate) const fn new() -> Self {
                Self {
                    link: MaybeUninit::uninit(),
                    ring: MaybeUninit::uninit(),
                    long: [[0; LONG_PLACE]; LONG],
                    book: BookPlace::EMPTY,
                    air: zeroed(),
                    fragments: [const { FragmentContext::new() }; LEAST_CONTEXTS],
                    counted: MaybeUninit::uninit(),
                    net_radio: MaybeUninit::uninit(),
                    net_port: MaybeUninit::uninit(),
                    unit_lane: Circulation::new(),
                    secret: secret::Desk::new(),
                    making: MaybeUninit::uninit(),
                    token: Exchange::new(),
                    down: Exchange::new(),
                    told: AtomicWaker::new(),
                }
            }
        }

        /// The state that the receive path and the bridge to the network read and write without the cache, each in a static of the image's.
        pub struct Uncached<T: Table, const PORT: usize> {
            pub ring: Lies<'static, MaybeUninit<Ring>>,
            pub stages: Lies<'static, Stages>,
            pub between: Lies<'static, Between>,
            pub port: Lies<'static, Ground<PORT>>,
            pub bridge: Lies<'static, Bridge<T>>,
        }

        /// The radio's ends of the lanes of the data's level.
        pub(crate) struct LevelLanes {
            pub(crate) radio: radio::RadioEnd<'static, OfRadio, PortOn>,
            pub(crate) role: $RoleEnd,
            pub(crate) up: Up<'static, OfUnits, Unit, Meta, PEERS, HEARD>,
            /// Tells the controller's task.
            pub(crate) told: &'static AtomicWaker,
        }

        /// What of the radio is no level's yet: for whoever makes its controller.
        pub(crate) struct Laid<T: Table, const ENGINE: usize, const PORT: usize> {
            pub(crate) level: Start<T, ENGINE, PORT>,
            pub(crate) session: Session<T>,
            /// The controller's end of the received frames.
            pub(crate) units: ControllerUnits<'static, OfUnits, Unit, Meta, PEERS, HEARD>,
            /// The blocks of its own frames, for good.
            pub(crate) blocks: [OwnFrame; GIVEN],
            pub(crate) told: &'static AtomicWaker,
            pub(crate) under_the_port: Asking<'static, Release, ()>,
            /// The secret of a network: the application's end, the task's, its right to ask the curve's engine, that one's
            /// questions, and the place of what is made.
            pub(crate) secrets: Asker<'static>,
            pub(crate) secret_answers: secret::Answers<'static>,
            pub(crate) ask_token: secret::Curve<'static>,
            pub(crate) token: CurveAnswer<TokenAsker>,
            pub(crate) making: &'static mut MaybeUninit<secret::Making<'static>>,
            pub(crate) counted: CountedAsks<T>,
            pub(crate) net: &'static mut NetPort<T>,
        }

        /// What the radio is laid by, beside its places.
        pub(crate) struct Laying<T: Table, const ENGINE: usize, const PORT: usize> {
            pub(crate) uncached: Uncached<T, PORT>,
            pub(crate) engine: &'static mut Ground<ENGINE>,
            pub(crate) dma: Dma,
            pub(crate) found: Found,
            pub(crate) of_units: OfUnits,
            /// The radio's ends of the lanes, but for the received frames'.
            pub(crate) radio: radio::RadioEnd<'static, OfRadio, PortOn>,
            pub(crate) role: $RoleEnd,
            /// What the application says of the radio.
            pub(crate) rf: RfPolicy,
            pub(crate) cap: Option<Mbm>,
            pub(crate) first: PortOn,
        }

        /// Lay the radio in `places`: its buffers, the receive side, the bridge to the network, and the lanes that hang on no role.
        /// Nothing of it runs. `notify` pends the data's level.
        ///
        /// In its one caller's frame: the program starts by it, on the stack that is the application's behind that.
        #[inline(always)]
        pub(crate) fn laid<T: Table, const ENGINE: usize, const PORT: usize>(
            places: &'static mut RadioPlaces<T>,
            laying: Laying<T, ENGINE, PORT>,
            notify: impl Fn() -> T::Notify,
        ) -> Laid<T, ENGINE, PORT> {
            let Laying {
                uncached,
                engine,
                dma,
                found:
                    Found {
                        radio,
                        reference,
                        seen,
                        identity,
                        cycles,
                        clock,
                    },
                of_units,
                radio: radio_end,
                role,
                rf,
                cap,
                first,
            } = laying;
            let (parts, walker) = parts::split(radio, reference);
            let (link, session_link) = places.link.write(Link::new(&notify)).split();

            // The receive side: the ring's buffers first, then the blocks of the controller, then the transmit side's, and the
            // rest are spares.
            let Dma {
                arena,
                fresh,
                rx,
                tx,
            } = dma;
            let ([handles @ .., $($block),+], mut fresh) = fresh.first::<{ RING + GIVEN }>();
            let book = Book::place(&mut places.book, CONTENDER_QUEUES);
            // The first are the controller's own for good, and the others are the port's to lend.
            let blocks = [$(book.block(Index::constant::<$at>(), TxRoom::of(arena.whole($block)))),+];
            for (at, room) in Index::<BUFFERS>::every().skip(GIVEN).zip(fresh.by_ref()) {
                book.give(at, TxRoom::of(arena.whole(room)));
            }
            let (at, down) = ReceiveQueues::open(uncached.between, places.long.each_mut(), fresh);
            let ring = RingRest::new(
                Occupied::fill(
                    &mut places.ring,
                    RxRingParts {
                        table: rx,
                        walker,
                        arena,
                        ring: handles,
                    },
                ),
                uncached.ring,
                cycles,
            );
            let rx = RxSide::new::<BUFFERS>(arena, uncached.stages, down);

            // The bridge to the network.
            let bridge = uncached.bridge.into_mut();
            let lanes = bridge.lanes.write(bridge::Lanes::new(
                AtomicWaker::new(),
                AtomicWaker::new(),
                notify(),
                notify(),
                notify(),
                notify(),
            ));
            let (net_radio, net) = lanes.split(
                &mut bridge.marks,
                (&mut places.net_radio, &mut places.net_port),
                $interface,
            );

            let whole = places.unit_lane.split(Grant::of(of_units));
            let up = Up::new(RadioUnits {
                desk: UnitDesk::new::<WINDOW, STAGING>(whole.tickets, Shares::constant::<2, 3, 4>()),
                units: whole.send,
                read: whole.take,
            });
            let units = ControllerUnits {
                units: whole.receive,
                read: whole.raise,
            };
            let (secrets, secret_answers) = places.secret.split();
            let (ask_token, token) = places.token.split();
            let (under_the_port, release) = places.down.split();
            let told: &'static AtomicWaker = &places.told;
            let desk = places
                .counted
                .write(Exchange::with_notifies(notify(), AtomicWaker::new()));
            let (counted, counts) = desk.split();
            Laid {
                level: Start {
                    seen,
                    link,
                    ring,
                    at,
                    rx,
                    book,
                    arena,
                    table: tx,
                    engine,
                    port: uncached.port,
                    air: &mut places.air,
                    fragments: &mut places.fragments,
                    net: Net(net_radio),
                    lanes: LevelLanes {
                        radio: radio_end,
                        role,
                        up,
                        told,
                    },
                    counts: Counts(counts),
                    notify: notify(),
                    identity,
                    cap,
                    first,
                    cycles,
                    clock,
                },
                session: Session {
                    parts,
                    link: session_link,
                    release,
                    policy: rf,
                    cycles,
                },
                units,
                blocks,
                told,
                under_the_port,
                secrets,
                secret_answers,
                ask_token,
                token,
                making: &mut places.making,
                counted,
                net,
            }
        }

        /// The end by which the level says what was counted in it.
        pub(crate) struct Counts<T: Table>(pub(crate) CountedAnswers<T>);

        impl<T: Table> Reads<RolePort<'_, '_, '_, T>, $Engine<'_, '_, '_, '_, T>, T::Heard>
            for Counts<T>
        {
            fn read(
                &mut self,
                port: &RolePort<'_, '_, '_, T>,
                engine: &mut $Engine<'_, '_, '_, '_, T>,
                heard: &mut T::Heard,
                cx: &mut Context<'_>,
            ) {
                if self.0.poll_arrived(cx).is_ready()
                    && let Some(reply) = self.0.try_next()
                {
                    reply.give(Counted {
                        refused: engine.interface().map(|flowing| flowing.refusals()),
                        in_parts: engine.interface().map(|flowing| flowing.units_in_parts()),
                        joined: port.joined_units(),
                        mac: port.mac_counts(),
                        heard: heard.word(),
                    });
                }
            }
        }

        /// What the level's task is started with, `ENGINE` octets for its engine and `PORT` for the port's parts.
        pub struct Start<T: Table, const ENGINE: usize, const PORT: usize> {
            pub(crate) seen: MacSeen,
            pub(crate) link: PortLink<T::Notify>,
            pub(crate) ring: RingAtRest,
            pub(crate) at: ServerAtRest,
            pub(crate) rx: RxParts,
            pub(crate) book: &'static mut TxBook,
            pub(crate) arena: Arena<Buffers, PLACE>,
            pub(crate) table: Placed<TxTable<DmaWindow, BUFFERS>>,
            pub(crate) engine: &'static mut Ground<ENGINE>,
            pub(crate) port: Lies<'static, Ground<PORT>>,
            pub(crate) air: &'static mut Ground<{ size_of::<Air>() }>,
            pub(crate) fragments: &'static mut Fragments,
            pub(crate) net: Net<T>,
            pub(crate) lanes: LevelLanes,
            pub(crate) counts: Counts<T>,
            /// This task is pended by it: of the controller's commands, and of a frame that it read.
            pub(crate) notify: T::Notify,
            pub(crate) identity: Identity,
            pub(crate) cap: Option<Mbm>,
            pub(crate) first: PortOn,
            pub(crate) cycles: CycleCounter,
            pub(crate) clock: SystemClock,
        }

        /// The data's level: an installation of the port, served until the controller has it released, and then the
        /// next, for good. `line` is that of the MAC's handler, closed.
        ///
        /// **What makes an installation touches no register of the radio.** The last one's release has the MAC back at
        /// the session, and the port of the next one is over the parts of a radio that rests: it reaches a register
        /// behind the MAC alone, which its first start asks the session for. So it may be made while the session takes
        /// the PHY down.
        pub fn data_level<T: Table, const ENGINE: usize, const PORT: usize>(
            start: Start<T, ENGINE, PORT>,
            line: T::Line<'_>,
            timer: &impl Timer,
        ) -> impl Future<Output = Infallible> {
            let Start {
                seen,
                link,
                ring,
                at,
                rx,
                book,
                arena,
                table,
                engine,
                port,
                air,
                fragments,
                mut net,
                lanes,
                mut counts,
                notify,
                identity,
                cap,
                first,
                cycles,
                clock,
            } = start;
            // Apart from the call, which keeps nothing of its own: what is named here lies in the future once.
            async move {
                let (platform, mac) = parts::cold(&identity);
                let mut parts = Parts::<'_, T>::build(
                    port.lay(),
                    (rx, RestParts { ring, at, line }),
                    (
                        Cold {
                            platform,
                            mac,
                            ready_within: parts::READY_WITHIN,
                        },
                        PhyTargets(parts::TARGETS),
                        parts::power_limits(cap),
                    ),
                    (seen, link),
                    (cycles, clock),
                    first,
                );
                let mut installation = MaybeUninit::uninit();
                let mut installation = TxInstallation::claim(&mut installation, arena, table);
                let mut draws = Draws::of(identity.seed);
                let LevelLanes {
                    mut radio,
                    mut role,
                    mut up,
                    told,
                } = lanes;
                loop {
                    let (parts, book, installation) = (&mut *parts, &mut *book, &mut *installation);
                    let (engine, air, fragments) = (&mut *engine, &mut *air, &mut *fragments);
                    let (radio, role, up) = (&mut radio, &mut role, &mut up);
                    let (net, draws) = (&mut net, &mut draws);
                    let (identity, notify) = (&identity, &notify);
                    let counts = &mut counts;
                    pinned!(
                        installed = branded::<PortPools<Layout>, _>(async move |mint, _grant| {
                            let Install {
                                key,
                                stopped,
                                right,
                                data,
                                gate,
                            } = mint.into_pools();
                            let tx = TxSide {
                                book,
                                installation,
                                air: Air::build(air.lay()),
                            };
                            let mut port = RolePort::<'_, '_, '_, T>::over(Rights::new(key), tx, parts);
                            let mut engine = $Engine::<'_, '_, '_, '_, T>::place(
                                engine.lay(),
                                (Gathers::SHARES, LENDING),
                                RECEIVE,
                                (
                                    identity.addresses.$address,
                                    InterfacePolicy {
                                        bss: BssData::unknown(),
                                        rts: RtsThreshold::Off,
                                        agreements: $agreements,
                                        rates: (),
                                    },
                                ),
                                data,
                                gate,
                                fragments,
                            );
                            let (mut machine, mut mover) = (MaybeUninit::uninit(), MaybeUninit::uninit());
                            let mut keeper = MaybeUninit::uninit();
                            let (machine, live) = InstallationOf::<RolePort<'_, '_, '_, T>>::place(
                                &mut machine,
                                stopped,
                                right,
                            );
                            let mut level = radio::Level {
                                keeper: Keeper::place(&mut keeper, live),
                                mover: Mover::<PortOn>::place(&mut mover),
                                machine,
                                lane: radio,
                            };
                            let mut heard = T::Heard::NEW;
                            pinned!(
                                served = level::serve(
                                    &mut level,
                                    role,
                                    &mut engine,
                                    Around {
                                        port: &mut port,
                                        network: net,
                                        events: &mut heard,
                                        draws,
                                        reads: counts,
                                    },
                                    up,
                                    (notify, told),
                                    timer,
                                )
                            );
                            (served.await, ())
                        })
                    );
                    installed.await;
                }
            }
        }
    };
}
pub(crate) use radio_of_a_role;
