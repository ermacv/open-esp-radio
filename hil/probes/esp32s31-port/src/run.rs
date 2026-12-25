//! The port on the radio's level, for the program's life: built once in its place, started and
//! stopped by the pair's stand-in as the host asks, and driven by its facts in between.

use core::{convert::Infallible, future::poll_fn, mem::MaybeUninit, task::Poll};

use oer_hil_services_wifi_port::{
    self as service, BroughtUp, Command, Key, Listening, Protection, Received, Refusal, Sent,
    Settled, Stopped, Taken,
};
use oer_ip_espressif_wifi_mac_block::TxPowerTable;
use oer_portable_memory_dma::{
    arena::{Arena, Handle, HandleSet, Home},
    placed::Placed,
};
use oer_portable_memory_hand_over::AffineSpscQueue;
use oer_portable_memory_placement::{Next, Occupied, Place, Rights as Places};
use oer_portable_records_diagnostics::{Name, name};
use oer_portable_time_contracts_clock::{Clock as _, Timer as _};
use oer_portable_time_values::{Duration, Instant};
use oer_portable_values_bounded::{Length, bits::U8};
use oer_protocols_ieee802_wire::{Eui48, IndividualAddress};
use oer_protocols_ieee80211_contracts_lower_mac::{
    AggregatePpdu, AmpduCapabilities, AmpduLengthTable, Backoff, BackoffDraw, Band, ChainKey,
    ChainLength, Contention, Delivery, EdcaParameterSet, FormatWidths, FrameRoom as _, FrontLength,
    GateNow, Ieee80211Capabilities, Install, InterfaceLayout, InterfaceProtection, Joins, KeyPlace,
    Laying, LongestAmpdu, LowerMacCapabilities, MpduOctets, NewPairwise, PairwiseAt, PhyFormat,
    PhyRate, PortPools, PortRates as _, PortWake as _, Ppdu, Publish, Published, RadioLayout,
    RateSupport, ReceiveRule, RemainingLifetime, Round, RuleNow, RulePlace, RxCryptoStatus,
    RxEvidence, RxMetadata as _, Seal, Sent as ChainSent, Settlement, SingleEnd, SinglePpdu,
    SingleResponse, Station, StationReceive, StopFrom, Stopped as RadioStopped, Support,
    SupportedEdca, SupportedFilter, TransmitGate, TxOutcome, TxPort as _, TxResponse, TxStage,
    Width,
};
use oer_protocols_ieee80211_contracts_security::Ccmp128Key;
use oer_protocols_ieee80211_wire::{
    he::BssColor,
    phy::{HtMcs, LegacyRate, SpatialStreams},
    qos::WmmAccessCategory,
    security::Spp,
};
use oer_protocols_radio_contracts_installation::Mint;
use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::{
    HalRing, KeeperOutcome, MacSeen, Masked, PortEnds, Receive,
    life::Rights,
    link::StopNeeded,
    server::TaskServer,
    staged::Staging,
    transmit::{CATEGORY_QUEUES, TX_QUEUES, TxAir, TxLaid},
    wifi::{Begun, Port, PortTypes, ReceiveSide, RxSide, TxSide},
};
use oer_soc_espressif_esp32s31_hal::{
    layouts::DmaWindow,
    radio::ieee80211::{
        dma::{
            receive::{RxDescriptors, RxRing, RxRingParts, RxTable},
            transmit::{TxInstallation, TxPlace, TxRoom},
        },
        init::{MAC_STATION_INTERRUPT_MASK, query_tx_power_table},
        registers::{Chip, WifiRxDmaRegisters},
    },
    system::{
        cycles::CycleCounter,
        owner::{MacInterruptEnable, MacPowerInterruptRegisters},
    },
};
use oer_soc_espressif_family_radio_ieee80211_receive_keeper::{Down, Ends, Place as LongPlace};
use oer_soc_espressif_family_radio_ieee80211_transmit_book::{Book, Chain};

use crate::image::{Answer, OfPort, RadioNotify, ends};
use crate::radio::{Cold, Identity, Questions, RadioTimer, TaskTimer, Work, begin};

