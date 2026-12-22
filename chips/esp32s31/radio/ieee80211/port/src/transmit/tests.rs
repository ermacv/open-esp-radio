//! The transmit device over the journal of register accesses, the MAC's
//! queues answered by the HAL's model of them: how an aggregate's frames are
//! linked, what a chain's end reads as, what an anomaly does, and what the MAC's reset ends.

extern crate std;

use core::mem::MaybeUninit;
use std::boxed::Box;

use oer_chips_esp32s31_hal::layouts::WifiTxMetadataEntryMut;
use oer_chips_esp32s31_hal::radio::ieee80211::dma::space::HostDma;
use oer_chips_esp32s31_hal::radio::ieee80211::dma::transmit::TxPlace;
use oer_chips_esp32s31_hal::radio::ieee80211::init::MacStopReset;
use oer_chips_esp32s31_hal::radio::ieee80211::registers::journal::with_mac;
use oer_chips_esp32s31_hal::radio::ieee80211::registers::tx::model::{MacTransmitQueues, QueueIs};
use oer_chips_esp32s31_hal::radio::ieee80211::registers::{
    MacLegacyLength, MacLegacyRate, MacLegacyTxParameters, MacLegacyTxProgram, MacLegacyTxResponse,
    MacTxControlFrame, MacTxPowerCode, MacTxProtection,
};
use oer_chips_esp32s31_hal::radio::phy::registers::journal::JournalPlacement;
use oer_chips_esp32s31_hal::radio::phy::registers::journal::RadioMemories;
use oer_chips_esp32s31_hal::system::memory::dma_static::Placed;
use oer_portable_memory::zeroed::ZeroedStatic;
use oer_portable_settle::{SettleCounter, SettleLimit};
use oer_protocols_ieee80211_contracts_port::{
    BackoffDraw, EdcaParameterSet, LowerMacCapabilities, SupportedEdca,
};
use oer_protocols_ieee80211_wire::phy::LegacyRate;
use oer_protocols_ieee80211_wire::qos::WmmAccessCategory;
use oer_tools_test_journal::{AsWritten, Direction, JournalLog, Unmarked};

/// The placement of these tests' MAC: the journal over the queues' model.
type Journal<'l> = JournalPlacement<'l, MacTransmitQueues<AsWritten>, Unmarked>;

use oer_protocols_ieee80211_contracts_port::owner::{AccessPoint, Station};

use super::*;

const COUNT: usize = 4;
const BYTES: usize = 64;

/// The chain value of these tests: a number the test chooses.
type Chain = u8;

/// The single's plan of these tests: what it solicits and its chain's
/// number, so that no two chains out have one plan.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Plan(Solicits, Chain);

/// The aggregate's plan of these tests: the least octets between two of its
/// subframes' starts and its chain's number.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Burst(MacMinimumMpduLength, Chain);

/// A legacy program at 6 Mb/s, power code 0, which keeps the queue's
/// settings and the PSDU of its last single, and those and what the device
/// counted of its last aggregate.
#[derive(Default)]
struct Program(
    core::cell::Cell<Option<(MacTxQueueSettings, usize)>>,
    core::cell::Cell<Option<(MacTxQueueSettings, TxAmpdu)>>,
);

/// The program every chain of these tests goes by.
fn program(queue: MacTxQueueSettings, length: MacLegacyLength) -> MacTxProgram {
    MacTxProgram::Legacy(MacLegacyTxProgram::new(MacLegacyTxParameters {
        control: MacTxControlFrame {
            protection: MacTxProtection::None,
            rate: MacLegacyRate::Ofdm6M,
            power_primary: MacTxPowerCode::new(0),
            power_alternate: MacTxPowerCode::new(0),
        },
        rate: MacLegacyRate::Ofdm6M,
        length,
        data_power: MacTxPowerCode::new(0),
        response: MacLegacyTxResponse::Ack,
        queue,
    }))
}

impl QueueProgram<Plan, Burst> for Program {
    fn single<const B: usize>(
        &self,
        plan: &Plan,
        frame: TxFrame<B>,
        settings: MacTxQueueSettings,
        _powers: &MacTxPowerTable,
    ) -> Programmed {
        self.0.set(Some((settings, frame.psdu.octets())));
        Programmed {
            program: program(settings, MacLegacyLength::of_psdu(frame.psdu)),
            rate: RATE,
            solicits: plan.0,
        }
    }

    fn minimum(&self, plan: &Burst) -> MacMinimumMpduLength {
        plan.0
    }

    fn aggregate(
        &self,
        _plan: &Burst,
        ampdu: TxAmpdu,
        settings: MacTxQueueSettings,
        _powers: &MacTxPowerTable,
    ) -> ProgrammedAggregate {
        self.1.set(Some((settings, ampdu)));
        ProgrammedAggregate {
            program: program(
                settings,
                MacLegacyLength::of_psdu(TxPsdu::<BYTES>::of(Length::ZERO, TxMic::None)),
            ),
            rate: RATE,
        }
    }
}

/// The rate of every chain of these tests.
const RATE: PhyRate = PhyRate::Legacy(LegacyRate::Ofdm6M);

/// The indications raised.
#[derive(Default)]
struct Raised(usize);

impl TxIndication for Raised {
    fn raise(&mut self) {
        self.0 += 1;
    }
}

/// A counter of one cycle a microsecond that moves one at every sample.
#[derive(Default)]
struct Ticking(core::cell::Cell<u32>);

impl SettleCounter for Ticking {
    fn cycles(&self, limit: SettleLimit) -> u32 {
        limit.micros()
    }
    fn sample(&self) -> u32 {
        let now = self.0.get();
        self.0.set(now.wrapping_add(1));
        now
    }
}

