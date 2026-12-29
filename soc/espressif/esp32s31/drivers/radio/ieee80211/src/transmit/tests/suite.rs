//! The conformance suite's transmit cases over the book and this device, on the
//! journal: what went is read where the hardware reads it, from the queue's words
//! and its chain of descriptors.

use oer_ip_espressif_wifi_mac_block::with_open;
use oer_soc_espressif_esp32s31_testing_radio::at_reset;
use std::vec::Vec;

use oer_ip_espressif_wifi_mac_block::TX_FCS_BYTES;
use oer_ip_espressif_wifi_mac_block::registers::control_n::PlcpFormat;
use oer_ip_espressif_wifi_mac_model::transmit::{Captured, Started};
use oer_portable_time_values::Duration;
use oer_portable_values_bounded::bits::{U8, U16};
use oer_protocols_ieee80211_contracts_lower_mac::{
    ByCategory, ChainKey, FrameSet, Joins, Laying, Ppdu, Publish, Published, TxPort,
};
use oer_protocols_ieee80211_testing_conformance::transmit::{
    self, Answer, Contended, Record, TxHarness, a_contention, block_ack,
};
use oer_protocols_ieee80211_wire::ccmp::CCMP_MIC_LEN;
use oer_protocols_ieee80211_wire::extensions::wmm::WmmParameterSet;
use oer_protocols_ieee80211_wire::tsf::TimeUnits;
use oer_soc_espressif_family_radio_ieee80211_transmit_book::{Book, BookPlace, Chain, Port};

use oer_protocols_ieee80211_contracts_lower_mac::Ieee80211Capabilities;

use super::*;

/// The suite's buffers: as many as its cases lay at most.
pub(crate) const FRAMES: usize = 8;

/// Every frame of a chain.
const EVERY: FrameSet = FrameSet::from_bits(u64::MAX);

pub(crate) type Queue = WmmAccessCategory;
/// The suite's book.
pub(crate) type SuiteBook<B, const PLACE: usize> =
    Book<Queue, Record, TxRoom<B, PLACE, BYTES>, TxLaid<BYTES>, FRAMES, TX_QUEUES, 4>;
pub(crate) type SuiteBookPlace<B, const PLACE: usize> =
    BookPlace<Queue, Record, TxRoom<B, PLACE, BYTES>, TxLaid<BYTES>, FRAMES, TX_QUEUES, 4>;
/// The suite's installation.
pub(crate) type SuiteInstallation<B, const PLACE: usize> = TxInstallation<B, PLACE, FRAMES, BYTES>;
type SuiteDevice<'a, 'm, M, B> =
    TxDevice<'a, 'm, M, ModelCaps, Ticking, Raised, Chain<Queue>, B, PLACE, FRAMES, BYTES>;
type SuitePort<'a, 'm, M, B> =
    Port<'a, Queue, Record, SuiteDevice<'a, 'm, M, B>, FRAMES, TX_QUEUES, 4>;

/// The octets of the buffers of [`over_the_device`].
const PLACE: usize = FRAMES * SIZE;

/// A book of `rooms`, one at each of its places, and an installation of them.
pub(crate) fn transmit_side<B: Brand<Window = DmaWindow>, const PLACE: usize>(
    arena: Arena<B, PLACE>,
    rooms: impl Iterator<Item = TxRoom<B, PLACE, BYTES>>,
    book: &mut SuiteBookPlace<B, PLACE>,
) -> (
    &mut SuiteBook<B, PLACE>,
    Occupied<'static, SuiteInstallation<B, PLACE>>,
) {
    let book = SuiteBook::place(book, CONTENDER_QUEUES);
    for (at, room) in Index::every().zip(rooms) {
        book.give(at, room);
    }
    (book, installation(arena))
}