/// The ring's descriptors, the staging places and a reserve of three: the product's geometry, one
/// MPDU a buffer.
const RING: usize = 32;
const STAGING: usize = 21;
const COUNT: usize = 56;
const SIZE: usize = 1_664;
const RX_BYTES: usize = COUNT * SIZE;
/// The long places and the octets of each: a unit of two buffers.
const LONG: usize = 2;
const LONG_OCTETS: usize = 3_328;
/// A cell for every buffer beyond the ring's and for each long place.
const DOWN: usize = COUNT - RING + LONG;
/// The transmit buffers.
const BUFFERS: usize = 8;
const TX_BYTES: usize = 1_544;
/// A frame's header, of a Data frame, and the CCMP header behind it.
const HEADER: usize = 24;
const CCMP: usize = 8;
/// The bound of one chain, far above its lifetime.
const BOUND: Duration = Duration::from_millis(200);
/// The lifetime of each frame.
const LIFETIME_TU: u16 = 40;

oer_portable_memory_dma::arena! {
    /// The port's receive buffers.
    pub(crate) PortRx: window DmaWindow, count 56, size 1_664, floor 64,
        placed by oer_soc_espressif_esp32s31_hal::dma_static in block "port_probe_rx";
}
oer_soc_espressif_esp32s31_hal::dma_static! {
    static RX_TABLE: RxDescriptors<RING> = zeroed in block "port_probe_rx_table";
}
oer_soc_espressif_esp32s31_hal::dma_static! {
    static TX_PLACE: TxPlace<BUFFERS, TX_BYTES> = zeroed in block "port_probe_tx";
}

/// Where a loan of the port's comes home.
pub(crate) struct Lent;
static HOME: HandleSet<PortRx> = HandleSet::new();
/// The spares.
static SPARES: HandleSet<PortRx> = HandleSet::new();
impl Home for Lent {
    type Brand = PortRx;
    const SET: &'static HandleSet<PortRx> = &HOME;
    /// Nothing lends a unit here: a dropped loan is the port's at its next round.
    fn came() {}
}

type Ring = RxRing<PortRx, RX_BYTES, RING, WifiRxDmaRegisters>;
type Served = HalRing<PortRx, RX_BYTES, RING, WifiRxDmaRegisters>;
/// The ring is served by the port's own task: the simpler of the two servers. What a level of its
/// own buys is measured by the probe of the data path.
type Server = TaskServer<Served, LONG_OCTETS>;
type RxParts = RxSide<'static, Lent, Server, RX_BYTES, LONG_OCTETS, DOWN, LONG, STAGING>;
type Queue = WmmAccessCategory;
type TxParts<'p, 'id> = TxSide<'p, 'id, Caps, Queue, u8, BUFFERS, TX_BYTES, 4>;
type Air<'id> = TxAir<'id, Caps, Chain<Queue>>;
type TxBook = Book<Queue, u8, TxRoom<BUFFERS, TX_BYTES>, TxLaid<TX_BYTES>, BUFFERS, TX_QUEUES, 4>;
type ProbePort<'e, 'p, 'id> = Port<'e, 'id, Types, TxParts<'p, 'id>, RxParts>;
/// One station: a pairwise key, a group key and an agreement of it.
pub(crate) type Layout = RadioLayout<(InterfaceLayout<Station, 1, 1, 1>,)>;

/// What the port is made over.
pub(crate) struct Types;
impl PortTypes for Types {
    type Caps = Caps;
    type Layout = Layout;
    type Counter = CycleCounter;
    type Mac = Chip;
    type Bank = MacInterruptEnable;
    type Power = MacPowerInterruptRegisters;
}

/// What the probe's rates and rules are checked against: singles at non-HT rates.
pub(crate) struct Caps;
impl Ieee80211Capabilities for Caps {
    const CAPS: LowerMacCapabilities = LowerMacCapabilities {
        bands: Band::Ghz2_4.set(),
        formats: FormatWidths {
            non_ht: Width::Mhz20.set(),
            ht: Width::Mhz20.set(),
            he: Width::Mhz20.set(),
        },
        rates: RateSupport {
            dsss_cck: Support::Supported,
            ofdm: Support::Supported,
            ht_max_mcs: HtMcs::new(7),
            he_max_mcs: None,
            he_dcm: Support::Unsupported,
            he_ldpc: Support::Unsupported,
            spatial_streams: SpatialStreams::ONE,
        },
        ampdu: AmpduCapabilities {
            max_subframes: ChainLength::constant::<BUFFERS>(),
            formats: PhyFormat::Ht.set(),
            max_length: &AmpduLengthTable::uniform(Some(LongestAmpdu::constant::<65_535>())),
        },
        max_mpdu_length: MpduOctets::constant::<1_536>(),
        tx_power_ceiling_min_dbm: Some(oer_protocols_ieee80211_wire::power::Dbm::new(0)),
        individual_no_ack: PhyFormat::NonHt.set(),
        station_receive_filters: ReceiveRule::BSS_MEMBER,
        access_point_receive_filters: ReceiveRule::BSS_MEMBER,
        rx_block_ack_max_tid: oer_protocols_ieee80211_wire::qos::Tid::constant::<7>(),
        rx_block_ack_max_window: Some(
            oer_protocols_ieee80211_wire::block_ack::frame::BlockAckWindow::constant::<64>(),
        ),
        rx_amsdu_in_ampdu: true,
        edca_max_aifsn: U8::constant::<15>(),
        edca_max_cw_exponent: U8::constant::<10>(),
        edca_max_txop_limit: oer_protocols_ieee80211_wire::extensions::wmm::TxopLimit::new(
            u16::MAX,
        ),
    };
}