/// The capabilities of these tests: the chip's queue count and backoff
/// field.
struct Caps;

impl Ieee80211Capabilities for Caps {
    type SppScope = oer_protocols_ieee80211_wire::security::spp::Association;
    const CAPS: LowerMacCapabilities = LowerMacCapabilities {
        bands: oer_protocols_ieee80211_contracts_port::Band::Ghz2_4.set(),
        formats: oer_protocols_ieee80211_contracts_port::FormatWidths {
            non_ht: oer_protocols_ieee80211_contracts_port::Width::Mhz20.set(),
            ht: oer_protocols_ieee80211_contracts_port::Width::Mhz20.set(),
            he: oer_protocols_ieee80211_contracts_port::Width::Mhz20.set(),
        },
        rates: oer_protocols_ieee80211_contracts_port::RateSupport {
            dsss_cck: oer_protocols_ieee80211_contracts_port::Support::Supported,
            ofdm: oer_protocols_ieee80211_contracts_port::Support::Supported,
            ht_max_mcs: oer_protocols_ieee80211_wire::phy::HtMcs::new(7),
            he_max_mcs: oer_protocols_ieee80211_wire::phy::HeMcs::new(9),
            he_dcm: oer_protocols_ieee80211_contracts_port::Support::Unsupported,
            he_ldpc: oer_protocols_ieee80211_contracts_port::Support::Unsupported,
            spatial_streams: 1,
        },
        services: oer_protocols_ieee80211_contracts_port::HardwareService::Fcs.set(),
        tx_queues: 4,
        max_mpdu_length: 2304,
        tx_power_ceiling_min_dbm: Some(oer_protocols_ieee80211_wire::power::Dbm::new(0)),
        individual_no_ack: oer_protocols_ieee80211_contracts_port::PhyFormat::NonHt.set(),
        station_receive_filters: oer_protocols_ieee80211_contracts_port::ReceiveRule::BSS_MEMBER,
        access_point_receive_filters:
            oer_protocols_ieee80211_contracts_port::ReceiveRule::BSS_MEMBER,
        rx_block_ack_max_tid: oer_protocols_ieee80211_wire::qos::Tid::constant::<7>(),
        rx_block_ack_max_window: 64,
        rx_amsdu_in_ampdu: true,
        edca_max_aifsn: 15,
        edca_max_cw_exponent: 10,
        edca_max_txop_limit: oer_protocols_ieee80211_wire::extensions::wmm::TxopLimit::new(
            u16::MAX,
        ),
    };
}

/// The best effort's contention of the standard's defaults and its
/// lifetime, whole.
fn contention() -> (Contention<Caps>, RemainingLifetime) {
    let set = SupportedEdca::<Caps>::new(EdcaParameterSet::STANDARD_DEFAULT)
        .expect("the standard's defaults fit");
    let best_effort = WmmAccessCategory::BestEffort;
    (
        set.contention(best_effort, set.least(best_effort), BackoffDraw(0)),
        set.remaining(best_effort, oer_portable_time::Duration::from_micros(0)),
    )
}

/// What a test is lent: the model of the queues and the device's parts.
struct Bench<'a, 'm, M: MacPlacement> {
    log: &'a JournalLog<MacTransmitQueues<AsWritten>>,
    queues: &'a MacTransmitQueues<AsWritten>,
    mac: &'a mut WifiMacHal<'m, M>,
    installation: &'a mut TxInstallation<COUNT, BYTES>,
    air: &'a mut TxAir<Chain, Plan, Burst>,
    program: &'a Program,
    powers: &'a MacTxPowerTable,
    counter: &'a Ticking,
    raised: &'a mut Raised,
}