/// The octets of the chain from the descriptor at `head`, as the hardware
/// reads them: each frame as long as its entry says, without its FCS and, of a sealed
/// one, the MIC, which the MAC writes.
pub(crate) fn chain<B: Brand<Window = DmaWindow>, const PLACE: usize>(
    installation: &SuiteInstallation<B, PLACE>,
    book: &SuiteBook<B, PLACE>,
    head: u32,
) -> Vec<Vec<u8>> {
    let first = installation
        .place_at(head)
        .expect("the queue's head is a descriptor of the installation");
    let chain = core::iter::successors(Some(first), |at| installation.next(*at));
    let mpdus: Vec<_> = chain
        .take(FRAMES + 1)
        .map(|at| {
            let room = book.memory(at).expect("a laid frame's buffer");
            let entry = room.entry().try_into().expect("an entry's octets");
            let length = WifiTxMetadataEntry::new(&entry).control().mpdu_len();
            let mpdu = &room.octets()[..usize::from(length) - TX_FCS_BYTES];
            let mic = if mpdu[1] & 0x40 == 0 { 0 } else { CCMP_MIC_LEN };
            mpdu[..mpdu.len() - mic].to_vec()
        })
        .collect();
    assert!(mpdus.len() <= FRAMES, "a chain ends");
    mpdus
}

/// What the air does with a queue's chains.
#[derive(Clone, Copy)]
enum AirDoes {
    /// Keeps them.
    Hold,
    /// Answers them, acknowledging these frames; none is no answer.
    Answers(FrameSet),
}

/// A chain that the air carries.
struct Carried {
    format: U32<3>,
    mpdus: Vec<Vec<u8>>,
}

/// What stands under the suite: a transmit side over this device.
pub(crate) trait Seat {
    /// The transmit side.
    type Port: TxPort<Queue, Record, Self::Caps, BYTES, FRAMES>;
    /// The set that its publications are checked against.
    type Caps: Ieee80211Capabilities;
    fn port(&mut self) -> &mut Self::Port;
    /// The [`chain`] at `head`.
    fn chain(&self, head: u32) -> Vec<Vec<u8>>;
    /// The radio's stop ends what is on the air.
    fn stop(&mut self);
}

/// The book and the device alone.
struct TheDevice<'a, 'm, M: RadioPlaces, B: Brand<Window = DmaWindow>> {
    port: SuitePort<'a, 'm, M, B>,
    reset: &'a ResetMac<M>,
}

impl<'a, 'm, M: RadioPlaces, B: Brand<Window = DmaWindow>> Seat for TheDevice<'a, 'm, M, B> {
    type Port = SuitePort<'a, 'm, M, B>;
    type Caps = ModelCaps;
    fn port(&mut self) -> &mut Self::Port {
        &mut self.port
    }
    fn chain(&self, head: u32) -> Vec<Vec<u8>> {
        chain(self.port.device.parts.installation, self.port.book, head)
    }
    fn stop(&mut self) {
        self.port.device.parts.air.ended_by_reset(self.reset);
    }
}

/// A transmit side under the suite. The air of a queue ends its chain as
/// soon as the port is reached again.
pub(crate) struct OverTheDevice<'a, S: Seat, A> {
    pub(crate) seat: S,
    queues: &'a MacTransmitQueues<A>,
    airs: [AirDoes; TX_QUEUES],
    /// The frames that the next aggregate's BlockAck acknowledges, if the suite
    /// named them.
    next: Option<FrameSet>,
    carried: [Option<Carried>; TX_QUEUES],
    went: Vec<Vec<Vec<u8>>>,
    contended: Vec<Contended>,
    /// The entries that the queues of the sealed chains named.
    under: Vec<MacKeyEntryIndex>,
}

/// The lifetime of `time_units`.
fn lifetime(time_units: u16) -> RemainingLifetime {
    let set = EdcaParameterSet::from_time_units(
        WmmParameterSet::WMM_DEFAULT,
        ByCategory::from_fn(|_| TimeUnits::new(time_units)),
    );
    SupportedEdca::<ModelCaps>::new(set)
        .expect("a lifetime of the contract's")
        .remaining(WmmAccessCategory::BestEffort, Duration::ZERO)
}

impl<'a, S: Seat, A> OverTheDevice<'a, S, A> {
    pub(crate) fn new(seat: S, queues: &'a MacTransmitQueues<A>) -> Self {
        Self {
            seat,
            queues,
            airs: [AirDoes::Answers(EVERY); TX_QUEUES],
            next: None,
            carried: Default::default(),
            went: Vec::new(),
            contended: Vec::new(),
            under: Vec::new(),
        }
    }