type OfRing = OfPort;
static RING_PLACE: Place<OfRing, MaybeUninit<Ring>> = Place::new(MaybeUninit::uninit());
type OfStaging = Next<OfRing>;
static STAGES: Place<OfStaging, Staging<Lent, LONG_OCTETS, STAGING>> = Place::new(Staging::new());
type OfDown = Next<OfStaging>;
static DOWN_QUEUE: Place<
    OfDown,
    AffineSpscQueue<Down<'static, Handle<PortRx>, LONG_OCTETS>, DOWN>,
> = Place::new(AffineSpscQueue::new());
type OfLong = Next<OfDown>;
static LONG_QUEUE: Place<OfLong, AffineSpscQueue<LongPlace<'static, LONG_OCTETS>, LONG>> =
    Place::new(AffineSpscQueue::new());
type OfPlaces = Next<OfLong>;
static LONG_PLACES: Place<OfPlaces, [[u8; LONG_OCTETS]; LONG]> =
    Place::new([[0; LONG_OCTETS]; LONG]);
type OfBook = Next<OfPlaces>;
static BOOK: Place<OfBook, MaybeUninit<TxBook>> = Place::new(MaybeUninit::uninit());
type OfRest = Next<OfBook>;
static REST: Place<OfRest, MaybeUninit<Rest>> = Place::new(MaybeUninit::uninit());
type OfPowers = Next<OfRest>;
static POWERS: Place<OfPowers, MaybeUninit<TxPowerTable>> = Place::new(MaybeUninit::uninit());

/// What a run takes and its halt gives back, in its place until the run takes it.
struct Rest {
    ring: RxRingParts<PortRx, RX_BYTES, RING, WifiRxDmaRegisters>,
    /// The ring's place while it runs.
    place: &'static mut MaybeUninit<Ring>,
    at: <RxParts as ReceiveSide>::Resting,
}

/// What the port is built over, taken at the program's start, so that nothing behind it can miss a place.
pub(crate) struct Memory {
    seen: MacSeen,
    session: StopNeeded,
    rest: Occupied<'static, Rest>,
    rx: RxParts,
    book: &'static mut TxBook,
    /// The transmit memory, which becomes the installation on the port's task.
    room: Placed<TxPlace<BUFFERS, TX_BYTES>>,
    powers: &'static mut MaybeUninit<TxPowerTable>,
}

