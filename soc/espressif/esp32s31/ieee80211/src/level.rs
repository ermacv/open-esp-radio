//! The task of the radio's level: one installation of the port behind the other, for the program's life.

use core::convert::Infallible;
use core::mem::MaybeUninit;
use core::task::Context;

use oer_ip_espressif_wifi_mac_block::transmit::{TxInstallation, TxTable};
use oer_portable_memory_dma::arena::Arena;
use oer_portable_memory_dma::placed::Placed;
use oer_portable_memory_hand_over::AtomicWaker;
use oer_portable_memory_placement::{Ground, Uncached, pinned};
use oer_portable_time_contracts_clock::Timer;
use oer_portable_time_values::{Duration, NonZeroDuration};
use oer_protocols_ieee80211_contracts_lower_mac::{Install, PortPools};
use oer_protocols_ieee80211_core_datapath::engine::{InterfacePolicy, Lending, ReceivePolicy};
use oer_protocols_ieee80211_core_datapath::plane::BssData;
use oer_protocols_ieee80211_core_installation::keeper::Keeper;
use oer_protocols_ieee80211_core_installation::mover::Mover;
use oer_protocols_ieee80211_core_upper_mac::block_ack::BankShare;
use oer_protocols_ieee80211_core_upper_mac::protection::RtsThreshold;
use oer_protocols_ieee80211_runtime::installation::MachineOf;
use oer_protocols_ieee80211_runtime::station_alone::chains::{Counted, Hears as _};
use oer_protocols_ieee80211_runtime::station_alone::level::{self, Around, Reads, Up};
use oer_protocols_ieee80211_runtime::{radio, station};
use oer_protocols_radio_contracts_installation::branded;
use oer_protocols_radio_regulatory::Mbm;
use oer_soc_espressif_esp32s31_composition::start::SystemClock;
use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::MacSeen;
use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::life::Rights;
use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::link::PortLink;
use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::wifi::{Cold, TxSide, radio::RestParts};
use oer_soc_espressif_esp32s31_drivers_radio_session::PhyTargets;
use oer_soc_espressif_esp32s31_hal::layouts::DmaWindow;
use oer_soc_espressif_esp32s31_hal::system::cycles::CycleCounter;
use oer_soc_espressif_family_radio_ieee80211_policy::block_ack::RX_REORDER_GAP_TIMEOUT;

use crate::memory::{
    Air, BUFFERS, Buffers, Caps, CountedAnswers, Engine, Fragments, HEARD, Layout, Meta, OfRadio,
    OfStation, OfUnits, OwnFrame, PEERS, PLACE, Parts, PortOn, RECEIVE_AGREEMENTS, RingAtRest,
    RxParts, ServerAtRest, StationPort, Table, TxBook, Unit,
};
use crate::network::{Draws, Net};
use crate::numbers::{Gathering, Gathers};
use crate::parts::{self, Identity};

/// How the engine lends its buffers. A section lends half a chain: a grant is some 3 300 cycles and the
/// answer to one 6 700, so with as many answers it holds the radio's level for 0.5 ms, while the ring
/// takes 32 full frames in 2.9 ms at HT40.
const LENDING: Lending = Lending {
    section: 16,
    left_free: 4,
};

/// What the receive half goes by.
const RECEIVE: ReceivePolicy = ReceivePolicy {
    late: Duration::from_millis(20),
    first: Duration::from_millis(60),
    gap: match NonZeroDuration::new(RX_REORDER_GAP_TIMEOUT) {
        Some(gap) => gap,
        None => panic!("a missing MPDU is waited for"),
    },
    reassembly: Duration::from_millis(500),
};

/// The radio's ends of what goes between its level and the controller's task.
pub(crate) struct Lanes {
    pub(crate) radio: radio::RadioEnd<'static, OfRadio, PortOn>,
    pub(crate) station: station::RadioEnd<'static, OfStation, OwnFrame, Caps>,
    pub(crate) up: Up<'static, OfUnits, Unit, Meta, PEERS, HEARD>,
    /// Tells the controller's task.
    pub(crate) told: &'static AtomicWaker,
}

/// The end by which the level says what was counted in it.
pub(crate) struct Counts<T: Table>(pub(crate) CountedAnswers<T>);