impl<'m, M: MacPlacement> Bench<'_, 'm, M> {
    /// The device, lent for one call.
    fn device(
        &mut self,
    ) -> TxDevice<'_, 'm, M, Program, Ticking, Raised, Chain, Plan, Burst, COUNT, BYTES> {
        TxDevice {
            mac: &mut *self.mac,
            installation: &mut *self.installation,
            air: &mut *self.air,
            program: self.program,
            powers: self.powers,
            counter: self.counter,
            indication: &mut *self.raised,
        }
    }

    /// Lay an MPDU of 24 octets of `byte` in `buffer` for `I` on `link`,
    /// link it as a single soliciting `solicits` and start it on
    /// `queue` as chain `chain`.
    fn send<I: InterfaceRole>(
        &mut self,
        queue: Index<TX_QUEUES>,
        buffer: Index<COUNT>,
        link: &TxLink<I>,
        solicits: Solicits,
        chain: Chain,
    ) {
        let (contention, lifetime) = contention();
        let mut device = self.device();
        let laid = lay(&mut device, buffer, link, Length::constant::<24>());
        let free = Device::<COUNT, BYTES, TX_QUEUES, Chain, Plan, Burst>::free(&mut device, queue)
            .expect("the queue is free");
        let linked = free.link_single((buffer, laid), &Plan(solicits, chain));
        linked.start(chain, contention, lifetime);
    }

    /// Lay an MPDU of each length of `frames` in its buffer for `I` on
    /// `link`, link them in that order as one aggregate of `minimum` octets
    /// at least between two subframes' starts and start it on `queue` as
    /// chain `chain`.
    fn send_aggregate<I: InterfaceRole, const F: usize>(
        &mut self,
        queue: Index<TX_QUEUES>,
        frames: [(Index<COUNT>, usize); F],
        link: &TxLink<I>,
        minimum: MacMinimumMpduLength,
        chain: Chain,
    ) {
        let mut device = self.device();
        let laid = frames.map(|(at, length)| {
            let length = Length::new(length).expect("the buffer holds it");
            (at, lay(&mut device, at, link, length))
        });
        self.start_aggregate(queue, laid, minimum, chain);
    }

    /// Link the frames laid as `frames` tells, in that order, as one
    /// aggregate and start it.
    fn start_aggregate<const F: usize>(
        &mut self,
        queue: Index<TX_QUEUES>,
        frames: [(Index<COUNT>, TxLaid<BYTES>); F],
        minimum: MacMinimumMpduLength,
        chain: Chain,
    ) {
        let (contention, lifetime) = contention();
        let mut device = self.device();
        let mut frames = frames.into_iter();
        let free = Device::<COUNT, BYTES, TX_QUEUES, Chain, Plan, Burst>::free(&mut device, queue)
            .expect("the queue is free");
        let head = frames.next().expect("a head");
        let linked = free.link_aggregate(head, frames, &Burst(minimum, chain));
        linked.start(chain, contention, lifetime);
    }

    /// `buffer`'s two counts of empty delimiters, its container's bit and
    /// the buffer it is linked to.
    fn frame(&self, buffer: Index<COUNT>) -> (u8, u8, bool, Option<Index<COUNT>>) {
        let mut entry = *self.installation.bytes(buffer).entry;
        let entry = WifiTxMetadataEntryMut::new(&mut entry);
        let delimiters = entry.delimiters();
        (
            delimiters.deli_num(),
            delimiters.cbw40_deli_num(),
            entry.control().single(),
            self.installation.next(buffer),
        )
    }

    /// How many registers have been read.
    fn reads(&self) -> usize {
        let accesses = self.log.accesses();
        accesses
            .iter()
            .filter(|access| access.direction == Direction::Read)
            .count()
    }

    /// Where `queue`'s chain stands, as the device says.
    fn air_is(&mut self, queue: Index<TX_QUEUES>) -> AirIs<Chain> {
        let device = self.device();
        Device::<COUNT, BYTES, TX_QUEUES, Chain, Plan, Burst>::air_is(&device, queue)
    }

    /// Settle a chain that ended: it comes back with the plan it went with.
    fn end(&mut self) -> Ending {
        let mut device = self.device();
        let Some(ended) = Device::<COUNT, BYTES, TX_QUEUES, Chain, Plan, Burst>::ended(&mut device)
        else {
            return Ending::Nothing;
        };
        let Some(Settled { chain, sent, .. }) = ended.settle() else {
            return Ending::Unsettled;
        };
        match sent {
            Sent::Single { plan, outcome } => {
                assert_eq!(plan.1, chain, "the plan is its own chain's");
                Ending::Settled(chain, outcome)
            }
            Sent::Aggregate { plan, outcome } => {
                assert_eq!(plan.1, chain, "the plan is its own chain's");
                Ending::Aggregate(chain, outcome)
            }
        }
    }
}

/// What asking a queue's end found.
#[derive(Debug, Eq, PartialEq)]
enum Ending {
    /// No end to settle.
    Nothing,
    Unsettled,
    Settled(Chain, TxSingleOutcome),
    Aggregate(Chain, TxAggregateOutcome),
}

/// Lay an MPDU of `length` octets in `buffer` on `link`.
fn lay<M: MacPlacement, I: InterfaceRole>(
    device: &mut TxDevice<'_, '_, M, Program, Ticking, Raised, Chain, Plan, Burst, COUNT, BYTES>,
    buffer: Index<COUNT>,
    link: &TxLink<I>,
    length: Length<BYTES>,
) -> TxLaid<BYTES> {
    Device::<COUNT, BYTES, TX_QUEUES, Chain, Plan, Burst>::lay(device, buffer, link, |bytes| {
        bytes.fill(0x5a);
        length
    })
}