impl Memory {
    /// Every place of the port's, with the walker's registers and what the MAC's handler latches.
    ///
    /// # Errors
    /// A place of the DMA window was taken before: by its name.
    pub(crate) fn take(
        rights: Places<OfPort>,
        walker: WifiRxDmaRegisters,
        seen: MacSeen,
        session: StopNeeded,
    ) -> Result<Self, Name<32>> {
        let (ring, rights) = rights.next();
        let (stages, rights) = rights.next();
        let (down, rights) = rights.next();
        let (long, rights) = rights.next();
        let (places, rights) = rights.next();
        let (book, rights) = rights.next();
        let (rest, rights) = rights.next();
        let (powers, _left) = rights.next();
        let table = RX_TABLE.share().ok_or(name!("rx-table"; 32))?;
        let (arena, mut fresh) = Arena::<PortRx, RX_BYTES>::claim().ok_or(name!("rx-arena"; 32))?;
        let handles = first_of(&mut fresh).ok_or(name!("rx-ring"; 32))?;
        for spare in fresh {
            SPARES.put(spare);
        }
        let (down_tx, down_rx) = DOWN_QUEUE.take(down).split();
        let (places_up, places_rx) = LONG_QUEUE.take(long).split();
        for place in LONG_PLACES.take(places) {
            if places_up.try_send(place).is_err() {
                return Err(name!("rx-long"; 32));
            }
        }
        let book = Book::place(BOOK.take(book), CATEGORY_QUEUES);
        let room = TX_PLACE.take().ok_or(name!("tx-place"; 32))?;
        Ok(Self {
            seen,
            session,
            rest: Occupied::fill(
                REST.take(rest),
                Rest {
                    ring: RxRingParts {
                        table: RxTable::new(table),
                        walker,
                        arena,
                        ring: handles,
                    },
                    place: RING_PLACE.take(ring),
                    at: Ends {
                        down: down_tx,
                        spares: &SPARES,
                        places: places_rx,
                    },
                },
            ),
            rx: RxSide::new(
                arena,
                STAGES.take(stages),
                Receive::new(
                    TaskServer::new(),
                    PortEnds {
                        down: down_rx,
                        spares: &SPARES,
                        places: places_up,
                    },
                ),
            ),
            book,
            room,
            powers: POWERS.take(powers),
        })
    }
}

/// The first `N` of `items`, or none when there are fewer.
fn first_of<T, const N: usize>(items: impl Iterator<Item = T>) -> Option<[T; N]> {
    let mut first = heapless::Vec::<T, N>::new();
    for item in items.take(N) {
        first.push(item).ok()?;
    }
    first.into_array().ok()
}

/// The rights of the station's interface that the probe uses, each in its place.
struct Interface<'id> {
    rule: RulePlace<'id, Station>,
    key: KeyPlace<'id, Station, (), ()>,
    gate: TransmitGate<'id>,
}

/// The two pairwise keys of the scenario.
static FIRST_KEY: Ccmp128Key = Ccmp128Key::new(&[0x31; 16]);
static SECOND_KEY: Ccmp128Key = Ccmp128Key::new(&[0x32; 16]);

/// The board whose BSS this one is in.
#[derive(Clone, Copy)]
struct Peer {
    address: IndividualAddress,
    protection: Protection,
}

/// What the port's task is lent for the program's life, beside its memory.
pub(crate) struct Around {
    pub(crate) mac_irq: MacInterruptEnable,
    pub(crate) power_irq: MacPowerInterruptRegisters,
    pub(crate) identity: Identity,
    pub(crate) cycles: CycleCounter,
    pub(crate) questions: Questions<RadioNotify, ()>,
    pub(crate) work: Work<Command, Answer, RadioNotify>,
}

/// Serve the host's commands over the port of the installation that `mint` makes, for good: the
/// transmit half's places, then the port over them.
pub(crate) async fn serve<'id>(
    mint: Mint<'id, PortPools<Layout>>,
    around: &mut Around,
    memory: Memory,
    waits: &TaskTimer,
) -> ! {
    let Memory {
        seen,
        session,
        rest,
        rx,
        book,
        room,
        powers,
    } = memory;
    let mut installation = MaybeUninit::uninit();
    let installation = TxInstallation::claim(&mut installation, room, |room| {
        book.give(room.buffer(), room);
    });
    let mut air = MaybeUninit::uninit();
    let tx = TxSide {
        book,
        installation,
        air: Air::build(&mut air),
    };
    core::pin::pin!(over(
        mint,
        (tx, rx),
        (seen, session),
        around,
        (rest, powers),
        waits
    ))
    .await
}

/// The memory of a start: the ring at rest and the table of the powers.
type Start = (
    Occupied<'static, Rest>,
    &'static mut MaybeUninit<TxPowerTable>,
);

/// The port in its place over both `sides`.
async fn over<'id>(
    mint: Mint<'id, PortPools<Layout>>,
    sides: (TxParts<'_, 'id>, RxParts),
    told: (MacSeen, StopNeeded),
    around: &mut Around,
    start: Start,
    waits: &TaskTimer,
) -> ! {
    let Install {
        key,
        stopped,
        right: _right,
        data,
        gate,
    } = mint.into_pools();
    let [pairwise] = data.pairwise;
    let interface = Interface {
        rule: RulePlace::new(data.receive),
        key: KeyPlace::new(pairwise, ()),
        gate,
    };
    let mut port = MaybeUninit::uninit();
    let mut port = ProbePort::build(
        &mut port,
        Rights::new(key),
        sides,
        told,
        (around.cycles, ()),
        crate::channel::CHANNEL.into(),
    );
    core::pin::pin!(live(&mut port, interface, stopped, around, start, waits)).await
}