impl<T: Table> Reads<Engine<'_, '_, '_, '_, T>, T::Heard> for Counts<T> {
    fn read(
        &mut self,
        engine: &mut Engine<'_, '_, '_, '_, T>,
        heard: &mut T::Heard,
        cx: &mut Context<'_>,
    ) {
        if self.0.poll_arrived(cx).is_ready()
            && let Some(reply) = self.0.try_next()
        {
            reply.give(Counted {
                refused: engine.interface().map(|flowing| {
                    use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::measure::take;
                    let cap = |count: u32| u16::try_from(count).unwrap_or(u16::MAX);
                    let mut told = flowing.refusals();
                    let (mean, most) = oer_protocols_bridges_ieee80211_ethernet::measure::take();
                    told.fragment = cap(take(16) / 4);
                    let _entries = take(0);
                    told.link_held = cap(take(15) / 320);
                    let _longest_entry = take(1);
                    told.unverified = cap(take(2));
                    told.no_link = cap(take(3));
                    told.foreign = cap(take(4));
                    told.duplicate = cap(take(5) / 320);
                    told.no_key = cap(take(6));
                    told.aggregated_eapol = cap(take(8));
                    told.earlier_key = cap(take(9));
                    told.own = cap(take(10));
                    told.undecapsulable = cap(take(13));
                    told.no_agreement = cap(mean);
                    told.amsdu_addresses = cap(most);
                    told
                }),
                joined: engine.interface().map(|flowing| flowing.joined_units()),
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
    pub(crate) port: Uncached<'static, Ground<PORT>>,
    pub(crate) air: &'static mut Ground<{ size_of::<Air>() }>,
    pub(crate) fragments: &'static mut Fragments,
    pub(crate) net: Net<T>,
    pub(crate) lanes: Lanes,
    pub(crate) counts: Counts<T>,
    /// This task is pended by it: of the controller's commands, and of a frame that it read.
    pub(crate) notify: T::Notify,
    pub(crate) identity: Identity,
    pub(crate) cap: Option<Mbm>,
    pub(crate) first: PortOn,
    pub(crate) cycles: CycleCounter,
    pub(crate) clock: SystemClock,
}

/// The radio's level: an installation of the port, served until the controller has it released, and then the
/// next, for good. `line` is that of the MAC's handler, closed.
///
/// **What makes an installation touches no register of the radio.** The last one's release has the MAC back at
/// the session, and the port of the next one is over the parts of a radio that rests: it reaches a register
/// behind the MAC alone, which its first start asks the session for. So it may be made while the session takes
/// the PHY down.
pub fn radio_level<T: Table, const ENGINE: usize, const PORT: usize>(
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
            (cycles, clock, ()),
            first,
        );
        let mut installation = MaybeUninit::uninit();
        let mut installation = TxInstallation::claim(&mut installation, arena, table);
        let mut draws = Draws::of(identity.seed);
        let Lanes {
            mut radio,
            mut station,
            mut up,
            told,
        } = lanes;
        loop {
            let (parts, book, installation) = (&mut *parts, &mut *book, &mut *installation);
            let (engine, air, fragments) = (&mut *engine, &mut *air, &mut *fragments);
            let (radio, station, up) = (&mut radio, &mut station, &mut up);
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
                    let mut port = StationPort::<'_, '_, '_, T>::over(Rights::new(key), tx, parts);
                    let mut engine = Engine::<'_, '_, '_, '_, T>::place(
                        engine.lay(),
                        (Gathers::SHARES, LENDING),
                        RECEIVE,
                        (
                            identity.addresses.station,
                            InterfacePolicy {
                                bss: BssData::unknown(),
                                rts: RtsThreshold::Off,
                                agreements: BankShare::new(RECEIVE_AGREEMENTS),
                                rates: (),
                            },
                        ),
                        data,
                        gate,
                        fragments,
                    );
                    let (mut machine, mut mover) = (MaybeUninit::uninit(), MaybeUninit::uninit());
                    let mut keeper = MaybeUninit::uninit();
                    let (machine, live) = MachineOf::<StationPort<'_, '_, '_, T>>::place(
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
                            station,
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