    /// Take what was started since the last call onto the air.
    fn take(&mut self) {
        for Started {
            queue,
            head,
            format,
            aifsn,
            backoff,
            timeout,
            key,
        } in self.queues.started()
        {
            let mpdus = self.seat.chain(head);
            self.queues.take_on_air(queue);
            self.went.push(mpdus.clone());
            if mpdus.iter().any(|mpdu| mpdu[1] & 0x40 != 0) {
                self.under.push(key);
            }
            self.contended.push(Contended {
                aifsn: U8::new(aifsn).expect("an AIFSN is of four bits"),
                backoff: U16::new(backoff).expect("a backoff is below 2^15"),
                lifetime: lifetime(timeout),
            });
            let before = self.carried[queue.index().get()].replace(Carried { format, mpdus });
            assert!(before.is_none(), "a queue carries one chain");
        }
    }

    /// Let each queue whose air answers end its chain.
    fn answered(&mut self) {
        self.take();
        for (at, queue) in MacTxQueueIndex::ALL.into_iter().enumerate() {
            let AirDoes::Answers(acked) = self.airs[at] else {
                continue;
            };
            let Some(Carried { format, mpdus }) = self.carried[at].take() else {
                continue;
            };
            if format == PlcpFormat::NoResponse.bits() {
                // Nothing answers such a frame: it was sent.
                self.queues.end(queue);
            } else if acked == FrameSet::EMPTY {
                let (code, detail) = status(5, 0);
                self.queues.end_with(queue, code, detail);
            } else {
                if format != PlcpFormat::AckResponse.bits() {
                    let report = block_ack(&mpdus, self.next.take().unwrap_or(acked));
                    self.queues.capture(
                        queue,
                        Captured {
                            start: report.start_sequence.get(),
                            bitmap: report.bitmap,
                        },
                    );
                }
                self.queues.end(queue);
            }
        }
    }
}

impl<S: Seat, A> TxHarness<BYTES, FRAMES> for OverTheDevice<'_, S, A> {
    type Port = S::Port;
    type Caps = S::Caps;

    fn port(&mut self) -> &mut Self::Port {
        self.answered();
        self.seat.port()
    }
    fn on_channel<R>(
        &mut self,
        call: impl for<'c> FnOnce(&mut Self::Port, &OnChannel<'c, S::Caps>) -> R,
    ) -> R {
        let port = self.port();
        minting(|on| call(port, on))
    }
    fn aggregate_rate(&self) -> PhyRate {
        burst_rate()
    }
    fn contention(&self) -> Contention<S::Caps> {
        a_contention()
    }
    fn contended(&mut self) -> Vec<Contended> {
        self.take();
        core::mem::take(&mut self.contended)
    }
    type Hardware = Index<TX_QUEUES>;
    fn hardware(&self, category: WmmAccessCategory) -> Index<TX_QUEUES> {
        *CONTENDER_QUEUES.categories.at(category)
    }
    fn hold(&mut self, category: WmmAccessCategory) {
        *CONTENDER_QUEUES
            .categories
            .at(category)
            .slot(&mut self.airs) = AirDoes::Hold;
    }
    fn answer(&mut self, category: WmmAccessCategory, answer: Answer) {
        let acked = match answer {
            Answer::Ack => EVERY,
            Answer::Nothing => FrameSet::EMPTY,
        };
        *CONTENDER_QUEUES
            .categories
            .at(category)
            .slot(&mut self.airs) = AirDoes::Answers(acked);
    }
    fn acknowledge(&mut self, frames: FrameSet) {
        self.next = Some(frames);
    }
    fn went(&mut self) -> Vec<Vec<Vec<u8>>> {
        self.take();
        core::mem::take(&mut self.went)
    }
    type Key = MacKeyEntryIndex;
    fn key(&self, key: ChainKey) -> MacKeyEntryIndex {
        entries::entry(VifRole::Station, key)
    }
    fn went_under(&mut self) -> Vec<MacKeyEntryIndex> {
        self.take();
        core::mem::take(&mut self.under)
    }
    fn chains_on(&self, hardware: Index<TX_QUEUES>) -> usize {
        let queue = hardware.read(&MacTxQueueIndex::ALL);
        usize::from(self.queues.is(queue) != QueueIs::Idle)
    }
    fn stop(&mut self) {
        self.take();
        self.seat.stop();
        self.queues.reset();
        self.carried = Default::default();
    }
}