/// The port's life: its starts, its stops, and the host's commands in between.
async fn live<'e, 'id>(
    port: &mut ProbePort<'e, '_, 'id>,
    mut interface: Interface<'id>,
    mut stopped: RadioStopped<'id>,
    around: &'e mut Around,
    (mut rest, powers): Start,
    waits: &TaskTimer,
) -> ! {
    let Around {
        mac_irq,
        power_irq,
        identity,
        cycles,
        questions,
        work: commands,
    } = around;
    let (identity, cycles) = (*identity, *cycles);
    let timer = RadioTimer::new(waits, cycles);
    let mut bank = Masked::take(mac_irq);
    let mut power = Masked::take(power_irq);
    let mut commands = commands;
    // The cold start's inputs, and the powers of them, which hold for the program's life.
    let Ok(mut cold) = Cold::of(identity) else {
        failed(commands).await
    };
    let powers = &*powers.write(query_tx_power_table(&mut cold.sources));
    loop {
        // At rest: a start is awaited.
        let reply = loop {
            let (command, reply) = commands.next().await;
            match command {
                Command::BringUp(_) => break reply,
                other => commands = reply.answer(refused(&other, Refusal::NotUp)),
            }
        };
        let starting = port.begin(stopped);
        let (prepared, waits) = match questions
            .prepared(&mut rest.ring.walker, &mut cold, &timer, |_mac| {})
            .await
        {
            Ok((prepared, waits)) => (prepared, waits),
            Err((phase, index)) => {
                let commands = reply.answer(Answer::BroughtUp(BroughtUp::Failed { phase, index }));
                failed(commands).await
            }
        };
        let (Rest { ring, place, at }, rest_place) = rest.vacate();
        let (mac, ring, walker) =
            begin::<_, RX_BYTES, RING, LONG_OCTETS, _>(prepared, |open| open, power, place, ring);
        let (running, live) = port.start(
            starting,
            Begun {
                mac,
                ring: (HalRing::new(ring, cycles), walker),
                at,
                bank: (bank, MAC_STATION_INTERRUPT_MASK),
                powers,
                channel: crate::channel::CHANNEL.into(),
            },
        );
        if let GateNow::Shut(shut) = interface.gate.now() {
            let _open = shut.open(port, &live);
        }
        commands = reply.answer(Answer::BroughtUp(BroughtUp::Up {
            station: identity.station,
            port_octets: u32::try_from(size_of::<ProbePort<'_, '_, '_>>()).unwrap_or(u32::MAX),
            lent_micros: waits.lent,
            channel_micros: waits.channel,
        }));

        // It runs: the port's facts are looked at on every entry, until a stop is asked.
        let mut peer: Option<Peer> = None;
        let mut received = Received::default();
        let reply = loop {
            {
                let mut asked = core::pin::pin!(commands.arrived());
                poll_fn(|cx| {
                    let facts = port.poll_facts(cx, timer.now());
                    received.needs_stop |= facts.needs_stop.is_raised();
                    if facts.rx.is_raised() && take_round(port, peer, &mut received, timer.now()) {
                        // Another round has work: the entry comes again behind the levels above.
                        cx.waker().wake_by_ref();
                    }
                    asked.as_mut().poll(cx)
                })
                .await;
            }
            let (command, reply) = commands.next().await;
            let answer = match command {
                Command::Stop(_) => break reply,
                Command::BringUp(_) => refused(&command, Refusal::AlreadyUp),
                Command::Listen(listen) => Answer::Listening(match of(listen.peer) {
                    None => Listening::Refused(Refusal::Address),
                    Some(address) => {
                        let named = Peer {
                            address,
                            protection: listen.protection,
                        };
                        listen_to(port, &mut interface, named, identity.station);
                        peer = Some(named);
                        Listening::Set
                    }
                }),
                Command::Send(asked) => Answer::Sent(match peer {
                    None => Sent::Refused(Refusal::NoPeer),
                    Some(_) if !(1..=service::MOST_FRAMES).contains(&asked.frames) => {
                        Sent::Refused(Refusal::Frames)
                    }
                    Some(peer) => {
                        send(
                            port,
                            (peer, identity.station),
                            &asked,
                            &mut received,
                            &timer,
                        )
                        .await
                    }
                }),
                Command::Take(_) => Answer::Taken(Taken::Taken(core::mem::take(&mut received))),
            };
            commands = reply.answer(answer);
        };

        let stopping = port.stop(StopFrom::Running(running));
        let Some(halted) = port.halt().await else {
            // Not a case: the radio was up.
            failed(reply.answer(Answer::Stopped(Stopped::Refused(Refusal::StepFailed)))).await
        };
        let mac = questions.reset.call(halted.mac).await;
        let (ring, place) = RxRing::release(halted.ring.into_ring(), &mac);
        stopped = port.at_reset(stopping, &mac);
        // The parts are in their place before the next wait.
        bank = halted.bank;
        power = halted.power;
        rest = Occupied::fill(
            rest_place,
            Rest {
                ring,
                place,
                at: halted.at,
            },
        );
        questions.home.call(mac.into()).await;
        interface.gate.rest(&stopped);
        interface.rule.rest(&stopped);
        interface.key.rest(&stopped, ());
        // The chains that the reset ended leave.
        while port.settle(|_, _| Leaves).is_some() {}
        commands = reply.answer(Answer::Stopped(Stopped::Stopped {
            home: port.units_home().is_some(),
            services: halted.record.entries,
            anomaly: !matches!(halted.outcome, KeeperOutcome::Stopped),
        }));
    }
}

/// The radio's start failed at a step: every command is refused until the next boot.
async fn failed(mut commands: &mut Work<Command, Answer, RadioNotify>) -> ! {
    loop {
        let (command, reply) = commands.next().await;
        commands = reply.answer(refused(&command, Refusal::StepFailed));
    }
}

/// `command`'s answer that nothing was done for `refusal`.
const fn refused(command: &Command, refusal: Refusal) -> Answer {
    match command {
        Command::BringUp(_) => Answer::BroughtUp(BroughtUp::Refused(refusal)),
        Command::Listen(_) => Answer::Listening(Listening::Refused(refusal)),
        Command::Send(_) => Answer::Sent(Sent::Refused(refusal)),
        Command::Take(_) => Answer::Taken(Taken::Refused(refusal)),
        Command::Stop(_) => Answer::Stopped(Stopped::Refused(refusal)),
    }
}

/// The station at `address`.
const fn of(address: [u8; 6]) -> Option<IndividualAddress> {
    IndividualAddress::new(Eui48::new(address))
}

/// The interface is a member of `peer`'s BSS from now on, under its key when it has one. A key that
/// is there is removed first, whatever it was.
fn listen_to<'id>(
    port: &mut ProbePort<'_, '_, 'id>,
    interface: &mut Interface<'id>,
    peer: Peer,
    station: [u8; 6],
) {
    let Interface { rule, key, .. } = interface;
    let protection = match peer.protection {
        Protection::Open => InterfaceProtection::Open,
        Protection::Sealed(_) => InterfaceProtection::Ccmp128(Spp::NotNegotiated),
    };
    let Some(filter) = SupportedFilter::new(ReceiveRule::BSS_MEMBER) else {
        return;
    };
    let member = StationReceive::Bss {
        bssid: peer.address,
        filter,
    };
    let _removed = key.write(
        port,
        |_| None::<NewPairwise<'_, fn()>>,
        |_| {},
        |()| Some(()),
    );
    match rule.now() {
        RuleNow::Off(off) => {
            if let Some(address) = of(station) {
                let _set = off.set(port, address, &member, protection);
            }
        }
        RuleNow::Set(mut set) => set.change(port, &member, protection),
    }
    if let Protection::Sealed(named) = peer.protection {
        let new = match named {
            Key::First => &FIRST_KEY,
            Key::Second => &SECOND_KEY,
        };
        let _installed = key.write(
            port,
            |_| {
                Some(NewPairwise {
                    peer: peer.address,
                    key: new,
                    live: || (),
                })
            },
            |_| {},
            |()| None,
        );
    }
}