/// `run` over a bench: the MAC opened on the journal, an installation of
/// four buffers, the device's place built from the opening's rights. The
/// place is retired at the MAC's reset after `run`.
fn bench<R>(run: impl FnOnce(&mut Bench<'_, '_, Journal<'_>>) -> R) -> R {
    let mut log = JournalLog::new(MacTransmitQueues::new(AsWritten));
    let memories = RadioMemories::new(&mut log, 0);
    let log = &log;
    with_mac(log, memories, |registers| {
        let mut mac = WifiMacHal::over(registers);
        let rights = TxQueues::for_host_model();
        let place: &'static ZeroedStatic<TxPlace<COUNT, BYTES>> =
            Box::leak(Box::new(ZeroedStatic::new()));
        let place = Placed::host(place.try_take().expect("the first take"));
        let into: &'static mut MaybeUninit<TxInstallation<COUNT, BYTES>> =
            Box::leak(Box::new(MaybeUninit::uninit()));
        let Ok(mut installation) = TxInstallation::claim::<HostDma>(into, place) else {
            panic!("placed")
        };
        let mut place = MaybeUninit::uninit();
        let mut air = TxAir::build(&mut place, rights);
        let powers = MacTxPowerTable::new(
            [oer_chips_esp32s31_hal::radio::ieee80211::registers::MacTxPowerPair {
                primary: 0,
                alternate: 0,
            };
                oer_chips_esp32s31_hal::radio::ieee80211::registers::MAC_TX_POWER_RATE_COUNT],
        );
        let counter = Ticking::default();
        let program = Program::default();
        let mut raised = Raised::default();
        let result = run(&mut Bench {
            log,
            queues: log.answers(),
            mac: &mut mac,
            installation: &mut installation,
            air: &mut air,
            program: &program,
            powers: &powers,
            counter: &counter,
            raised: &mut raised,
        });
        TxAir::retire(air, MacStopReset::for_host_model().transmit);
        result
    })
    .expect("each memory holds its block's window")
}

const QUEUE: Index<TX_QUEUES> = Index::constant::<0>();
const FIRST: Index<COUNT> = Index::constant::<0>();

/// The model's name of [`QUEUE`].
const MODEL_QUEUE: MacTxQueueIndex = MacTxQueueIndex::Zero;

#[test]
fn an_acked_single_is_delivered_once_at_its_programs_rate_and_frees_its_queue() {
    bench(|bench| {
        bench.send::<Station>(QUEUE, FIRST, &TxLink::OPEN, Solicits::Ack, 7);
        assert_eq!(bench.queues.is(MODEL_QUEUE), QueueIs::Published);
        assert_eq!(bench.air_is(QUEUE), AirIs::Sending(7));
        assert_eq!(bench.end(), Ending::Nothing, "no completion, no edge");
        bench.queues.take_on_air(MODEL_QUEUE);
        bench.queues.end(MODEL_QUEUE);
        let Ending::Settled(7, outcome) = bench.end() else {
            panic!("the chain settles")
        };
        let TxOutcome::Ended(SingleEnd::Delivered { air, response }) = outcome else {
            panic!("delivered: {outcome:?}")
        };
        assert_eq!(air.transmissions.get(), 1);
        assert_eq!(air.rate, PhyRate::Legacy(LegacyRate::Ofdm6M));
        assert!(matches!(response, SingleResponse::Ack(_)));
        assert_eq!(bench.queues.is(MODEL_QUEUE), QueueIs::Idle, "detached");
        assert_eq!(bench.air_is(QUEUE), AirIs::Free);
        assert_eq!(bench.raised.0, 0);
    });
}

/// Whether an ACK answered.
fn is_acked(outcome: TxSingleOutcome) -> bool {
    matches!(
        outcome,
        TxOutcome::Ended(SingleEnd::Delivered {
            response: SingleResponse::Ack(_),
            ..
        })
    )
}

/// Asked with chains out on all four queues and none ended, the device reads
/// two words, one of the completions and one of the timeouts; with no chain
/// out it reads none.
#[test]
fn asking_what_ended_reads_two_words_for_all_the_queues() {
    bench(|bench| {
        let before = bench.reads();
        assert_eq!(bench.end(), Ending::Nothing);
        assert_eq!(bench.reads(), before, "no chain out: the MAC is not asked");
        for (chain, queue) in (0..).zip(Index::<TX_QUEUES>::every()) {
            let buffer = queue.read(&Index::<COUNT>::every());
            bench.send::<Station>(queue, buffer, &TxLink::OPEN, Solicits::Ack, chain);
        }
        let before = bench.reads();
        assert_eq!(bench.end(), Ending::Nothing);
        assert_eq!(bench.reads() - before, 2);
    });
}

/// Three chains whose ends are up at once, the first an anomaly: it settles
/// nothing, and the calls after it answer the others, a completion and a
/// timeout.
#[test]
fn an_anomaly_does_not_hide_the_other_queues_ends() {
    bench(|bench| {
        let queues = [QUEUE, Index::constant::<1>(), Index::constant::<2>()];
        for (chain, queue) in (0..).zip(queues) {
            let buffer = queue.read(&Index::<COUNT>::every());
            bench.send::<Station>(queue, buffer, &TxLink::OPEN, Solicits::Ack, chain);
        }
        let refused = status(4, 16);
        bench.queues.take_on_air(MODEL_QUEUE);
        bench.queues.end_with(MODEL_QUEUE, refused.0, refused.1);
        bench.queues.take_on_air(MacTxQueueIndex::One);
        bench.queues.end(MacTxQueueIndex::One);
        bench.queues.time_out(MacTxQueueIndex::Two);
        assert_eq!(bench.end(), Ending::Unsettled);
        let Ending::Settled(1, outcome) = bench.end() else {
            panic!("the second queue's completion")
        };
        assert!(is_acked(outcome));
        assert_eq!(bench.raised.0, 1);
        assert_eq!(
            bench.end(),
            Ending::Settled(2, TxOutcome::Ended(SingleEnd::ContentionLimit(None)))
        );
        assert_eq!(bench.end(), Ending::Nothing, "the first is held");
    });
}

/// A view of an end let go loses no completion: the MAC holds the end
/// until its settlement takes it.
#[test]
fn an_end_read_and_not_settled_is_given_again() {
    bench(|bench| {
        bench.send::<Station>(QUEUE, FIRST, &TxLink::OPEN, Solicits::Ack, 8);
        bench.queues.take_on_air(MODEL_QUEUE);
        bench.queues.end(MODEL_QUEUE);
        for _ in 0..2 {
            let mut device = bench.device();
            assert!(
                Device::<COUNT, BYTES, TX_QUEUES, Chain, Plan, Burst>::ended(&mut device).is_some()
            );
        }
        assert_eq!(bench.air_is(QUEUE), AirIs::Sending(8));
        assert!(matches!(bench.end(), Ending::Settled(8, _)));
        assert_eq!(bench.end(), Ending::Nothing, "settled once");
    });
}

#[test]
fn a_frame_soliciting_nothing_is_delivered_unsolicited() {
    bench(|bench| {
        bench.send::<AccessPoint>(QUEUE, FIRST, &TxLink::OPEN, Solicits::Nothing, 1);
        bench.queues.take_on_air(MODEL_QUEUE);
        bench.queues.end(MODEL_QUEUE);
        let Ending::Settled(1, outcome) = bench.end() else {
            panic!("settles")
        };
        assert!(matches!(
            outcome,
            TxOutcome::Ended(SingleEnd::Delivered {
                response: SingleResponse::Unsolicited,
                ..
            })
        ));
    });
}

/// The status and detail of a completion, as the model takes them.
fn status(status: u32, detail: u32) -> (U32<4>, U32<8>) {
    (U32::field::<0>(status), U32::field::<0>(detail))
}

/// The outcome of a single whose completion carries `status` and `detail`.
fn ended_with(code: (U32<4>, U32<8>)) -> (Ending, usize) {
    bench(|bench| {
        bench.send::<Station>(QUEUE, FIRST, &TxLink::CCMP128, Solicits::Ack, 3);
        bench.queues.take_on_air(MODEL_QUEUE);
        bench.queues.end_with(MODEL_QUEUE, code.0, code.1);
        (bench.end(), bench.raised.0)
    })
}

#[test]
fn each_completion_reads_as_its_dictionarys_end() {
    let ack_timeout = TxOutcome::Ended(SingleEnd::AckTimeout(AirTaken {
        transmissions: NonZeroU16::MIN,
        rate: PhyRate::Legacy(LegacyRate::Ofdm6M),
    }));
    let collision = TxOutcome::Ended(SingleEnd::ContentionLimit(None));
    let cts = TxOutcome::Ended(SingleEnd::CtsTimeout(None));
    let key = TxOutcome::Indeterminate(IndeterminateCause::KeyRefused);
    let cut = TxOutcome::Indeterminate(IndeterminateCause::Aborted);
    let cases = [
        ("ACK timeout", status(5, 0), ack_timeout),
        ("CTS timeout", status(2, 0), cts),
        ("RTS error, collision", status(1, 1), collision),
        ("RTS error, key", status(1, 0xc0), key),
        ("TX error 0: CTS timeout", status(4, 0), cts),
        ("TX error 1: collision", status(4, 1), collision),
        ("TX error 2: ACK timeout", status(4, 2), ack_timeout),
        ("TX error 3: collision", status(4, 3), collision),
        ("TX error 4: cut by the stop", status(4, 4), cut),
        ("TX error 5: collision", status(4, 5), collision),
        ("TX error 0xc0: key", status(4, 0xc0), key),
        (
            "TX error unnamed: ACK timeout",
            status(4, 0x77),
            ack_timeout,
        ),
    ];
    for (name, code, expected) in cases {
        let (ending, raised) = ended_with(code);
        let Ending::Settled(3, outcome) = ending else {
            panic!("{name}: settles, found {ending:?}")
        };
        assert_eq!(outcome, expected, "{name}");
        assert_eq!(raised, 0, "{name}: no indication");
    }
}

#[test]
fn what_the_hardware_must_not_give_raises_one_indication_and_holds_the_chain() {
    for (name, code) in [
        ("status 3", status(3, 0)),
        ("status 6", status(6, 0)),
        ("TX error 16: refused before the air", status(4, 16)),
        ("TX error 24: refused before the air", status(4, 24)),
        ("RTS error, unnamed", status(1, 0x40)),
    ] {
        bench(|bench| {
            bench.send::<Station>(QUEUE, FIRST, &TxLink::CCMP128, Solicits::Ack, 9);
            bench.queues.take_on_air(MODEL_QUEUE);
            bench.queues.end_with(MODEL_QUEUE, code.0, code.1);
            assert_eq!(bench.end(), Ending::Unsettled, "{name}: nothing settles");
            assert_eq!(bench.raised.0, 1, "{name}: one indication");
            assert_eq!(
                bench.air_is(QUEUE),
                AirIs::Sending(9),
                "{name}: the chain is held"
            );
            assert!(
                matches!(
                    bench.air.anomaly(),
                    Some(TxAnomalyRecord {
                        queue: QUEUE,
                        observed: TxAnomaly::Completion(_),
                    })
                ),
                "{name}: the diagnostic"
            );
            assert_eq!(bench.end(), Ending::Nothing, "{name}: still nothing");
            assert_eq!(bench.raised.0, 1, "{name}: raised once");
            // The MAC's reset ends it aborted.
            bench
                .air
                .ended_by_reset(&MacStopReset::for_host_model().transmit);
            let Ending::Settled(9, outcome) = bench.end() else {
                panic!("{name}: the reset's end settles")
            };
            assert_eq!(
                outcome,
                TxOutcome::Indeterminate(IndeterminateCause::Aborted),
                "{name}"
            );
            assert!(bench.air.anomaly().is_some(), "{name}: the record stays");
        });
    }
}

/// The diagnostic keeps the last anomaly with its queue; the queue of the
/// earlier one still holds its chain.
#[test]
fn the_diagnostic_is_the_last_anomaly_and_decides_nothing() {
    bench(|bench| {
        let second = Index::<TX_QUEUES>::constant::<1>();
        assert_eq!(bench.air.anomaly(), None);
        bench.send::<Station>(QUEUE, FIRST, &TxLink::OPEN, Solicits::Ack, 1);
        bench.send::<Station>(
            second,
            Index::constant::<1>(),
            &TxLink::OPEN,
            Solicits::Ack,
            2,
        );
        let refused = status(4, 16);
        bench.queues.take_on_air(MODEL_QUEUE);
        bench.queues.end_with(MODEL_QUEUE, refused.0, refused.1);
        assert_eq!(bench.end(), Ending::Unsettled);
        assert_eq!(bench.air.anomaly().unwrap().queue, QUEUE);
        bench.queues.take_on_air(MacTxQueueIndex::One);
        bench.queues.end(MacTxQueueIndex::One);
        bench.queues.stick(MacTxQueueIndex::One);
        assert_eq!(bench.end(), Ending::Unsettled);
        assert_eq!(
            bench.air.anomaly(),
            Some(TxAnomalyRecord {
                queue: second,
                observed: TxAnomaly::DetachStuck,
            })
        );
        assert_eq!(bench.end(), Ending::Nothing, "the first is still held");
        assert_eq!(bench.raised.0, 2, "one indication each");
    });
}

#[test]
fn a_block_ack_completion_without_its_bit_reads_as_no_block_ack() {
    let snr = MacAckSnr::from_bits_model(27);
    let tx = MacTxCompletionObservation::new_model(
        MacTxCompletionStatus::Named(TxCompletionStatus::Success),
        0,
    )
    .with_ack_snr_model(snr);
    assert_eq!(read(&tx), Read::End(EndIs::Sent));
    let rate = PhyRate::Legacy(LegacyRate::Ofdm6M);
    let end = |received| {
        let block_ack = MacHtAmpduCompletionObservation::new_model(tx, 0, 0, 0b1, received);
        outcome(EndIs::Sent, answered(&block_ack), rate)
    };
    assert_eq!(
        end(false),
        TxOutcome::Ended(SingleEnd::AckTimeout(once(rate))),
        "the words without their bit name no BlockAck"
    );
    assert_eq!(
        end(true),
        TxOutcome::Ended(SingleEnd::Delivered {
            air: once(rate),
            response: SingleResponse::BlockAck {
                report: BlockAckReport::new(SequenceNumber::ZERO, 0b1),
                ack: snr,
            },
        }),
        "with the bit, the BlockAck"
    );
}

#[test]
fn a_timeout_edge_before_the_air_took_the_chain_ends_it_kept_by_contention() {
    bench(|bench| {
        bench.send::<Station>(QUEUE, FIRST, &TxLink::OPEN, Solicits::Ack, 4);
        bench.queues.time_out(MODEL_QUEUE);
        let Ending::Settled(4, outcome) = bench.end() else {
            panic!("the abort ends it")
        };
        assert_eq!(outcome, TxOutcome::Ended(SingleEnd::ContentionLimit(None)));
        assert_eq!(bench.queues.is(MODEL_QUEUE), QueueIs::Idle, "disabled");
        assert_eq!(bench.raised.0, 0);
    });
}

#[test]
fn a_timed_out_chain_settles_without_a_detach_after_its_abort() {
    bench(|bench| {
        bench.send::<Station>(QUEUE, FIRST, &TxLink::OPEN, Solicits::Ack, 4);
        let before = bench.queues.disables(MODEL_QUEUE);
        bench.queues.time_out(MODEL_QUEUE);
        assert!(matches!(
            bench.end(),
            Ending::Settled(4, TxOutcome::Ended(SingleEnd::ContentionLimit(None)))
        ));
        assert_eq!(
            bench.queues.disables(MODEL_QUEUE) - before,
            1,
            "the abort's disable alone: the settlement detaches nothing"
        );
        // A completed chain is detached at its settlement: one disable.
        bench.send::<Station>(QUEUE, FIRST, &TxLink::OPEN, Solicits::Ack, 5);
        let before = bench.queues.disables(MODEL_QUEUE);
        bench.queues.take_on_air(MODEL_QUEUE);
        bench.queues.end(MODEL_QUEUE);
        assert!(matches!(bench.end(), Ending::Settled(5, _)));
        assert_eq!(bench.queues.disables(MODEL_QUEUE) - before, 1, "the detach");
    });
}

#[test]
fn a_timeout_edge_once_the_air_took_the_chain_leaves_it_to_its_completion() {
    bench(|bench| {
        bench.send::<Station>(QUEUE, FIRST, &TxLink::OPEN, Solicits::Ack, 5);
        bench.queues.take_on_air(MODEL_QUEUE);
        bench.queues.time_out(MODEL_QUEUE);
        assert_eq!(bench.end(), Ending::Unsettled, "on the air");
        assert_eq!(bench.end(), Ending::Nothing, "its edge is acknowledged");
        assert_eq!(bench.air_is(QUEUE), AirIs::Sending(5));
        bench.queues.end(MODEL_QUEUE);
        let Ending::Settled(5, outcome) = bench.end() else {
            panic!("its completion ends it")
        };
        assert!(is_acked(outcome));
    });
}

#[test]
fn a_detach_that_leaves_the_queue_enabled_raises_one_indication_and_holds_the_chain() {
    bench(|bench| {
        bench.send::<Station>(QUEUE, FIRST, &TxLink::OPEN, Solicits::Ack, 6);
        bench.queues.take_on_air(MODEL_QUEUE);
        bench.queues.end(MODEL_QUEUE);
        bench.queues.stick(MODEL_QUEUE);
        assert_eq!(bench.end(), Ending::Unsettled);
        assert_eq!(bench.raised.0, 1);
        assert_eq!(
            bench.air.anomaly(),
            Some(TxAnomalyRecord {
                queue: QUEUE,
                observed: TxAnomaly::DetachStuck,
            })
        );
        assert_eq!(bench.air_is(QUEUE), AirIs::Sending(6));
        bench
            .air
            .ended_by_reset(&MacStopReset::for_host_model().transmit);
        assert_eq!(bench.air_is(QUEUE), AirIs::Ended(6));
        let Ending::Settled(6, outcome) = bench.end() else {
            panic!("the reset lets it go")
        };
        assert!(is_acked(outcome), "the end observed before it stuck stays");
    });
}

#[test]
fn the_reset_ends_every_chain_not_settled_aborted() {
    bench(|bench| {
        let second = Index::<TX_QUEUES>::constant::<1>();
        bench.send::<Station>(QUEUE, FIRST, &TxLink::OPEN, Solicits::Ack, 1);
        bench.send::<Station>(
            second,
            Index::constant::<1>(),
            &TxLink::OPEN,
            Solicits::Ack,
            2,
        );
        bench.queues.take_on_air(MacTxQueueIndex::One);
        bench.queues.end(MacTxQueueIndex::One);
        // The second's end is seen and not settled: the MAC alone holds it,
        // and its reset clears it.
        {
            let mut device = bench.device();
            assert!(
                Device::<COUNT, BYTES, TX_QUEUES, Chain, Plan, Burst>::ended(&mut device).is_some()
            );
        }
        bench
            .air
            .ended_by_reset(&MacStopReset::for_host_model().transmit);
        assert_eq!(bench.air_is(QUEUE), AirIs::Ended(1));
        assert_eq!(bench.air_is(second), AirIs::Ended(2));
        let Ending::Settled(1, first) = bench.end() else {
            panic!("settles")
        };
        assert_eq!(first, TxOutcome::Indeterminate(IndeterminateCause::Aborted));
        let Ending::Settled(2, second) = bench.end() else {
            panic!("settles")
        };
        assert_eq!(
            second,
            TxOutcome::Indeterminate(IndeterminateCause::Aborted)
        );
    });
}

#[test]
fn a_start_gives_its_program_the_heads_interface_key_entry_zero_and_the_publications_values() {
    let (contention, lifetime) = contention();
    let expected = |interface| MacTxQueueSettings {
        timeout: MacTxTimeout::time_units(lifetime.time_units()),
        scheduler_priority: MacPti::from_bits(U32::constant::<1>()),
        packet_priority: MacPti::from_bits(U32::constant::<1>()),
        priority_count: MacTxPtiCount::from_bits(U32::constant::<1>()),
        aifsn: MacAifsn::slots(contention.aifsn),
        backoff: MacBackoff::slots(contention.backoff.field::<{ MacBackoff::WIDTH }>()),
        interface,
        key: MacTxKey::entry(MacKeyEntryIndex::ZERO),
    };
    bench(|bench| {
        bench.send::<AccessPoint>(QUEUE, FIRST, &TxLink::CCMP128, Solicits::Ack, 1);
        assert_eq!(
            bench.program.0.get(),
            // 24 octets, the MIC's eight and the FCS's four.
            Some((expected(MacInterface::AccessPoint), 36))
        );
        let second = Index::<TX_QUEUES>::constant::<1>();
        bench.send::<Station>(
            second,
            Index::constant::<1>(),
            &TxLink::OPEN,
            Solicits::Ack,
            2,
        );
        assert_eq!(
            bench.program.0.get(),
            Some((expected(MacInterface::Station), 28))
        );
    });
}

/// The minimum of the aggregates below.
const MINIMUM: MacMinimumMpduLength =
    MacMinimumMpduLength::octets(oer_portable_bounded::bits::U32::constant::<60>());

/// Three frames in buffers of no order. The first, 34 octets with its FCS,
/// takes 40 with its delimiter and padding and so five empty delimiters; the
/// second, 61, passes the minimum; the last takes nothing after it. The
/// program is told the sum, 60 + 68 + 32, the frames, and the minimum the
/// delimiters were counted with.
#[test]
fn an_aggregate_is_linked_in_the_books_order_and_told_whole_to_its_program() {
    bench(|bench| {
        let [a, b, c] = [2, 0, 3].map(|at| Index::<COUNT>::new(at).expect("a buffer"));
        bench.send_aggregate::<AccessPoint, 3>(
            QUEUE,
            [(a, 30), (b, 57), (c, 24)],
            &TxLink::OPEN,
            MINIMUM,
            9,
        );
        assert_eq!(bench.frame(a), (5, 5, false, Some(b)));
        assert_eq!(bench.frame(b), (0, 0, false, Some(c)));
        assert_eq!(bench.frame(c), (0, 0, false, None));
        let (settings, ampdu) = bench.program.1.get().expect("an aggregate's program");
        assert_eq!(settings.interface, MacInterface::AccessPoint);
        assert_eq!(
            (ampdu.length.get(), ampdu.count.get(), ampdu.minimum),
            (160, 3, MINIMUM)
        );
        assert_eq!(bench.program.0.get(), None, "no single's program");
        assert_eq!(bench.queues.is(MODEL_QUEUE), QueueIs::Published);
        assert_eq!(bench.queues.publications(MODEL_QUEUE), 1);
        assert_eq!(bench.air_is(QUEUE), AirIs::Sending(9));
    });
}

/// A protected frame's MIC is in its subframe: 24 octets, the MIC's eight
/// and the FCS's four, forty with the delimiter.
#[test]
fn an_aggregates_length_holds_the_mic_the_mac_appends() {
    bench(|bench| {
        let second = Index::constant::<1>();
        bench.send_aggregate::<Station, 2>(
            QUEUE,
            [(FIRST, 24), (second, 24)],
            &TxLink::CCMP128,
            MacMinimumMpduLength::octets(U32::ZERO),
            1,
        );
        let (_, ampdu) = bench.program.1.get().expect("an aggregate's program");
        assert_eq!((ampdu.length.get(), ampdu.count.get()), (80, 2));
        assert_eq!(bench.frame(FIRST), (0, 0, false, Some(second)));
    });
}

/// Frames that go again without a lay between are linked anew: nothing of
/// the chain they went in is left in an entry or a link word, whether a
/// frame becomes the last of an aggregate or goes alone.
#[test]
fn a_kept_frame_is_linked_anew_without_the_delimiters_and_the_link_it_had() {
    bench(|bench| {
        let second = Index::constant::<1>();
        let laid = {
            let mut device = bench.device();
            [FIRST, second].map(|at| {
                let length = Length::constant::<24>();
                (at, lay(&mut device, at, &TxLink::<Station>::OPEN, length))
            })
        };
        let end = |bench: &mut Bench<'_, '_, _>, chain| {
            bench.queues.take_on_air(MODEL_QUEUE);
            bench.queues.end(MODEL_QUEUE);
            assert!(matches!(bench.end(), Ending::Aggregate(ended, _) if ended == chain));
        };
        bench.start_aggregate(QUEUE, laid, MINIMUM, 1);
        assert_eq!(bench.frame(FIRST), (7, 7, false, Some(second)));
        assert_eq!(bench.frame(second), (0, 0, false, None));
        end(bench, 1);

        let [first, last] = laid;
        bench.start_aggregate(QUEUE, [last, first], MINIMUM, 2);
        assert_eq!(bench.frame(second), (7, 7, false, Some(FIRST)));
        assert_eq!(bench.frame(FIRST), (0, 0, false, None));
        end(bench, 2);

        let (contention, lifetime) = contention();
        let mut device = bench.device();
        let free = Device::<COUNT, BYTES, TX_QUEUES, Chain, Plan, Burst>::free(&mut device, QUEUE)
            .expect("the queue is free");
        free.link_single(last, &Plan(Solicits::Ack, 3))
            .start(3, contention, lifetime);
        assert_eq!(bench.frame(second), (0, 0, false, None));
    });
}

/// An aggregate's ends through the queue: a completion no BlockAck answered,
/// a timeout edge before the air took it, an anomaly the reset ends.
#[test]
fn an_aggregate_ends_as_its_queue_says() {
    bench(|bench| {
        let frames = [(FIRST, 24), (Index::constant::<1>(), 24)];
        let send = |bench: &mut Bench<'_, '_, _>, chain| {
            bench.send_aggregate::<Station, 2>(QUEUE, frames, &TxLink::OPEN, MINIMUM, chain);
        };
        send(bench, 1);
        bench.queues.take_on_air(MODEL_QUEUE);
        bench.queues.end(MODEL_QUEUE);
        assert_eq!(
            bench.end(),
            Ending::Aggregate(1, TxOutcome::Ended(AggregateEnd::AckTimeout(once(RATE))))
        );
        assert_eq!(bench.air_is(QUEUE), AirIs::Free);

        send(bench, 2);
        bench.queues.time_out(MODEL_QUEUE);
        assert_eq!(
            bench.end(),
            Ending::Aggregate(2, TxOutcome::Ended(AggregateEnd::ContentionLimit(None)))
        );
        assert_eq!(bench.air_is(QUEUE), AirIs::Free);

        send(bench, 3);
        let refused = status(4, 16);
        bench.queues.take_on_air(MODEL_QUEUE);
        bench.queues.end_with(MODEL_QUEUE, refused.0, refused.1);
        assert_eq!(bench.end(), Ending::Unsettled);
        assert_eq!(bench.raised.0, 1);
        bench
            .air
            .ended_by_reset(&MacStopReset::for_host_model().transmit);
        assert_eq!(
            bench.end(),
            Ending::Aggregate(3, TxOutcome::Indeterminate(IndeterminateCause::Aborted))
        );
    });
}

/// Every kind of end reads as an aggregate's; only a chain that went out and
/// whose BlockAck's bit is set is delivered, with its window.
#[test]
fn an_aggregate_is_delivered_by_its_block_ack_alone() {
    let snr = MacAckSnr::from_bits_model(27);
    let tx = MacTxCompletionObservation::new_model(
        MacTxCompletionStatus::Named(TxCompletionStatus::Success),
        0,
    )
    .with_ack_snr_model(snr);
    let end = |is, received| {
        let block_ack = MacHtAmpduCompletionObservation::new_model(tx, 0, 4_093, 0b1011, received);
        aggregate_outcome(is, &block_ack, RATE)
    };
    let lost = TxOutcome::Ended(AggregateEnd::AckTimeout(once(RATE)));
    assert_eq!(
        end(EndIs::Sent, true),
        TxOutcome::Ended(AggregateEnd::Delivered {
            air: once(RATE),
            report: BlockAckReport::new(
                SequenceNumber::new(4_093).expect("a sequence number"),
                0b1011
            ),
            ack: snr,
        })
    );
    assert_eq!(end(EndIs::Sent, false), lost);
    assert_eq!(end(EndIs::AckTimeout, true), lost);
    assert_eq!(
        end(EndIs::CtsTimeout, true),
        TxOutcome::Ended(AggregateEnd::CtsTimeout(None))
    );
    assert_eq!(
        end(EndIs::NotSent, true),
        TxOutcome::Ended(AggregateEnd::ContentionLimit(None))
    );
    assert_eq!(
        end(EndIs::KeyRefused, true),
        TxOutcome::Indeterminate(IndeterminateCause::KeyRefused)
    );
    assert_eq!(
        end(EndIs::Aborted, true),
        TxOutcome::Indeterminate(IndeterminateCause::Aborted)
    );
}