/// `run` over the book and the device of [`FRAMES`] buffers, each category on its
/// queue.
fn over_the_device<B: Brand<Window = DmaWindow>>(
    stock: Stock<B, PLACE>,
    run: impl for<'a, 'm> FnOnce(&mut OverTheDevice<'a, TheDevice<'a, 'm, Journal<'_>, B>, FromFacts>),
) {
    let log = JournalLog::new(MacTransmitQueues::new(
        oer_soc_espressif_esp32s31_testing_models::regions::wifi_mac::REGION,
        // The device decides nothing by them.
        oer_ip_espressif_wifi_mac_model::transmit::Unrecorded::ZERO,
        FromFacts,
    ));
    let log = &log;
    with_open(
        log,
        oer_soc_espressif_esp32s31_testing_models::regions::wifi_mac::Instance,
        |mac| {
            let mut mac = mac.transmit();
            let reset = with_mac_parts(log, |MacParts { access, .. }| at_reset(access));
            let mut book = BookPlace::EMPTY;
            let (book, mut installation) =
                transmit_side(stock.arena, stock.rooms.into_iter(), &mut book);
            let mut air = MaybeUninit::uninit();
            let mut air = TxAir::build(&mut air);
            let powers = TxPowerTable::new(
                [oer_ip_espressif_wifi_mac_block::TxPowerPair {
                    primary: oer_ip_espressif_wifi_mac_block::TxPowerIndex::new(0),
                    alternate: oer_ip_espressif_wifi_mac_block::TxPowerIndex::new(0),
                }; oer_ip_espressif_wifi_mac_block::TX_POWER_ENTRY_COUNT],
            );
            let counter = Ticking::default();
            let mut raised = Raised::default();
            let mut device = TxDevice {
                mac: TxMac::Runs(&mut mac, &powers),
                parts: TxParts {
                    installation: &mut installation,
                    air: &mut air,
                    counter: &counter,
                    indication: &mut raised,
                },
                sends: PhantomData,
            };
            let seat = TheDevice {
                port: Port {
                    book,
                    device: &mut device,
                },
                reset: &reset,
            };
            run(&mut OverTheDevice::new(seat, log.answers()));
            assert_eq!(raised.0, 0, "the model does nothing that it must not");
            TxAir::retire(air, &reset);
        },
    );
}

#[test]
fn the_device_passes_the_suite() {
    over_the_device(stock!(8), |harness| transmit::every_case(harness));
}

/// A publication of the head alone.
struct Alone<'c>(OfOne<'c>);

impl<'c> Publish<'c, Record, ModelCaps> for Alone<'c> {
    fn first(
        &mut self,
        _head: &Record,
        _next: Option<&Record>,
    ) -> Option<Ppdu<OfOne<'c>, Burst<'c>>> {
        Some(Ppdu::Single(self.0))
    }
    fn joins(&mut self, _next: &Record) -> Joins {
        Joins::No
    }
    fn protection(&mut self) -> Protection {
        Protection::None
    }
    fn key(&mut self, _head: &Record) -> ChainKey {
        KEY
    }
    fn contention(&mut self) -> Contention<ModelCaps> {
        a_contention()
    }
    fn lifetime<'r>(
        &mut self,
        _head: &'r Record,
        _rest: impl Iterator<Item = &'r Record>,
    ) -> RemainingLifetime {
        lifetime(100)
    }
}

/// Voice leaves on queue zero, video on one, best effort on two and background on
/// three, each while the others are on the air.
#[test]
fn each_category_leaves_on_its_own_queue() {
    use WmmAccessCategory::{Background, BestEffort, Video, Voice};
    over_the_device(stock!(8), |harness| {
        let every = [
            (BestEffort, MacTxQueueIndex::Two),
            (Background, MacTxQueueIndex::Three),
            (Video, MacTxQueueIndex::One),
            (Voice, MacTxQueueIndex::Zero),
        ];
        for (category, _) in every {
            harness.hold(category);
        }
        for (category, queue) in every {
            let room = harness
                .port()
                .lend(category, Length::ZERO)
                .unwrap_or_else(|_| panic!("a buffer is free"));
            let laid = harness.port().lay::<Station, ()>(room, |_, _| {
                Ok(Laying {
                    seal: Seal::Open,
                    record: Record::laid(1),
                    length: Length::constant::<24>(),
                })
            });
            assert_eq!(laid, Ok(()));
            let published = harness.on_channel(|port, on| {
                let mut alone = Alone(acked(on, RATE));
                port.publish(category, &mut alone)
            });
            assert_eq!(published, Published::Sent);
            let on: Vec<_> = harness
                .queues
                .started()
                .iter()
                .map(|one| one.queue)
                .collect();
            assert_eq!(on, [queue], "{category:?}");
        }
    });
}