/// One round over the port: each unit read and let go. Whether another has work.
fn take_round(
    port: &mut ProbePort<'_, '_, '_>,
    peer: Option<Peer>,
    received: &mut Received,
    now: Instant,
) -> bool {
    received.rounds = received.rounds.wrapping_add(1);
    let mut round = Round::open(port, now);
    while let Some(unit) = round.staged() {
        let view = round.unit(&unit);
        let ours = view
            .head
            .header()
            .filter(|header| header.control.is_data())
            .filter(|header| peer.is_some_and(|peer| header.transmitter == peer.address.get()));
        match (ours, view.meta.common().crypto) {
            (None, _) => add(&mut received.others),
            (Some(_), RxEvidence::HardwareObserved(RxCryptoStatus::VerifiedUnderAnEarlierKey)) => {
                add(&mut received.earlier_key)
            }
            (Some(header), crypto) => {
                let front = if header.control.protected() {
                    const { HEADER + CCMP }
                } else {
                    HEADER
                };
                let body = view.bytes.get(front..).unwrap_or(&[]);
                let number = match body.get(8..10) {
                    Some(&[low, high]) => u16::from_le_bytes([low, high]),
                    _ => 0,
                };
                if body == service::body(number) {
                    add(&mut received.whole);
                    received.last = Some(number);
                    if let RxEvidence::HardwareObserved(
                        RxCryptoStatus::DecryptedAndIntegrityVerified,
                    ) = crypto
                    {
                        add(&mut received.verified);
                    }
                } else {
                    add(&mut received.mismatched);
                }
            }
        }
        round.release(unit);
    }
    round.close() == oer_protocols_ieee80211_contracts_lower_mac::Rest::Round
}

