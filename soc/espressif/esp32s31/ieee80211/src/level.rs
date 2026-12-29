//! The task of the radio's level: one installation of the port behind the other, for the program's life.

use core::convert::Infallible;
use core::mem::MaybeUninit;
use core::task::Context;

use oer_ip_espressif_wifi_mac_block::transmit::{TxInstallation, TxTable};
use oer_portable_memory_dma::arena::Arena;
use oer_portable_memory_dma::placed::Placed;
use oer_portable_memory_hand_over::{AtomicWaker, WakingSpscSender};
use oer_portable_memory_placement::{Ground, Uncached, pinned};
use oer_portable_time_contracts_clock::Timer;
use oer_portable_time_values::{Duration, NonZeroDuration};
use oer_protocols_ieee80211_contracts_lower_mac::{Install, NoBuffer, PortPools, TxPort as _};
use oer_protocols_ieee80211_core_datapath::engine::{InterfacePolicy, ReceivePolicy};
use oer_protocols_ieee80211_core_datapath::plane::BssData;
use oer_protocols_ieee80211_core_installation::keeper::Keeper;
use oer_protocols_ieee80211_core_installation::mover::Mover;
use oer_protocols_ieee80211_core_upper_mac::block_ack::BankShare;
use oer_protocols_ieee80211_core_upper_mac::protection::RtsThreshold;
use oer_protocols_ieee80211_runtime::installation::MachineOf;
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
    Air, BUFFERS, Buffers, Caps, Engine, Fragments, Layout, Meta, OfRadio, OfStation, OfUnits,
    OwnFrame, PEERS, PLACE, Parts, PortOn, RECEIVE_AGREEMENTS, RefusedAnswers, RingAtRest, RxParts,
    ServerAtRest, StationPort, Table, TxBook, UNITS, Unit,
};
use crate::network::{Draws, Net};
use crate::parts::{self, Identity};

/// The buffers that a section grants to the network at the most.
const BUDGET: u8 = 2;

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
    pub(crate) up: Up<'static, OfUnits, Unit, Meta, PEERS, UNITS>,
    pub(crate) blocks: WakingSpscSender<'static, OwnFrame, 1>,
    /// Tells the controller's task.
    pub(crate) told: &'static AtomicWaker,
}

/// The end by which the level says what its engine refused.
pub(crate) struct Refused<T: Table>(pub(crate) RefusedAnswers<T>);

impl<T: Table> Reads<Engine<'_, '_, '_, '_, T>> for Refused<T> {
    fn read(&mut self, engine: &mut Engine<'_, '_, '_, '_, T>, cx: &mut Context<'_>) {
        if self.0.poll_arrived(cx).is_ready()
            && let Some(reply) = self.0.try_next()
        {
            reply.give(engine.interface().map(|flowing| flowing.refusals()));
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
    pub(crate) refused: Refused<T>,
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
        mut refused,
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
            blocks,
            told,
        } = lanes;
        let mut blocks = blocks;
        loop {
            let (parts, book, installation) = (&mut *parts, &mut *book, &mut *installation);
            let (engine, air, fragments) = (&mut *engine, &mut *air, &mut *fragments);
            let (radio, station, up) = (&mut radio, &mut station, &mut up);
            let (net, draws, blocks) = (&mut net, &mut draws, &mut blocks);
            let (identity, notify, refused) = (&identity, &notify, &mut refused);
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
                        (
                            oer_protocols_ieee80211_core_datapath::engine::TwoShares,
                            oer_protocols_ieee80211_core_datapath::engine::Lending {
                                section: BUDGET,
                                left_free: 4,
                            },
                        ),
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
                    // Every buffer is home behind the last release, so the first look finds one.
                    let block = loop {
                        match port.lend_block() {
                            Ok(block) => break block,
                            Err(NoBuffer) => timer.wait_until(timer.now()).await,
                        }
                    };
                    blocks.ready().await.send(block);
                    let nobody = &mut ();
                    pinned!(
                        served = level::serve(
                            &mut level,
                            station,
                            &mut engine,
                            Around {
                                port: &mut port,
                                network: net,
                                events: nobody,
                                draws,
                                reads: refused,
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