/// One more.
const fn add(count: &mut u16) {
    *count = count.saturating_add(1);
}

/// The contention of every frame: the standard's best effort, no backoff drawn.
const EDCA: SupportedEdca<Caps> = {
    let lifetime = oer_protocols_ieee80211_wire::tsf::TimeUnits::new(LIFETIME_TU);
    let lifetimes = oer_protocols_ieee80211_contracts_lower_mac::ByCategory {
        best_effort: lifetime,
        background: lifetime,
        video: lifetime,
        voice: lifetime,
    };
    match SupportedEdca::new(EdcaParameterSet::from_time_units(
        oer_protocols_ieee80211_wire::extensions::wmm::WmmParameterSet::STANDARD_DEFAULT,
        lifetimes,
    )) {
        Some(edca) => edca,
        None => panic!("the probe's EDCA set fits its capabilities"),
    }
};
const QUEUE: Queue = WmmAccessCategory::BestEffort;

/// A publication of the one frame that waits.
struct One<'id>(SinglePpdu<'id, Caps>);

impl<'id> Publish<u8, SinglePpdu<'id, Caps>, AggregatePpdu<'id, Caps>, Caps> for One<'id> {
    fn first(
        &mut self,
        _: &u8,
        _: Option<&u8>,
    ) -> Option<Ppdu<SinglePpdu<'id, Caps>, AggregatePpdu<'id, Caps>>> {
        Some(Ppdu::Single(self.0))
    }
    fn joins(&mut self, _: &u8) -> Joins {
        Joins::No
    }
    fn key(&mut self, _: &u8) -> ChainKey {
        const {
            ChainKey::Pairwise(PairwiseAt::at(
                oer_portable_values_bounded::Index::<1>::FIRST,
            ))
        }
    }
    fn contention(&mut self) -> Contention<Caps> {
        Contention {
            aifsn: U8::constant::<3>(),
            backoff: Backoff::draw(EDCA.least(QUEUE), BackoffDraw(0)),
        }
    }
    fn lifetime<'r>(&mut self, _: &'r u8, _: impl Iterator<Item = &'r u8>) -> RemainingLifetime {
        EDCA.remaining(QUEUE, Duration::ZERO)
    }
}

/// A settlement that every frame leaves.
struct Leaves;
impl Settlement<u8> for Leaves {
    fn frame(&mut self, _: &mut u8) -> Delivery {
        Delivery::Leaves
    }
    fn lost(&mut self, _: &mut u8) {}
    fn retry(&mut self, _: &u8, _: &mut [u8]) {}
}

/// How a chain of one frame ended.
enum Ended {
    Acknowledged,
    Unanswered,
    Otherwise,
}

/// Send the frames of `asked` one behind another, each settled before the next.
async fn send<'id>(
    port: &mut ProbePort<'_, '_, 'id>,
    (peer, station): (Peer, [u8; 6]),
    asked: &service::Send,
    received: &mut Received,
    timer: &RadioTimer<'_>,
) -> Sent {
    let mut settled = Settled::default();
    let Some(rate) = port.rate(PhyRate::Legacy(LegacyRate::Ofdm24M)) else {
        return Sent::Hung(settled);
    };
    let single = TxStage {
        rate: rate.in_bss(BssColor::ZERO),
        protection: oer_protocols_ieee80211_contracts_lower_mac::Protection::None,
        response: TxResponse::Ack,
    };
    for at in 0..asked.frames {
        let number = asked.first.wrapping_add(at);
        if lay(port, (peer, station), number).is_none() {
            return Sent::Hung(settled);
        }
        let before = ends();
        if port.publish(QUEUE, &mut One(single)) != Published::Sent {
            return Sent::Hung(settled);
        }
        let Some(until) = timer.now().checked_add(BOUND) else {
            return Sent::Hung(settled);
        };
        let mut bound = core::pin::pin!(timer.wait_until(until));
        // Every entry looks at the port's facts, whatever it came for.
        let ended = poll_fn(|cx| {
            let facts = port.poll_facts(cx, timer.now());
            if facts.needs_stop.is_raised() {
                return Poll::Ready(Err(Sent::NeedsStop(settled)));
            }
            if facts.rx.is_raised() && take_round(port, Some(peer), received, timer.now()) {
                cx.waker().wake_by_ref();
            }
            if facts.tx.is_raised() {
                let by_interrupt = ends() != before;
                let mut end = Ended::Otherwise;
                let left = port.settle(|_, sent| {
                    end = ended(&sent);
                    Leaves
                });
                if left.is_some() {
                    return Poll::Ready(Ok((by_interrupt, end)));
                }
            }
            bound.as_mut().poll(cx).map(|()| Err(Sent::Hung(settled)))
        })
        .await;
        match ended {
            Err(ended) => return ended,
            Ok((by_interrupt, end)) => {
                add(match by_interrupt {
                    true => &mut settled.by_interrupt,
                    false => &mut settled.otherwise,
                });
                add(match end {
                    Ended::Acknowledged => &mut settled.acknowledged,
                    Ended::Unanswered => &mut settled.unanswered,
                    Ended::Otherwise => &mut settled.ended_otherwise,
                });
            }
        }
    }
    Sent::Sent(settled)
}

/// How `sent`, a single, ended.
fn ended<S, A, K, B, D>(sent: &ChainSent<S, A, K, B, D>) -> Ended {
    match sent {
        ChainSent::Single {
            outcome:
                TxOutcome::Ended(SingleEnd::Delivered {
                    response: SingleResponse::Ack(_),
                    ..
                }),
            ..
        } => Ended::Acknowledged,
        ChainSent::Single {
            outcome: TxOutcome::Ended(SingleEnd::AckTimeout(_)),
            ..
        } => Ended::Unanswered,
        _ => Ended::Otherwise,
    }
}

/// Lay frame `number` for `peer`: a Data frame from the DS, as its access point's. `None`: no buffer
/// is free, or it is too short.
fn lay(
    port: &mut ProbePort<'_, '_, '_>,
    (peer, station): (Peer, [u8; 6]),
    number: u16,
) -> Option<()> {
    let mut room = port.lend(QUEUE, FrontLength::ZERO).ok()?;
    let (seal, sealed) = match peer.protection {
        Protection::Open => (Seal::Open, 0),
        Protection::Sealed(_) => (Seal::Ccmp128, 0x40),
    };
    let mut frame = heapless::Vec::<u8, { HEADER + CCMP + service::BODY }>::new();
    let mut whole = frame.extend_from_slice(&[0x08, 0x02 | sealed, 0, 0]);
    for address in [peer.address.get().octets(), station, station] {
        whole = whole.and_then(|()| frame.extend_from_slice(&address));
    }
    whole = whole.and_then(|()| frame.extend_from_slice(&[0, 0]));
    if let Protection::Sealed(_) = peer.protection {
        // The packet number of a frame is its number and one: a key's first is one.
        let [low, high] = number.wrapping_add(1).to_le_bytes();
        whole = whole.and_then(|()| frame.extend_from_slice(&[low, high, 0, 0x20, 0, 0, 0, 0]));
    }
    whole
        .and_then(|()| frame.extend_from_slice(&service::body(number)))
        .ok()?;
    let length = Length::new(frame.len()).ok()?;
    let octets = room.octets().get_mut(..frame.len())?;
    for (to, from) in octets.iter_mut().zip(&frame) {
        *to = *from;
    }
    port.lay::<Station, Infallible>(room, |_, _| {
        Ok(Laying {
            seal,
            record: 0,
            length,
        })
    })
    .ok()
}
