//! The transmit side's cases: the calls of [`TxPort`] over any port
//! that implements them, a model's or the book over a device's model.
//!
//! A case lays frames whose record is a tag the case chooses and the
//! attempts its settlements wrote ([`Record`]), publishes them as its own
//! publication decides, and reads what went on the air and what each
//! settlement asks, against what it laid.

use std::vec::Vec;

use oer_portable_values_bounded::bits::{U8, U16};
use oer_portable_values_bounded::{Index, Length};
use oer_protocols_ieee80211_contracts_lower_mac as port;
use oer_protocols_ieee80211_contracts_lower_mac::{
    AggregateEnd, BackoffDraw, BlockAckReport, ChainKey, Contention, Delivery, EdcaParameterSet,
    FrameRoom, FrameSet, FrontLength, GroupAt, HardwareIs, Ieee80211Capabilities,
    IndeterminateCause, Joins, Laying, LayingBlock, NoBuffer, NotLaid, PairwiseAt, Ppdu, Prepared,
    Publish, Published, QueueNow, RemainingLifetime, Seal, Sent, Settlement, SingleEnd,
    SingleResponse, Start, Station, SupportedEdca, TxContender, TxOutcome, TxPort, TxTypes,
};
use oer_protocols_ieee80211_contracts_lower_mac::{
    AggregatePpdu, OnChannel, PhyRate, Protection, Single, SingleAt, SinglePpdu,
};
use oer_protocols_ieee80211_wire::block_ack::frame::{
    encode_block_ack_request, parse_compressed_block_ack_request,
};
use oer_protocols_ieee80211_wire::frame::{sequence_control, write_sequence_control};
use oer_protocols_ieee80211_wire::he::BssColor;
use oer_protocols_ieee80211_wire::ht::MinimumMpduStartSpacing;
use oer_protocols_ieee80211_wire::phy::LegacyRate;
use oer_protocols_ieee80211_wire::qos::WmmAccessCategory;
use oer_protocols_ieee80211_wire::sequence::SequenceNumber;

/// The record of a frame the suite lays: the case's tag and the attempts
/// the settlements wrote while it was kept.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Record {
    /// The case's tag.
    pub tag: u8,
    /// The settlements that kept it.
    pub attempts: u8,
}

impl Record {
    /// The record of a frame laid with `tag`, before any settlement.
    pub const fn laid(tag: u8) -> Self {
        Self { tag, attempts: 0 }
    }
}

/// A port's transmit side under the suite, with the levers of its
/// hardware: the records are the suite's.
pub trait TxHarness<const BYTES: usize, const FRAMES: usize> {
    /// The port, of `FRAMES` buffers.
    type Port: TxPort<WmmAccessCategory, Record, Self::Caps, BYTES, FRAMES>;
    /// The port's capabilities.
    type Caps: Ieee80211Capabilities;

    /// The port.
    fn port(&mut self) -> &mut Self::Port;
    /// Run `call` over the port with the mint of its channel.
    fn on_channel<R>(
        &mut self,
        call: impl for<'c> FnOnce(&mut Self::Port, &OnChannel<'c, Self::Caps>) -> R,
    ) -> R;
    /// The rate the aggregates go at: one the port aggregates at on its channel.
    fn aggregate_rate(&self) -> PhyRate;
    /// A contention a publication gives the port.
    fn contention(&self) -> Contention<Self::Caps>;
    /// The contentions the chains started with since the last call, in
    /// their order.
    fn contended(&mut self) -> Vec<Contended>;
    /// A hardware queue.
    type Hardware: Copy + Eq;
    /// The hardware queue of `category`.
    fn hardware(&self, category: WmmAccessCategory) -> Self::Hardware;
    /// Keep the chains of `category`'s hardware queue on the air.
    fn hold(&mut self, category: WmmAccessCategory);
    /// Let the air answer the chains of `category`'s hardware queue as
    /// `answer` says, from now on.
    fn answer(&mut self, category: WmmAccessCategory, answer: Answer);
    /// Let the next aggregate's BlockAck acknowledge only `frames`, by
    /// their positions in the chain.
    fn acknowledge(&mut self, frames: FrameSet);
    /// The publications put on the air since the last call, each its
    /// MPDUs as they went.
    fn went(&mut self) -> Vec<Vec<Vec<u8>>>;
    /// What tells one place of a key from another, as the hardware names it.
    type Key: core::fmt::Debug + PartialEq;
    /// The name of the station's key at `key`.
    fn key(&self, key: ChainKey) -> Self::Key;
    /// The keys that the sealed chains of [`Self::went`] went under, in their order: called before
    /// it. An open chain has none, whatever the hardware's words name.
    fn went_under(&mut self) -> Vec<Self::Key>;
    /// The chains the hardware queue `hardware` carries now.
    fn chains_on(&self, hardware: Self::Hardware) -> usize;
    /// The port's stop: each chain on the air ended as aborted, every
    /// queue's frames where they lay; then started again.
    fn stop(&mut self);
}

/// How the air answers a chain.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Answer {
    /// The receiver acknowledges every frame.
    Ack,
    /// Nothing answers.
    Nothing,
}

/// The sequence number of the frame of `tag`: two apart, so that no frame's
/// number is the first's and its position, and past the modulus after tag 1.
fn number(tag: u8) -> SequenceNumber {
    SequenceNumber::ZERO
        .wrapping_sub(3)
        .wrapping_add(2 * u16::from(tag))
}

/// The Protected Frame bit of the second Frame Control octet (IEEE Std 802.11-2024, 9.2.4.1.9).
const PROTECTED: u8 = 0x40;

/// The MPDU of tag `tag`, `length` octets, laid open: its first octet the tag, its
/// Sequence Control field, where it is long enough for one, of
/// [`number`]`(tag)`, the rest the tag's complement but for the Protected Frame bit.
fn mpdu(tag: u8, length: usize) -> Vec<u8> {
    let mut bytes = std::vec![!tag; length];
    if let [first, control, ..] = &mut bytes[..] {
        *first = tag;
        *control &= !PROTECTED;
    }
    let _ = write_sequence_control(&mut bytes, number(tag).sequence_control());
    bytes
}

/// The BlockAck a device's model answers a chain of the suite's MPDUs
/// `frames` with, acknowledging those `acknowledged` names by their
/// positions: its window begins at the first one's sequence number. A BlockAckReq is answered with
/// the window that it names, whose bits are `acknowledged`'s.
pub fn block_ack(frames: &[Vec<u8>], acknowledged: FrameSet) -> BlockAckReport {
    let asked = frames.first().map(Vec::as_slice);
    if let Some(request) = asked.and_then(parse_compressed_block_ack_request) {
        return BlockAckReport::new(request.starting_sequence, acknowledged.bits());
    }
    let numbers = frames
        .iter()
        .map(|mpdu| {
            SequenceNumber::from_sequence_control(
                sequence_control(mpdu).expect("a frame that goes has its Sequence Control"),
            )
        })
        .collect::<Vec<_>>();
    let start = *numbers.first().expect("a chain has a frame");
    let bitmap = Index::every()
        .zip(&numbers)
        .filter(|(position, _)| acknowledged.contains(*position))
        .fold(0, |bitmap, (_, number)| {
            bitmap | 1 << start.forward_distance(*number)
        });
    BlockAckReport::new(start, bitmap)
}

/// The front of an MPDU of the suite, each of which is longer. The payload holds its Sequence Control field.
const FRONT: FrontLength = FrontLength::ETHERNET;

/// Lend a buffer for the frame of `tag` on `category`, its MPDU `length` octets, and
/// write its payload; `None` when no buffer is free.
fn filled<const BYTES: usize, const FRAMES: usize, H: TxHarness<BYTES, FRAMES>>(
    harness: &mut H,
    category: WmmAccessCategory,
    tag: u8,
    length: usize,
) -> Option<<H::Port as TxTypes>::Room> {
    let mut room = match harness.port().lend(category, FRONT) {
        Ok(room) => room,
        Err(NoBuffer) => return None,
    };
    assert_eq!(room.front(), FRONT.length(), "the front it was asked for");
    let octets = room.octets();
    assert_eq!(octets.len(), BYTES, "a whole buffer");
    let payload = FRONT.get()..length;
    octets[payload.clone()].copy_from_slice(&mpdu(tag, length)[payload]);
    Some(room)
}

/// The same MPDU, laid with `seal`: its header says so.
fn sealed_mpdu(tag: u8, length: usize, seal: Seal) -> Vec<u8> {
    let mut bytes = mpdu(tag, length);
    match seal {
        Seal::Open => {}
        Seal::Ccmp128 => bytes[1] |= PROTECTED,
    }
    bytes
}

/// Lay the frame of `tag` on the queue its `room` was lent for, its MPDU `length`
/// octets, open: that queue, or `None` for a buffer that nobody owns.
fn lay_in<const BYTES: usize, const FRAMES: usize, H: TxHarness<BYTES, FRAMES>>(
    harness: &mut H,
    room: <H::Port as TxTypes>::Room,
    tag: u8,
    length: usize,
) -> Option<WmmAccessCategory> {
    lay_sealed_in(harness, room, tag, length, Seal::Open)
}

/// The same, with `seal`.
fn lay_sealed_in<const BYTES: usize, const FRAMES: usize, H: TxHarness<BYTES, FRAMES>>(
    harness: &mut H,
    room: <H::Port as TxTypes>::Room,
    tag: u8,
    length: usize,
    seal: Seal,
) -> Option<WmmAccessCategory> {
    let mut lent_for = None;
    let laid = harness
        .port()
        .lay::<Station, ()>(room, |category, mut front| {
            lent_for = Some(category);
            let octets = front.octets();
            assert_eq!(octets.len(), FRONT.get(), "the front's octets and no more");
            octets.copy_from_slice(&sealed_mpdu(tag, length, seal)[..FRONT.get()]);
            Ok(Laying {
                seal,
                record: Record::laid(tag),
                length: Length::new(length).expect("the frame fits the buffer"),
            })
        });
    match laid {
        Ok(()) => assert!(lent_for.is_some(), "a frame is laid as it was written"),
        Err(refused) => {
            assert_eq!(refused, NotLaid::Disowned, "the suite refuses no frame");
            assert_eq!(lent_for, None, "nobody's buffer is not written");
        }
    }
    lent_for
}

/// Lay the frame of `tag` on `category`, its MPDU `length` octets; `None` when no
/// buffer is free.
fn lay<const BYTES: usize, const FRAMES: usize, H: TxHarness<BYTES, FRAMES>>(
    harness: &mut H,
    category: WmmAccessCategory,
    tag: u8,
    length: usize,
) -> Option<()> {
    let room = filled(harness, category, tag, length)?;
    assert_eq!(lay_in(harness, room, tag, length), Some(category));
    Some(())
}

/// A publication the case decides: the kind, and the tags that join an
/// aggregate; it keeps what it was asked, in order, and the tag shown
/// after the head. The key of a frame is a place of its tag's own.
/// A contention and a lifetime as a port started a chain with them, read
/// whatever the capabilities they are of.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Contended {
    /// Its AIFSN.
    pub aifsn: U8<4>,
    /// Its backoff in slots.
    pub backoff: U16<15>,
    /// The time its frames had left to live.
    pub lifetime: RemainingLifetime,
}

impl Contended {
    /// `contention` and `lifetime` as they are read.
    pub const fn of<K: Ieee80211Capabilities>(
        contention: Contention<K>,
        lifetime: RemainingLifetime,
    ) -> Self {
        Self {
            aifsn: contention.aifsn,
            backoff: contention.backoff.field(),
            lifetime,
        }
    }
}

/// The capabilities of a port the suite's own devices model: one spatial
/// stream at 2.4 GHz, four transmit queues, the standard's EDCA bounds and
/// a backoff field of ten bits.
pub struct SuiteCaps;

/// [`SuiteCaps`]' record.
const SUITE_CAPS: port::LowerMacCapabilities = port::LowerMacCapabilities {
    bands: port::Band::Ghz2_4.set(),
    formats: port::FormatWidths {
        non_ht: port::Width::Mhz20.set(),
        ht: port::Width::Mhz20.set(),
        he: port::Width::Mhz20.set(),
    },
    rates: port::RateSupport {
        dsss_cck: port::Support::Supported,
        ofdm: port::Support::Supported,
        ht_max_mcs: oer_protocols_ieee80211_wire::phy::HtMcs::new(7),
        ht_short_guard: port::Width::Mhz20.set(),
        he_max_mcs: oer_protocols_ieee80211_wire::phy::HeMcs::new(9),

        he_dcm: port::Support::Unsupported,
        he_ldpc: port::Support::Unsupported,
        spatial_streams: oer_protocols_ieee80211_wire::phy::SpatialStreams::ONE,
    },
    ampdu: port::AmpduCapabilities {
        formats: port::PhyFormat::Ht.set(),
        max_subframes: port::ChainLength::constant::<64>(),
        max_length: &port::AmpduLengthTable::uniform(Some(port::LongestAmpdu::constant::<6_500>())),
    },
    max_mpdu_length: oer_protocols_ieee80211_contracts_lower_mac::MpduOctets::constant::<2304>(),
    station_receive_filters: port::ReceiveRule::BSS_MEMBER,
    access_point_receive_filters: port::ReceiveRule::BSS_MEMBER,
    rx_block_ack_max_tid: oer_protocols_ieee80211_wire::qos::Tid::constant::<7>(),
    rx_block_ack_max_window: Some(
        oer_protocols_ieee80211_wire::block_ack::frame::BlockAckWindow::constant::<64>(),
    ),
    rx_amsdu_in_ampdu: true,
    edca_max_aifsn: U8::constant::<15>(),
    edca_max_cw_exponent: U8::constant::<10>(),
    edca_max_txop_limit: oer_protocols_ieee80211_wire::extensions::wmm::TxopLimit::new(u16::MAX),
};

impl Ieee80211Capabilities for SuiteCaps {
    const CAPS: port::LowerMacCapabilities = SUITE_CAPS;
}

/// A contention a harness may give: the standard's AC_BE of its defaults
/// (AIFSN 3, ECWmin 4, TXOP limit 0) with a backoff of five slots.
pub fn a_contention<K: Ieee80211Capabilities>() -> Contention<K> {
    let set = SupportedEdca::<K>::new(EdcaParameterSet::WMM_DEFAULT)
        .expect("the standard's defaults fit the capabilities");
    let category = WmmAccessCategory::BestEffort;
    set.contention(category, set.least(category), BackoffDraw(0x2a5))
}

/// A lifetime a publication gives the port: 377 TU, that of an AC_BE MSDU
/// of the standard's defaults (500 TU) aged 123 TU.
pub fn a_lifetime() -> RemainingLifetime {
    SupportedEdca::<SuiteCaps>::new(EdcaParameterSet::WMM_DEFAULT)
        .expect("the standard's defaults fit the capabilities")
        .remaining(
            WmmAccessCategory::BestEffort,
            oer_protocols_ieee80211_wire::tsf::TimeUnits::new(123).span(),
        )
}

/// What a case publishes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Goes {
    /// A single that solicits an ACK.
    Single,
    /// One that solicits no response, as a frame to a group.
    Unsolicited,
    /// One that solicits a BlockAck, as a BlockAckReq.
    Asking,
    Aggregate,
}

/// The rate of every single: 6 Mb/s, that of a BlockAckReq too.
const SINGLE: LegacyRate = LegacyRate::Ofdm6M;

struct Choice<K> {
    ppdu: Option<Goes>,
    joins: Vec<u8>,
    asked: Vec<u8>,
    next: Vec<Option<u8>>,
    contention: Contention<K>,
    /// How many times the port asked the contention.
    contended: usize,
    /// The frames the port asked the lifetime of, each time, in order.
    lived: Vec<Vec<u8>>,
    /// The head and the frames that joined it, in order.
    joined: Vec<u8>,
    /// Those that had joined as the port asked the protection, each time.
    protected: Vec<Vec<u8>>,
    /// The frames the port asked the key of, in order.
    keyed: Vec<u8>,
}

impl<K> Choice<K> {
    fn new(ppdu: Option<Goes>, joins: &[u8], contention: Contention<K>) -> Self {
        Self {
            ppdu,
            joins: joins.to_vec(),
            asked: Vec::new(),
            next: Vec::new(),
            contention,
            contended: 0,
            lived: Vec::new(),
            joined: Vec::new(),
            protected: Vec::new(),
            keyed: Vec::new(),
        }
    }
}

/// A case's choice in the call that mints its rates.
struct Minting<'a, 'c, K> {
    choice: &'a mut Choice<K>,
    on: &'a OnChannel<'c, K>,
    aggregate: PhyRate,
}

/// Publish the head of `queue` as `choice` says. The port asks the protection of a chain that goes
/// once, when every frame of it joined.
fn publish<const BYTES: usize, const FRAMES: usize, H: TxHarness<BYTES, FRAMES>>(
    harness: &mut H,
    queue: WmmAccessCategory,
    choice: &mut Choice<H::Caps>,
) -> Published {
    let aggregate = harness.aggregate_rate();
    choice.protected.clear();
    let published = harness.on_channel(|port, on| {
        let mut minting = Minting {
            choice,
            on,
            aggregate,
        };
        port.publish(queue, &mut minting)
    });
    match published {
        Published::Sent => {
            assert_eq!(
                choice.protected,
                [choice.joined.as_slice()],
                "a start asks its protection once, of all that joined"
            );
        }
        Published::Nothing | Published::Busy => {
            assert!(
                choice.protected.is_empty(),
                "what does not go asks no protection"
            );
        }
    }
    published
}

/// Make the chain that `choice` says ready behind the one out of `queue`'s hardware queue. The port
/// asks neither a contention nor a lifetime for it: they are of its start.
fn prepare<const BYTES: usize, const FRAMES: usize, H: TxHarness<BYTES, FRAMES>>(
    harness: &mut H,
    queue: WmmAccessCategory,
    choice: &mut Choice<H::Caps>,
) -> Prepared {
    let aggregate = harness.aggregate_rate();
    choice.protected.clear();
    let prepared = harness.on_channel(|port, on| {
        let mut minting = Minting {
            choice,
            on,
            aggregate,
        };
        port.prepare(queue, &mut minting)
    });
    assert_eq!(
        (choice.contended, choice.lived.len()),
        (0, 0),
        "nothing starts yet"
    );
    match prepared {
        Prepared::Ready => assert_eq!(
            choice.protected,
            [choice.joined.as_slice()],
            "its protection is asked once, of all that joined"
        ),
        Prepared::Nothing | Prepared::Free => {
            assert!(choice.protected.is_empty(), "there is no chain");
        }
    }
    prepared
}

impl<'c, K: Ieee80211Capabilities> Publish<'c, Record, K> for Minting<'_, 'c, K> {
    fn contention(&mut self) -> Contention<K> {
        self.choice.contended = self.choice.contended.saturating_add(1);
        self.choice.contention
    }

    fn lifetime<'r>(
        &mut self,
        head: &'r Record,
        rest: impl Iterator<Item = &'r Record>,
    ) -> RemainingLifetime {
        self.choice.lived.push(
            core::iter::once(head)
                .chain(rest)
                .map(|record| record.tag)
                .collect(),
        );
        a_lifetime()
    }

    fn first(
        &mut self,
        head: &Record,
        next: Option<&Record>,
    ) -> Option<Ppdu<SinglePpdu<'c, K>, AggregatePpdu<'c, K>>> {
        self.choice.asked.push(head.tag);
        self.choice.joined = std::vec![head.tag];
        self.choice.next.push(next.map(|record| record.tag));
        let rate = |rate| {
            self.on
                .rate(rate)
                .expect("the port sends the suite's rates")
        };
        let single = |single: SingleAt<'c, K>| Ppdu::Single(single.in_bss(BssColor::ZERO));
        let legacy = self.on.legacy(SINGLE);
        let aggregate = || {
            let rate = self.on.ampdu_rate(rate(self.aggregate));
            let rate = rate.expect("the port aggregates at the harness's rate");
            Ppdu::Aggregate(AggregatePpdu {
                rate: rate.in_bss(BssColor::ZERO),
                minimum: rate.minimum_subframe(MinimumMpduStartSpacing::Us16),
            })
        };
        Some(match self.choice.ppdu? {
            Goes::Single => single(Single::Acked(legacy.any())),
            Goes::Unsolicited => single(Single::Unanswered(legacy)),
            Goes::Asking => single(Single::BlockAckReq(legacy)),
            Goes::Aggregate => aggregate(),
        })
    }

    fn joins(&mut self, next: &Record) -> Joins {
        self.choice.asked.push(next.tag);
        if self.choice.joins.contains(&next.tag) {
            self.choice.joined.push(next.tag);
            Joins::Yes
        } else {
            Joins::No
        }
    }

    fn protection(&mut self) -> Protection {
        self.choice.protected.push(self.choice.joined.clone());
        Protection::None
    }

    fn key(&mut self, head: &Record) -> ChainKey {
        self.choice.keyed.push(head.tag);
        key_of(head.tag)
    }
}

/// The key of the frame of `tag`: the station's pairwise key of an odd one, and a group key of an
/// even one, so that chains one behind another go under different places.
fn key_of(tag: u8) -> ChainKey {
    match tag % 2 {
        1 => ChainKey::Pairwise(PairwiseAt::at(Index::<1>::FIRST)),
        _ => ChainKey::Group(GroupAt::at(Index::<1>::FIRST)),
    }
}

/// A settlement the case decides: the tags it keeps, the octet it writes
/// at a kept frame's second position, the attempt it adds to a kept
/// frame's record; it keeps what it was asked, in order, and the records as
/// they came.
struct Settle {
    category: WmmAccessCategory,
    single: bool,
    /// The response of a single that was delivered.
    response: Option<Response>,
    /// The cause of an indeterminate end.
    unknown: Option<IndeterminateCause>,
    /// The BlockAck's report of an aggregate one answered.
    report: Option<BlockAckReport>,
    keep: Vec<u8>,
    asked: Vec<u8>,
    seen: Vec<Record>,
}

/// What a delivered single's end says of its response.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Response {
    Solicited,
    Unsolicited,
}

impl Settle {
    fn of<K, B, D>(keep: &[u8]) -> impl FnOnce(WmmAccessCategory, Sent<K, B, D>) -> Self {
        let keep = keep.to_vec();
        move |category, sent| {
            let response = match &sent {
                Sent::Single {
                    outcome: TxOutcome::Ended(SingleEnd::Delivered(response)),
                    ..
                } => Some(match response {
                    SingleResponse::Unsolicited => Response::Unsolicited,
                    SingleResponse::Ack(_) | SingleResponse::BlockAck { .. } => Response::Solicited,
                }),
                Sent::Single { .. } | Sent::Aggregate { .. } => None,
            };
            let (single, report, unknown) = match sent {
                Sent::Single { outcome, .. } => (
                    true,
                    match &outcome {
                        TxOutcome::Ended(SingleEnd::Delivered(SingleResponse::BlockAck {
                            report,
                            ..
                        })) => Some(*report),
                        _ => None,
                    },
                    match outcome {
                        TxOutcome::Indeterminate(cause) => Some(cause),
                        _ => None,
                    },
                ),
                Sent::Aggregate { outcome, .. } => match outcome {
                    TxOutcome::Ended(AggregateEnd::Delivered { report, .. }) => {
                        (false, Some(report), None)
                    }
                    TxOutcome::Indeterminate(cause) => (false, None, Some(cause)),
                    _ => (false, None, None),
                },
            };
            Self {
                category,
                single,
                response,
                unknown,
                report,
                keep,
                asked: Vec::new(),
                seen: Vec::new(),
            }
        }
    }
}

impl Settle {
    /// The tags of the chain's frames whose sequence number the BlockAck
    /// acknowledges.
    fn acknowledged(&self) -> Vec<u8> {
        let Some(BlockAckReport {
            start_sequence,
            bitmap,
        }) = self.report
        else {
            return Vec::new();
        };
        self.asked
            .iter()
            .copied()
            .filter(|&tag| {
                1_u64
                    .checked_shl(u32::from(start_sequence.forward_distance(number(tag))))
                    .is_some_and(|bit| bitmap & bit != 0)
            })
            .collect()
    }
}

/// The octet a settlement writes into a kept frame: what a retry's mark
/// stands for.
const REWRITTEN: u8 = 0x1a;

impl Settlement<Record> for Settle {
    fn frame(&mut self, record: &mut Record) -> Delivery {
        self.asked.push(record.tag);
        self.seen.push(*record);
        if self.keep.contains(&record.tag) {
            record.attempts = record.attempts.saturating_add(1);
            Delivery::Kept
        } else {
            Delivery::Leaves
        }
    }

    fn left(&mut self, record: &mut Record) {
        let _ = self.frame(record);
    }

    fn retry(&mut self, _record: &Record, mpdu: &mut [u8]) {
        if let Some(octet) = mpdu.get_mut(1) {
            *octet = REWRITTEN;
        }
    }
}

/// Settle every ended chain: the settlements, in the order the port gave
/// them.
fn settle_all<const BYTES: usize, const FRAMES: usize, H: TxHarness<BYTES, FRAMES>>(
    harness: &mut H,
    keep: &[u8],
) -> Vec<Settle> {
    let mut settled = Vec::new();
    while let Some(settle) = harness.port().settle(|_| None, Settle::of(keep)) {
        settled.push(settle);
        assert!(settled.len() <= 8, "a settlement is given once");
    }
    settled
}

/// Withdraw every frame of `category` that waits.
fn drain<const BYTES: usize, const FRAMES: usize, H: TxHarness<BYTES, FRAMES>>(
    harness: &mut H,
    category: WmmAccessCategory,
) {
    for _ in 0..=FRAMES {
        if harness.port().withdraw(category).is_none() {
            return;
        }
    }
    panic!("a withdrawal takes one frame of a bounded queue");
}

/// **A frame goes as it was laid**: a frame laid goes on the air with the
/// bytes its writer wrote and no other, a single of the head's record; its
/// settlement asks it once and it leaves its queue.
pub fn a_frame_goes_as_it_was_laid<
    const BYTES: usize,
    const FRAMES: usize,
    H: TxHarness<BYTES, FRAMES>,
>(
    harness: &mut H,
) {
    use WmmAccessCategory as Ac;
    harness.answer(Ac::BestEffort, Answer::Ack);
    lay(harness, Ac::BestEffort, 7, 40).expect("a buffer is free");
    lay(harness, Ac::BestEffort, 8, 60).expect("a buffer is free");
    drop(harness.contended());
    let mut choice = Choice::new(Some(Goes::Single), &[], harness.contention());
    assert_eq!(
        publish(harness, Ac::BestEffort, &mut choice),
        Published::Sent
    );
    assert_eq!(choice.contended, 1, "a start asks its contention once");
    assert_eq!(
        choice.lived,
        [[7]],
        "a start asks its lifetime once, of its one frame"
    );
    assert_eq!(
        harness.contended(),
        [Contended::of(harness.contention(), a_lifetime())],
        "the chain starts with the contention and the lifetime it was given"
    );
    assert_eq!(choice.asked, [7], "a single asks the head alone");
    assert_eq!(choice.next, [Some(8)], "the frame after the head is shown");
    assert_eq!(
        harness.went(),
        [[mpdu(7, 40)]],
        "the head went as it was written, its length and no more"
    );
    let settled = settle_all(harness, &[]);
    assert_eq!(settled.len(), 1, "one chain ended");
    let settle = &settled[0];
    assert_eq!(settle.category, Ac::BestEffort, "its queue is named");
    assert!(settle.single, "it went as a single");
    assert_eq!(settle.asked, [7], "its one frame is asked");
    assert_eq!(
        now(harness, Ac::BestEffort),
        (1, 0, HardwareIs::Free),
        "it left its queue"
    );
    let mut choice = Choice::new(Some(Goes::Single), &[], harness.contention());
    assert_eq!(
        publish(harness, Ac::BestEffort, &mut choice),
        Published::Sent
    );
    assert_eq!(harness.went(), [[mpdu(8, 60)]], "the next goes next");
    assert_eq!(choice.next, [None], "a head alone is shown alone");
    assert_eq!(settle_all(harness, &[])[0].asked, [8]);
    assert_eq!(now(harness, Ac::BestEffort), (0, 0, HardwareIs::Free));
}

/// **A lending refuses without a buffer**: the port lays as many frames as it
/// has buffers; the next lending is refused; a settlement's frames free their buffers.
pub fn a_lending_refuses_without_a_buffer<
    const BYTES: usize,
    const FRAMES: usize,
    H: TxHarness<BYTES, FRAMES>,
>(
    harness: &mut H,
) {
    use WmmAccessCategory as Ac;
    harness.answer(Ac::Background, Answer::Ack);
    for tag in (0_u8..).take(FRAMES) {
        lay(harness, Ac::Background, tag, 24).expect("a buffer is free");
    }
    assert_eq!(
        lay(harness, Ac::Background, 0xff, 24),
        None,
        "every buffer holds a frame"
    );
    let mut choice = Choice::new(Some(Goes::Single), &[], harness.contention());
    let _ = publish(harness, Ac::Background, &mut choice);
    drop(harness.went());
    assert_eq!(settle_all(harness, &[]).len(), 1);
    lay(harness, Ac::Background, 0xfe, 24).expect("the settled frame's buffer is free again");
    drain(harness, Ac::Background);
}

/// The buffers lent for `category` and the frames laid in it.
fn lent<const BYTES: usize, const FRAMES: usize, H: TxHarness<BYTES, FRAMES>>(
    harness: &mut H,
    category: WmmAccessCategory,
) -> (usize, usize) {
    let QueueNow { lent, laid, .. } = harness.port().queue(category);
    (lent.get(), laid.get())
}

/// **A buffer lent comes back once**: a buffer lent counts for its queue until it is
/// laid, given back unused, or its frame refused; a queue's order is that of its lays,
/// not of its lendings; what waits is published meanwhile; with every buffer out none
/// is lent, and one that came back is lent again.
pub fn a_buffer_lent_comes_back_once<
    const BYTES: usize,
    const FRAMES: usize,
    H: TxHarness<BYTES, FRAMES>,
>(
    harness: &mut H,
) {
    use WmmAccessCategory as Ac;
    harness.answer(Ac::Video, Answer::Ack);
    let first = filled(harness, Ac::Video, 1, 30).expect("a buffer is free");
    let second = filled(harness, Ac::Video, 2, 31).expect("a buffer is free");
    let other = filled(harness, Ac::Voice, 3, 32).expect("a buffer is free");
    assert_eq!(lent(harness, Ac::Video), (2, 0));
    assert_eq!(lent(harness, Ac::Voice), (1, 0));
    assert_eq!(harness.port().rooms_out().get(), 3, "of every queue");
    let mut choice = Choice::new(Some(Goes::Single), &[], harness.contention());
    assert_eq!(
        publish(harness, Ac::Video, &mut choice),
        Published::Nothing,
        "a buffer lent is no frame"
    );
    assert_eq!(lay_in(harness, second, 2, 31), Some(Ac::Video));
    assert_eq!(lent(harness, Ac::Video), (1, 1));
    // The one that came back goes; the other's payload is written meanwhile.
    assert_eq!(publish(harness, Ac::Video, &mut choice), Published::Sent);
    assert_eq!(harness.went(), [[mpdu(2, 31)]]);
    assert_eq!(lay_in(harness, first, 1, 30), Some(Ac::Video));
    assert_eq!(lay_in(harness, other, 3, 32), Some(Ac::Voice));
    assert_eq!(settle_all(harness, &[])[0].asked, [2]);
    assert_eq!(lent(harness, Ac::Video), (0, 1));
    drain(harness, Ac::Video);
    drain(harness, Ac::Voice);
    // Every buffer lent, by turns for two queues.
    let queue = |at: usize| [Ac::Video, Ac::Voice][at % 2];
    let rooms = (0..FRAMES)
        .map(|at| filled(harness, queue(at), 4, 24).expect("every buffer is free"))
        .collect::<Vec<_>>();
    assert!(filled(harness, Ac::Voice, 5, 24).is_none());
    assert_eq!(lent(harness, Ac::Video), (FRAMES.div_ceil(2), 0));
    assert_eq!(harness.port().rooms_out().get(), FRAMES);
    for (at, room) in rooms.into_iter().enumerate() {
        if at % 4 < 2 {
            harness.port().unused(room);
        } else {
            let refused = harness.port().lay::<Station, u8>(room, |_, _| Err(7));
            assert_eq!(refused, Err(NotLaid::Refused(7)), "the engine's own word");
        }
        lay(harness, queue(at), 6, 24).expect("the buffer that came back is free");
        assert_eq!(harness.port().withdraw(queue(at)), Some(Record::laid(6)));
    }
    assert_eq!(lent(harness, Ac::Video), (0, 0));
    assert_eq!(lent(harness, Ac::Voice), (0, 0));
}

/// **A disowned buffer is nobody's**: the buffers lent for a queue are disowned, and
/// another queue's are not. The queue has nothing lent from then on, and is lent
/// others. A disowned one is not laid, and is free as it comes back, used or not. The
/// port's stop changes nothing of a buffer that is lent.
pub fn a_disowned_buffer_is_nobodys<
    const BYTES: usize,
    const FRAMES: usize,
    H: TxHarness<BYTES, FRAMES>,
>(
    harness: &mut H,
) {
    use WmmAccessCategory as Ac;
    let written = filled(harness, Ac::Voice, 1, 24).expect("a buffer is free");
    let unused = filled(harness, Ac::Voice, 2, 24).expect("a buffer is free");
    let other = filled(harness, Ac::Video, 3, 24).expect("a buffer is free");
    harness.port().disown(Ac::Voice);
    assert_eq!(lent(harness, Ac::Voice), (0, 0), "it begins anew");
    assert_eq!(lent(harness, Ac::Video), (1, 0), "another queue's stay");
    let anew = filled(harness, Ac::Voice, 4, 24).expect("a buffer is free");
    harness.stop();
    assert_eq!(lent(harness, Ac::Voice), (1, 0));
    assert_eq!(harness.port().rooms_out().get(), 4, "nobody's among them");
    assert_eq!(
        lay_in(harness, written, 1, 24),
        None,
        "its frame is not laid"
    );
    harness.port().unused(unused);
    assert_eq!(lent(harness, Ac::Voice), (1, 0), "only its own counts");
    assert_eq!(lay_in(harness, anew, 4, 24), Some(Ac::Voice));
    assert_eq!(lay_in(harness, other, 3, 24), Some(Ac::Video));
    assert_eq!(harness.port().rooms_out().get(), 0, "each came back");
    assert_eq!(harness.port().withdraw(Ac::Voice), Some(Record::laid(4)));
    assert_eq!(harness.port().withdraw(Ac::Voice), None);
    drain(harness, Ac::Video);
    for tag in (0_u8..).take(FRAMES) {
        lay(harness, Ac::Voice, tag, 24).expect("every buffer is free again");
    }
    drain(harness, Ac::Voice);
}

/// **A publication asks the head, then each next**: an aggregate asks the
/// head's record, then each next record in order while it joins; the
/// frames that joined go, in their order; a declined head sends nothing,
/// and an empty queue asks nothing.
pub fn a_publication_asks_the_head_then_each_next<
    const BYTES: usize,
    const FRAMES: usize,
    H: TxHarness<BYTES, FRAMES>,
>(
    harness: &mut H,
) {
    use WmmAccessCategory as Ac;
    harness.answer(Ac::Video, Answer::Ack);
    let mut choice = Choice::<H::Caps>::new(None, &[], harness.contention());
    assert_eq!(
        publish(harness, Ac::Video, &mut choice),
        Published::Nothing,
        "an empty queue sends nothing"
    );
    assert!(choice.asked.is_empty(), "an empty queue asks nothing");
    assert_eq!(
        choice.contended, 0,
        "nothing starts: no contention is asked"
    );
    for tag in 1..=5 {
        lay(harness, Ac::Video, tag, 30 + usize::from(tag)).expect("a buffer is free");
    }
    let mut declined = Choice::<H::Caps>::new(None, &[], harness.contention());
    assert_eq!(
        publish(harness, Ac::Video, &mut declined),
        Published::Nothing,
        "a declined head sends nothing"
    );
    assert_eq!(declined.asked, [1], "the head was asked");
    assert_eq!(declined.next, [Some(2)], "with the frame after it");
    assert_eq!(declined.contended, 0, "a declined head asks no contention");
    assert!(
        declined.lived.is_empty(),
        "a declined head asks no lifetime"
    );
    assert!(harness.went().is_empty());
    // Two and three join; four does not, and five, which would, is not asked after it.
    let mut choice = Choice::new(Some(Goes::Aggregate), &[2, 3, 5], harness.contention());
    assert_eq!(publish(harness, Ac::Video, &mut choice), Published::Sent);
    assert_eq!(
        choice.asked,
        [1, 2, 3, 4],
        "the head, then each next while it joins"
    );
    assert_eq!(choice.next, [Some(2)], "the head is shown with the next");
    assert_eq!(
        choice.lived,
        [[1, 2, 3]],
        "the lifetime is asked once, of the frames that joined and no other"
    );
    assert_eq!(
        choice.protected,
        [[1, 2, 3]],
        "the protection is asked once, behind the last that joined"
    );
    assert_eq!(
        harness.went(),
        [[mpdu(1, 31), mpdu(2, 32), mpdu(3, 33)]],
        "the frames that joined went, in order"
    );
    let settled = settle_all(harness, &[]);
    assert_eq!(settled[0].asked, [1, 2, 3], "the chain's frames are asked");
    assert!(!settled[0].single, "it went as an aggregate");
    assert_eq!(
        settled[0].acknowledged(),
        [1, 2, 3],
        "every frame of it was acknowledged, by its number"
    );
    for tag in [4, 5] {
        let mut choice = Choice::new(Some(Goes::Single), &[], harness.contention());
        let _ = publish(harness, Ac::Video, &mut choice);
        assert_eq!(
            harness.went(),
            [[mpdu(tag, 30 + usize::from(tag))]],
            "those left go next, in order"
        );
        drop(settle_all(harness, &[]));
    }
}

/// **A busy queue gives nothing**: while a chain of a category is on the
/// air, its publication answers busy; a category of another hardware queue
/// publishes; the hardware queue carries one chain. A withdrawal takes the
/// frames behind the chain, whose own stay.
pub fn a_busy_queue_gives_nothing<
    const BYTES: usize,
    const FRAMES: usize,
    H: TxHarness<BYTES, FRAMES>,
>(
    harness: &mut H,
) {
    use WmmAccessCategory as Ac;
    harness.hold(Ac::Voice);
    lay(harness, Ac::Voice, 1, 24).expect("a buffer is free");
    lay(harness, Ac::Voice, 2, 24).expect("a buffer is free");
    let mut choice = Choice::new(Some(Goes::Single), &[], harness.contention());
    assert_eq!(publish(harness, Ac::Voice, &mut choice), Published::Sent);
    let mut again = Choice::new(Some(Goes::Single), &[], harness.contention());
    assert_eq!(
        publish(harness, Ac::Voice, &mut again),
        Published::Busy,
        "a queue with a chain on the air publishes nothing"
    );
    assert!(again.asked.is_empty(), "a busy queue asks nothing");
    assert_eq!(again.contended, 0, "a busy queue asks no contention");
    assert_eq!(
        harness.port().withdraw(Ac::Voice),
        Some(Record::laid(2)),
        "the frame behind the chain is withdrawn while it is on the air"
    );
    assert_eq!(
        harness.port().withdraw(Ac::Voice),
        None,
        "the chain's frame stays"
    );
    assert!(
        harness.port().settle(|_| None, Settle::of(&[])).is_none(),
        "a chain on the air does not settle"
    );
    let other = [Ac::Background, Ac::BestEffort, Ac::Video]
        .into_iter()
        .find(|category| harness.hardware(*category) != harness.hardware(Ac::Voice));
    if let Some(other) = other {
        harness.answer(other, Answer::Ack);
        lay(harness, other, 3, 24).expect("a buffer is free");
        let mut choice = Choice::new(Some(Goes::Single), &[], harness.contention());
        assert_eq!(
            publish(harness, other, &mut choice),
            Published::Sent,
            "another hardware queue publishes"
        );
        let settled = settle_all(harness, &[]);
        assert_eq!(settled.len(), 1);
        assert_eq!(settled[0].category, other, "the other's chain ends alone");
    }
    assert_eq!(
        harness.chains_on(harness.hardware(Ac::Voice)),
        1,
        "the voice queue carries one chain"
    );
    harness.answer(Ac::Voice, Answer::Ack);
    let settled = settle_all(harness, &[]);
    assert_eq!(settled.len(), 1);
    assert_eq!(settled[0].category, Ac::Voice);
    drop(harness.went());
    drain(harness, Ac::Voice);
}

/// **Each ended chain settles once with its queue**: chains of two
/// categories end; each settles once, naming its category; then nothing.
pub fn each_ended_chain_settles_once<
    const BYTES: usize,
    const FRAMES: usize,
    H: TxHarness<BYTES, FRAMES>,
>(
    harness: &mut H,
) {
    use WmmAccessCategory as Ac;
    let categories = [Ac::Background, Ac::Video];
    let mut named: Vec<(WmmAccessCategory, Vec<u8>)> = Vec::new();
    let settle = |harness: &mut H, named: &mut Vec<_>| {
        for settle in settle_all(harness, &[]) {
            named.push((settle.category, settle.asked));
        }
    };
    for (tag, category) in (1..).zip(categories) {
        harness.answer(category, Answer::Ack);
        lay(harness, category, tag, 24).expect("a buffer is free");
        let mut choice = Choice::new(Some(Goes::Single), &[], harness.contention());
        // Two categories that share a hardware queue go one after the
        // other: the second waits for the first's settlement.
        if publish(harness, category, &mut choice) == Published::Busy {
            settle(harness, &mut named);
            let mut choice = Choice::new(Some(Goes::Single), &[], harness.contention());
            assert_eq!(publish(harness, category, &mut choice), Published::Sent);
        }
    }
    settle(harness, &mut named);
    named.sort_by_key(|(_, asked)| asked.clone());
    assert_eq!(
        named,
        [(Ac::Background, [1].to_vec()), (Ac::Video, [2].to_vec())],
        "each chain settles once, under its queue and of its frame"
    );
    assert!(
        harness.port().settle(|_| None, Settle::of(&[])).is_none(),
        "nothing ended is left"
    );
    drop(harness.went());
}

/// A settlement every frame leaves, which keeps the category and what its chain says it went as.
struct Back {
    category: WmmAccessCategory,
    went: (Goes, PhyRate),
}

impl Settlement<Record> for Back {
    fn frame(&mut self, _record: &mut Record) -> Delivery {
        Delivery::Leaves
    }

    fn left(&mut self, record: &mut Record) {
        let _ = self.frame(record);
    }

    fn retry(&mut self, _record: &Record, _mpdu: &mut [u8]) {}
}

/// Settle the one ended chain: its category and what it says it went as.
fn settle_back<const BYTES: usize, const FRAMES: usize, H: TxHarness<BYTES, FRAMES>>(
    harness: &mut H,
) -> Option<(WmmAccessCategory, (Goes, PhyRate))> {
    harness
        .port()
        .settle(
            |_| None,
            |category, sent| Back {
                category,
                went: match sent {
                    Sent::Single { went, .. } => (Goes::Single, went.single.rate()),
                    Sent::Aggregate { went, .. } => (Goes::Aggregate, went.rate),
                },
            },
        )
        .map(|back| (back.category, back.went))
}

/// **Two chains out each settle with their own plan**: a single and an
/// aggregate go on two hardware queues and end in the other order; each
/// settles with the category it went from and what went of it. A port of
/// one hardware queue has no two chains out.
pub fn two_chains_out_each_settle_with_their_own_plan<
    const BYTES: usize,
    const FRAMES: usize,
    H: TxHarness<BYTES, FRAMES>,
>(
    harness: &mut H,
) {
    use WmmAccessCategory as Ac;
    if harness.hardware(Ac::Voice) == harness.hardware(Ac::Video) {
        return;
    }
    let rate = harness.aggregate_rate();
    for (tags, category, ppdu) in [
        ([1, 2], Ac::Voice, Goes::Single),
        ([3, 4], Ac::Video, Goes::Aggregate),
    ] {
        harness.hold(category);
        for tag in tags {
            lay(harness, category, tag, 24).expect("a buffer is free");
        }
        let mut choice = Choice::new(Some(ppdu), &tags[1..], harness.contention());
        assert_eq!(publish(harness, category, &mut choice), Published::Sent);
    }
    assert_eq!(settle_back(harness), None, "both are on the air");
    harness.answer(Ac::Video, Answer::Ack);
    assert_eq!(
        settle_back(harness),
        Some((Ac::Video, (Goes::Aggregate, rate))),
        "the aggregate tells what went of its own"
    );
    assert_eq!(settle_back(harness), None, "the first is on the air");
    harness.answer(Ac::Voice, Answer::Ack);
    assert_eq!(
        settle_back(harness),
        Some((Ac::Voice, (Goes::Single, PhyRate::Legacy(SINGLE)))),
        "the single tells what went of its own"
    );
    assert_eq!(settle_back(harness), None, "each settles once");
    drop(harness.went());
    drain(harness, Ac::Voice);
}

/// **A kept frame stays at its queue's front as rewritten**: an aggregate
/// of three whose BlockAck acknowledged the first and the third; the
/// settlement keeps the second, which stays at the front, ahead of a frame
/// laid after, with its settlement's rewrite and nothing else changed.
pub fn a_kept_frame_stays_at_the_front_as_rewritten<
    const BYTES: usize,
    const FRAMES: usize,
    H: TxHarness<BYTES, FRAMES>,
>(
    harness: &mut H,
) {
    use WmmAccessCategory as Ac;
    harness.answer(Ac::BestEffort, Answer::Ack);
    for tag in 1..=3 {
        lay(harness, Ac::BestEffort, tag, 50).expect("a buffer is free");
    }
    let mut choice = Choice::new(Some(Goes::Aggregate), &[2, 3], harness.contention());
    assert_eq!(
        publish(harness, Ac::BestEffort, &mut choice),
        Published::Sent
    );
    drop(harness.went());
    harness.acknowledge(FrameSet::from_bits(0b101));
    lay(harness, Ac::BestEffort, 4, 50).expect("a buffer is free");
    let settled = settle_all(harness, &[2]);
    assert_eq!(settled.len(), 1);
    assert_eq!(settled[0].acknowledged(), [1, 3]);
    assert_eq!(
        settled[0].asked,
        [1, 2, 3],
        "every frame of the chain is asked, in order"
    );
    assert_eq!(
        now(harness, Ac::BestEffort),
        (2, 0, HardwareIs::Free),
        "the acknowledged frames leave"
    );
    assert_eq!(
        settled[0].seen[1],
        Record::laid(2),
        "a frame comes to its first settlement as it was laid"
    );
    let mut choice = Choice::new(Some(Goes::Aggregate), &[4], harness.contention());
    assert_eq!(
        publish(harness, Ac::BestEffort, &mut choice),
        Published::Sent
    );
    assert_eq!(
        choice.asked,
        [2, 4],
        "the kept frame is the head, the later one after"
    );
    let mut rewritten = mpdu(2, 50);
    rewritten[1] = REWRITTEN;
    assert_eq!(
        harness.went(),
        [[rewritten, mpdu(4, 50)]],
        "the kept frame goes with its rewrite, the other as laid"
    );
    let settled = settle_all(harness, &[]);
    assert_eq!(
        settled[0].seen,
        [
            Record {
                tag: 2,
                attempts: 1
            },
            Record::laid(4)
        ],
        "the kept frame's record holds what its settlement wrote"
    );
}

/// **A withdrawal takes the oldest that waits**: the frame at the queue's
/// front comes back by its record, and the others stay in their order; an
/// empty queue gives none.
pub fn a_withdrawal_takes_the_oldest_that_waits<
    const BYTES: usize,
    const FRAMES: usize,
    H: TxHarness<BYTES, FRAMES>,
>(
    harness: &mut H,
) {
    use WmmAccessCategory as Ac;
    for tag in 1..=3 {
        lay(harness, Ac::Background, tag, 24).expect("a buffer is free");
    }
    for tag in 1..=3 {
        assert_eq!(
            harness.port().withdraw(Ac::Background),
            Some(Record::laid(tag)),
            "the oldest of those that wait"
        );
        assert_eq!(
            now(harness, Ac::Background),
            (3_usize.saturating_sub(tag.into()), 0, HardwareIs::Free)
        );
    }
    assert_eq!(harness.port().withdraw(Ac::Background), None);
}

/// **A rewrite lends each frame that waits**: the frames of a queue behind the
/// chain out of it go to it oldest first, each with its record and of the length
/// it was laid with, whatever is on the air, and go as it wrote them, their records too: a frame
/// that takes a number of another key says so in its record, and the chain's key is told of
/// that. The chain's own frames are not lent.
pub fn a_rewrite_lends_each_frame_that_waits_whatever_is_on_the_air<
    const BYTES: usize,
    const FRAMES: usize,
    H: TxHarness<BYTES, FRAMES>,
>(
    harness: &mut H,
) {
    use WmmAccessCategory as Ac;
    const MARKED: usize = 30;
    let marked = |tag: u8| {
        let mut frame = mpdu(tag, 40 + usize::from(tag));
        frame[MARKED] = 0xc0 | tag;
        frame
    };
    // Rewrite `category`: the frames lent, each marked.
    let rewrite = |harness: &mut H, category| {
        let mut lent = Vec::new();
        harness.port().rewrite(category, |record, mpdu| {
            lent.push((record.tag, mpdu.len()));
            mpdu[MARKED] = 0xc0 | record.tag;
            record.attempts = record.attempts.saturating_add(16);
        });
        lent
    };
    // The head's rewrite of `category`: the frames lent.
    let head = |harness: &mut H, category| {
        let mut lent = Vec::new();
        harness
            .port()
            .rewrite_head(category, |record, mpdu| lent.push((record.tag, mpdu.len())));
        lent
    };
    for tag in 1..=4 {
        lay(harness, Ac::BestEffort, tag, 40 + usize::from(tag)).expect("a buffer is free");
    }
    // Of every category, one that shares the hardware queue on a port of one.
    lay(harness, Ac::Voice, 5, 45).expect("a buffer is free");
    harness.hold(Ac::BestEffort);
    drop(harness.went());
    let mut choice = Choice::new(Some(Goes::Aggregate), &[2], harness.contention());
    assert_eq!(
        publish(harness, Ac::BestEffort, &mut choice),
        Published::Sent
    );
    assert_eq!(
        rewrite(harness, Ac::BestEffort),
        [(3, 43), (4, 44)],
        "those behind the chain"
    );
    assert_eq!(
        head(harness, Ac::BestEffort),
        [(3, 43)],
        "the first behind the chain, alone"
    );
    assert_eq!(
        rewrite(harness, Ac::Voice),
        [(5, 45)],
        "another queue's chain is nothing to it"
    );
    assert_eq!(rewrite(harness, Ac::Video), [], "none waits");
    assert_eq!(head(harness, Ac::Video), [], "none waits");
    assert_eq!(
        harness.went(),
        [[mpdu(1, 41), mpdu(2, 42)]],
        "the chain went as it was laid"
    );
    // The second is kept: it waits again, before the others.
    harness.answer(Ac::BestEffort, Answer::Ack);
    harness.acknowledge(FrameSet::from_bits(0b01));
    drop(settle_all(harness, &[2]));
    assert_eq!(
        rewrite(harness, Ac::BestEffort),
        [(2, 42), (3, 43), (4, 44)]
    );
    let mut choice = Choice::new(Some(Goes::Aggregate), &[3, 4], harness.contention());
    assert_eq!(
        publish(harness, Ac::BestEffort, &mut choice),
        Published::Sent
    );
    let mut kept = marked(2);
    kept[1] = REWRITTEN;
    assert_eq!(harness.went(), [[kept, marked(3), marked(4)]]);
    let settled = settle_all(harness, &[]);
    let record = |tag, attempts| Record { tag, attempts };
    assert_eq!(
        settled[0].seen,
        [record(2, 17), record(3, 32), record(4, 32)],
        "each record is the one that its rewrites wrote"
    );
    harness.answer(Ac::Voice, Answer::Ack);
    let mut choice = Choice::new(Some(Goes::Single), &[], harness.contention());
    assert_eq!(publish(harness, Ac::Voice, &mut choice), Published::Sent);
    assert_eq!(harness.went(), [[marked(5)]]);
    drop(settle_all(harness, &[]));
}

/// The read of `category`: the frames it holds, those of its chain out
/// and its hardware queue's air.
fn now<const BYTES: usize, const FRAMES: usize, H: TxHarness<BYTES, FRAMES>>(
    harness: &mut H,
    category: WmmAccessCategory,
) -> (usize, usize, HardwareIs) {
    let QueueNow { laid, out, .. } = harness.port().queue(category);
    let hardware = harness.port().air(TxContender::Category(category));
    (laid.get(), out.get(), hardware)
}

/// **A read counts the frames and names the air**: a queue's read counts
/// the frames laid in it and those of its chain out among them, none for
/// another category's chain on its hardware queue, and names its hardware
/// queue's air: free, sending, ended; it changes nothing.
pub fn a_read_counts_the_frames_and_names_the_air<
    const BYTES: usize,
    const FRAMES: usize,
    H: TxHarness<BYTES, FRAMES>,
>(
    harness: &mut H,
) {
    use WmmAccessCategory as Ac;
    harness.hold(Ac::Voice);
    assert_eq!(now(harness, Ac::Voice), (0, 0, HardwareIs::Free));
    for tag in 1..=3 {
        lay(harness, Ac::Voice, tag, 24).expect("a buffer is free");
    }
    assert_eq!(
        now(harness, Ac::Voice),
        (3, 0, HardwareIs::Free),
        "each frame laid is counted"
    );
    assert_eq!(
        now(harness, Ac::Voice),
        (3, 0, HardwareIs::Free),
        "a read changes nothing"
    );
    let mut choice = Choice::new(Some(Goes::Single), &[], harness.contention());
    assert_eq!(publish(harness, Ac::Voice, &mut choice), Published::Sent);
    assert_eq!(
        now(harness, Ac::Voice),
        (3, 1, HardwareIs::Out),
        "a chain out is among the frames counted, and counted apart"
    );
    // Video's hardware queue is voice's on a port of one: the chain on it
    // is not video's.
    let video = if harness.hardware(Ac::Video) == harness.hardware(Ac::Voice) {
        HardwareIs::Out
    } else {
        HardwareIs::Free
    };
    assert_eq!(
        now(harness, Ac::Video),
        (0, 0, video),
        "another category's chain counts for none"
    );
    harness.answer(Ac::Voice, Answer::Ack);
    assert_eq!(
        now(harness, Ac::Voice),
        (3, 1, HardwareIs::Out),
        "a chain is out until it is settled"
    );
    let settled = settle_all(harness, &[]);
    assert_eq!(settled.len(), 1);
    assert_eq!(
        now(harness, Ac::Voice),
        (2, 0, HardwareIs::Free),
        "the frame that left is no longer counted"
    );
    drain(harness, Ac::Voice);
    assert_eq!(now(harness, Ac::Voice), (0, 0, HardwareIs::Free));
    drop(harness.went());
}

/// **A stop ends the air and drops nothing**: frames laid and a chain on
/// the air; after the stop the chain has ended, its end unknown as
/// aborted, and settles once; every frame rests where it lay until it is
/// withdrawn, and then every buffer takes a frame again.
pub fn a_stop_ends_the_air_and_drops_nothing<
    const BYTES: usize,
    const FRAMES: usize,
    H: TxHarness<BYTES, FRAMES>,
>(
    harness: &mut H,
) {
    use WmmAccessCategory as Ac;
    harness.hold(Ac::Voice);
    for tag in 1..=3 {
        lay(harness, Ac::Voice, tag, 24).expect("a buffer is free");
    }
    lay(harness, Ac::Video, 4, 24).expect("a buffer is free");
    let mut choice = Choice::new(Some(Goes::Single), &[], harness.contention());
    assert_eq!(publish(harness, Ac::Voice, &mut choice), Published::Sent);
    harness.stop();
    drop(harness.went());
    assert_eq!(
        now(harness, Ac::Voice),
        (3, 1, HardwareIs::Out),
        "the stop dropped no frame, and its chain is out until it is settled"
    );
    // Video's hardware queue is voice's on a port of one.
    let video = if harness.hardware(Ac::Video) == harness.hardware(Ac::Voice) {
        HardwareIs::Out
    } else {
        HardwareIs::Free
    };
    assert_eq!(now(harness, Ac::Video), (1, 0, video));
    let settled = settle_all(harness, &[]);
    assert_eq!(settled.len(), 1, "the ended chain settles once");
    assert_eq!(settled[0].category, Ac::Voice);
    assert_eq!(
        settled[0].unknown,
        Some(IndeterminateCause::Aborted),
        "its end is not known: the stop aborted it"
    );
    assert_eq!(settled[0].asked, [1]);
    assert_eq!(
        harness.went(),
        Vec::<Vec<Vec<u8>>>::new(),
        "nothing went after the stop"
    );
    for (category, tags) in [(Ac::Voice, &[2_u8, 3][..]), (Ac::Video, &[4][..])] {
        for &tag in tags {
            assert_eq!(
                harness.port().withdraw(category),
                Some(Record::laid(tag)),
                "what rests after the stop is withdrawn in its order"
            );
        }
        assert_eq!(now(harness, category), (0, 0, HardwareIs::Free));
    }
    for tag in (0_u8..).take(FRAMES) {
        lay(harness, Ac::Background, tag, 24).expect("every buffer is free again");
    }
    drain(harness, Ac::Background);
    harness.answer(Ac::Voice, Answer::Ack);
}

/// **Nothing answers, nothing is acknowledged**: a chain the air does not
/// answer settles with no frame acknowledged; its frames are asked and
/// leave as the settlement says.
pub fn an_unanswered_chain_acknowledges_nothing<
    const BYTES: usize,
    const FRAMES: usize,
    H: TxHarness<BYTES, FRAMES>,
>(
    harness: &mut H,
) {
    use WmmAccessCategory as Ac;
    harness.answer(Ac::Video, Answer::Nothing);
    lay(harness, Ac::Video, 1, 24).expect("a buffer is free");
    lay(harness, Ac::Video, 2, 24).expect("a buffer is free");
    let mut choice = Choice::new(Some(Goes::Aggregate), &[2], harness.contention());
    assert_eq!(publish(harness, Ac::Video, &mut choice), Published::Sent);
    let settled = settle_all(harness, &[]);
    assert_eq!(settled.len(), 1);
    assert_eq!(settled[0].acknowledged(), [], "nothing was acknowledged");
    assert_eq!(settled[0].asked, [1, 2]);
    assert_eq!(now(harness, Ac::Video), (0, 0, HardwareIs::Free));
    harness.answer(Ac::Video, Answer::Ack);
    drop(harness.went());
}

/// **What solicits nothing went**: a frame that solicits no response ends as delivered and
/// unsolicited whatever the air answers, since nobody owes it an answer (IEEE Std 802.11-2024,
/// 10.3.6). One that solicits an ACK and has none does not.
pub fn a_frame_that_solicits_nothing_ends_as_delivered<
    const BYTES: usize,
    const FRAMES: usize,
    H: TxHarness<BYTES, FRAMES>,
>(
    harness: &mut H,
) {
    use WmmAccessCategory as Ac;
    for (goes, answer, response) in [
        (
            Goes::Unsolicited,
            Answer::Nothing,
            Some(Response::Unsolicited),
        ),
        (Goes::Unsolicited, Answer::Ack, Some(Response::Unsolicited)),
        (Goes::Single, Answer::Nothing, None),
        (Goes::Single, Answer::Ack, Some(Response::Solicited)),
    ] {
        harness.answer(Ac::BestEffort, answer);
        lay(harness, Ac::BestEffort, 1, 24).expect("a buffer is free");
        let mut choice = Choice::new(Some(goes), &[], harness.contention());
        assert_eq!(
            publish(harness, Ac::BestEffort, &mut choice),
            Published::Sent
        );
        let settled = settle_all(harness, &[]);
        assert_eq!(settled.len(), 1);
        assert_eq!(settled[0].response, response, "answered by {answer:?}");
        assert_eq!(now(harness, Ac::BestEffort), (0, 0, HardwareIs::Free));
    }
    harness.answer(Ac::BestEffort, Answer::Ack);
    drop(harness.went());
}

/// **A block is lent for no queue**: it has a whole buffer and no front, counts for no queue and
/// not among the rooms that are out, and is not disowned with a queue's. Laid, it names its
/// queue, whose last frame it is then, as it was encoded and numbered; one that was refused or
/// came back unused is free. A stop changes nothing of one that is lent.
pub fn a_block_is_lent_for_no_queue_and_laid_in_one<
    const BYTES: usize,
    const FRAMES: usize,
    H: TxHarness<BYTES, FRAMES>,
>(
    harness: &mut H,
) {
    use WmmAccessCategory as Ac;
    let free = |harness: &mut H| harness.port().buffers_free().get();
    let whole = |harness: &mut H, tag: u8, length: usize| {
        let mut block = harness
            .port()
            .lend_block()
            .unwrap_or_else(|_| panic!("one is free"));
        assert_eq!(block.front().get(), 0);
        let octets = block.octets();
        assert_eq!(octets.len(), BYTES, "a whole buffer");
        octets[..length].copy_from_slice(&mpdu(tag, length));
        block
    };
    assert_eq!(free(harness), FRAMES);
    let first = whole(harness, 2, 40);
    let other = whole(harness, 9, 30);
    assert_eq!(free(harness), FRAMES.saturating_sub(2));
    assert_eq!(harness.port().rooms_out().get(), 0, "it is no room");
    harness.port().disown(Ac::BestEffort);
    harness.stop();
    lay(harness, Ac::BestEffort, 1, 40).expect("a buffer is free");
    let length = Length::new(40).expect("the frame fits the buffer");
    let laid = harness
        .port()
        .lay_block::<Station, ()>(Ac::BestEffort, first, length, |mpdu| {
            assert_eq!(mpdu.len(), 40, "the MPDU's octets and no more");
            mpdu[10] = REWRITTEN;
            Ok(LayingBlock {
                seal: Seal::Open,
                record: Record::laid(2),
            })
        });
    assert_eq!(laid, Ok(()));
    let refused = harness
        .port()
        .lay_block::<Station, u8>(Ac::BestEffort, other, length, |_| Err(7));
    assert_eq!(refused, Err(7));
    assert_eq!(now(harness, Ac::BestEffort).0, 2);
    assert_eq!(free(harness), FRAMES.saturating_sub(2));
    let unused = whole(harness, 3, 24);
    harness.port().block_unused(unused);
    drop(harness.went());
    harness.answer(Ac::BestEffort, Answer::Ack);
    for tag in [1, 2] {
        let mut choice = Choice::new(Some(Goes::Single), &[], harness.contention());
        assert_eq!(
            publish(harness, Ac::BestEffort, &mut choice),
            Published::Sent
        );
        assert_eq!(choice.asked, [tag], "in the order of the lays");
        let mut expected = mpdu(tag, 40);
        if tag == 2 {
            expected[10] = REWRITTEN;
        }
        assert_eq!(harness.went(), [[expected]]);
        drop(settle_all(harness, &[]));
    }
    // Every buffer may be a block, and then none is left for a queue.
    let blocks: Vec<_> = (0..FRAMES).map(|_| whole(harness, 4, 24)).collect();
    assert!(harness.port().lend_block().is_err());
    assert!(harness.port().lend(Ac::Voice, FRONT).is_err());
    for block in blocks {
        harness.port().block_unused(block);
    }
    assert_eq!(free(harness), FRAMES);
}

/// **A chain is of one seal**: the first frame of another seal than the head's ends the chain,
/// and nobody is asked whether it joins, nor shown it as the one after the head. The key is
/// asked of a sealed chain alone, once, of its head, and the chain goes under it: an open one is
/// started without a question.
pub fn a_chain_is_of_one_seal<
    const BYTES: usize,
    const FRAMES: usize,
    H: TxHarness<BYTES, FRAMES>,
>(
    harness: &mut H,
) {
    use WmmAccessCategory as Ac;
    let laid = |tag: u8| {
        let seal = if tag == 3 { Seal::Open } else { Seal::Ccmp128 };
        (sealed_mpdu(tag, 40, seal), seal)
    };
    for tag in 1..=4 {
        let room = filled(harness, Ac::BestEffort, tag, 40).expect("a buffer is free");
        let queue = lay_sealed_in(harness, room, tag, 40, laid(tag).1);
        assert_eq!(queue, Some(Ac::BestEffort));
    }
    drop(harness.went());
    harness.answer(Ac::BestEffort, Answer::Ack);
    let ppdus = [Goes::Aggregate, Goes::Single, Goes::Single];
    // The frames of each chain, the tag shown after its head, and whose key was asked.
    let chains: [(&[u8], Option<u8>, &[u8]); 3] = [
        (&[1, 2], Some(2), &[1]),
        (&[3], None, &[]),
        (&[4], None, &[4]),
    ];
    for (ppdu, (frames, next, keyed)) in ppdus.into_iter().zip(chains) {
        let mut choice = Choice::new(Some(ppdu), &[1, 2, 3, 4], harness.contention());
        assert_eq!(
            publish(harness, Ac::BestEffort, &mut choice),
            Published::Sent
        );
        assert_eq!(choice.asked, frames, "those of the head's seal alone");
        assert_eq!(choice.next, [next]);
        assert_eq!(choice.keyed, keyed);
        let under: Vec<_> = keyed.iter().map(|tag| harness.key(key_of(*tag))).collect();
        assert_eq!(harness.went_under(), under, "the key that it was told");
        let went: Vec<_> = frames.iter().map(|tag| laid(*tag).0).collect();
        assert_eq!(harness.went(), [went]);
        harness.acknowledge(FrameSet::from_bits(u64::MAX));
        drop(settle_all(harness, &[]));
    }
    assert_eq!(now(harness, Ac::BestEffort), (0, 0, HardwareIs::Free));
}

/// **A BlockAckReq is answered by a BlockAck**: a single that solicits one ends with the
/// recipient's window, from the number that the request names, and its bits; without an answer it
/// ends as any single does.
pub fn a_single_that_asks_for_a_block_ack_is_told_it<
    const BYTES: usize,
    const FRAMES: usize,
    H: TxHarness<BYTES, FRAMES>,
>(
    harness: &mut H,
) {
    use WmmAccessCategory as Ac;
    let start = number(1).wrapping_add(300);
    let address = |last| oer_protocols_ieee802_wire::Eui48::new([2, 0, 0, 0, 0, last]);
    let tid = oer_protocols_ieee80211_wire::qos::Tid::constant::<0>();
    let request = encode_block_ack_request(address(1), address(2), tid, start);
    for (answer, bits) in [(Answer::Ack, Some(0b1011)), (Answer::Nothing, None)] {
        let mut block = harness
            .port()
            .lend_block()
            .unwrap_or_else(|_| panic!("one is free"));
        block.octets()[..request.len()].copy_from_slice(&request);
        let length = Length::new(request.len()).expect("the request fits the buffer");
        let laid = harness
            .port()
            .lay_block::<Station, ()>(Ac::Voice, block, length, |_| {
                Ok(LayingBlock {
                    seal: Seal::Open,
                    record: Record::laid(1),
                })
            });
        assert_eq!(laid, Ok(()));
        harness.answer(Ac::Voice, answer);
        if let Some(bits) = bits {
            harness.acknowledge(FrameSet::from_bits(bits));
        }
        let asking = Goes::Asking;
        let mut choice = Choice::new(Some(asking), &[], harness.contention());
        assert_eq!(publish(harness, Ac::Voice, &mut choice), Published::Sent);
        let settled = settle_all(harness, &[]);
        assert_eq!(settled.len(), 1);
        assert_eq!(
            settled[0].report,
            bits.map(|bits| BlockAckReport::new(start, bits)),
            "the window and the bits of the answer"
        );
        // One that nothing answered was not delivered, by an ACK or without one either.
        assert_eq!(settled[0].response, bits.map(|_| Response::Solicited));
    }
    harness.answer(Ac::Voice, Answer::Ack);
    drop(harness.went());
}

/// The aggregate of tags 1 and 2 is on the air of best effort, and that of 3 and 4 is ready behind it.
fn one_out_and_one_ready<const BYTES: usize, const FRAMES: usize, H: TxHarness<BYTES, FRAMES>>(
    harness: &mut H,
) {
    use WmmAccessCategory as Ac;
    harness.hold(Ac::BestEffort);
    for tag in 1..=4 {
        lay(harness, Ac::BestEffort, tag, 50).expect("a buffer is free");
    }
    let mut choice = Choice::new(Some(Goes::Aggregate), &[2], harness.contention());
    assert_eq!(
        publish(harness, Ac::BestEffort, &mut choice),
        Published::Sent
    );
    drop((harness.went(), harness.contended()));
    let mut choice = Choice::new(Some(Goes::Aggregate), &[4], harness.contention());
    assert_eq!(
        prepare(harness, Ac::BestEffort, &mut choice),
        Prepared::Ready
    );
    assert_eq!(choice.asked, [3, 4], "of the frames behind the chain out");
    assert!(harness.went().is_empty(), "nothing left");
    let port = harness.port();
    assert_eq!(
        port.ready(TxContender::Category(Ac::BestEffort)),
        Some(Ac::BestEffort)
    );
    assert_eq!(
        now(harness, Ac::BestEffort),
        (4, 2, HardwareIs::Out),
        "its frames wait"
    );
}

/// What `next` was asked: the tags of the chain that ended and of the one that is ready, each its
/// first and its last, and their counts.
type Asked = [(u8, u8, usize); 2];

/// Settle one ended chain with a ready one behind it, which goes where `goes` gives it a start: what the
/// port asked before the settlement began, and the settlement.
fn settle_behind<const BYTES: usize, const FRAMES: usize, H: TxHarness<BYTES, FRAMES>>(
    harness: &mut H,
    goes: Option<Contention<H::Caps>>,
) -> (Vec<Asked>, Option<Settle>) {
    let asked = core::cell::RefCell::new(Vec::new());
    let before = core::cell::Cell::new(0);
    let settled = harness.port().settle(
        |behind| {
            let of = |chain: port::Frames<'_, _, Record>| {
                (chain.head.tag, chain.last.tag, chain.count.get())
            };
            asked
                .borrow_mut()
                .push([of(behind.ended), of(behind.ready)]);
            goes.map(|contention| Start {
                contention,
                lifetime: a_lifetime(),
            })
        },
        |category, sent| {
            before.set(asked.borrow().len());
            Settle::of(&[])(category, sent)
        },
    );
    let mut asked = asked.into_inner();
    asked.truncate(before.get());
    (asked, settled)
}

/// **A ready chain goes behind a chain that was acknowledged whole, before its settlement**: as it was
/// linked, with the contention and the lifetime of its start. The frames of the first leave, and
/// those of the second are the chain out, settled as any.
pub fn a_ready_chain_goes_behind_a_whole_end<
    const BYTES: usize,
    const FRAMES: usize,
    H: TxHarness<BYTES, FRAMES>,
>(
    harness: &mut H,
) {
    use WmmAccessCategory as Ac;
    one_out_and_one_ready(harness);
    harness.answer(Ac::BestEffort, Answer::Ack);
    let start = harness.contention();
    let (asked, settled) = settle_behind(harness, Some(start));
    assert_eq!(asked, [[(1, 2, 2), (3, 4, 2)]], "asked once, of both");
    let settled = settled.expect("the first ended");
    assert_eq!(settled.asked, [1, 2], "its frames alone are settled");
    assert_eq!(settled.acknowledged(), [1, 2]);
    assert_eq!(
        harness.contended(),
        [Contended::of(harness.contention(), a_lifetime())]
    );
    assert_eq!(harness.went(), [[mpdu(3, 50), mpdu(4, 50)]]);
    let contender = TxContender::Category(Ac::BestEffort);
    assert_eq!(harness.port().ready(contender), None, "it is out");
    let settled = settle_all(harness, &[4]);
    assert_eq!(settled.len(), 1, "and ends as any chain");
    assert_eq!(settled[0].asked, [3, 4]);
    assert_eq!(now(harness, Ac::BestEffort), (1, 0, HardwareIs::Free));
    drain(harness, Ac::BestEffort);
}

/// **Behind any other end a ready chain is none**: one that nothing answered, of which the port asks
/// nothing, and one that the engine lets nothing go behind. Its frames wait in their order, those
/// that stay of the first before them, and go with the next publication.
pub fn a_ready_chain_is_none_behind_another_end<
    const BYTES: usize,
    const FRAMES: usize,
    H: TxHarness<BYTES, FRAMES>,
>(
    harness: &mut H,
) {
    use WmmAccessCategory as Ac;
    for answer in [Answer::Nothing, Answer::Ack] {
        one_out_and_one_ready(harness);
        harness.answer(Ac::BestEffort, answer);
        let start = harness.contention();
        let goes = (answer == Answer::Nothing).then_some(start);
        let asked = core::cell::Cell::new(false);
        let settled = harness.port().settle(
            |_| {
                asked.set(true);
                goes.map(|contention| Start {
                    contention,
                    lifetime: a_lifetime(),
                })
            },
            Settle::of(&[2]),
        );
        assert_eq!(asked.get(), answer == Answer::Ack);
        assert_eq!(settled.expect("it ended").asked, [1, 2]);
        assert!(harness.went().is_empty(), "none went");
        let contender = TxContender::Category(Ac::BestEffort);
        assert_eq!(harness.port().ready(contender), None);
        assert_eq!(now(harness, Ac::BestEffort), (3, 0, HardwareIs::Free));
        let mut choice = Choice::new(Some(Goes::Aggregate), &[3, 4], harness.contention());
        assert_eq!(
            publish(harness, Ac::BestEffort, &mut choice),
            Published::Sent
        );
        assert_eq!(choice.asked, [2, 3, 4], "in their order");
        harness.answer(Ac::BestEffort, Answer::Ack);
        assert_eq!(settle_all(harness, &[]).len(), 1);
        drop((harness.went(), harness.contended()));
    }
}

/// **What touches a frame that waits takes the ready chain back first**, and so does who asks for it,
/// a publication that chooses none, and the stop: the first chain ends and nothing goes behind it.
pub fn a_ready_chain_is_taken_back<
    const BYTES: usize,
    const FRAMES: usize,
    H: TxHarness<BYTES, FRAMES>,
>(
    harness: &mut H,
) {
    use WmmAccessCategory as Ac;
    let contender = TxContender::Category(Ac::BestEffort);
    let mut choice = Choice::new(None, &[], harness.contention());
    assert_eq!(
        prepare(harness, Ac::BestEffort, &mut choice),
        Prepared::Free,
        "there is no chain to be ready behind"
    );
    let takes: [fn(&mut H); 6] = [
        |harness| assert!(harness.port().withdraw(Ac::BestEffort).is_some()),
        |harness| {
            harness
                .port()
                .rewrite(Ac::BestEffort, |_, mpdu| mpdu[1] = 0)
        },
        |harness| {
            harness
                .port()
                .rewrite_head(Ac::BestEffort, |_, mpdu| mpdu[1] = 0)
        },
        |harness| {
            harness
                .port()
                .unprepare(TxContender::Category(Ac::BestEffort));
        },
        |harness| {
            let mut choice = Choice::new(None, &[], harness.contention());
            assert_eq!(
                prepare(harness, Ac::BestEffort, &mut choice),
                Prepared::Nothing
            );
        },
        |harness| harness.stop(),
    ];
    for take in takes {
        one_out_and_one_ready(harness);
        take(harness);
        assert_eq!(harness.port().ready(contender), None);
        harness.answer(Ac::BestEffort, Answer::Ack);
        let start = harness.contention();
        let (asked, settled) = settle_behind(harness, Some(start));
        assert!(asked.is_empty(), "nothing is ready");
        assert_eq!(settled.expect("it ended").asked, [1, 2]);
        drain(harness, Ac::BestEffort);
        drop((harness.went(), harness.contended()));
    }
}

/// Every case of the transmit side, each on the port as the last left it.
pub fn every_case<const BYTES: usize, const FRAMES: usize, H: TxHarness<BYTES, FRAMES>>(
    harness: &mut H,
) {
    a_frame_goes_as_it_was_laid(harness);
    a_lending_refuses_without_a_buffer(harness);
    a_buffer_lent_comes_back_once(harness);
    a_disowned_buffer_is_nobodys(harness);
    a_publication_asks_the_head_then_each_next(harness);
    a_busy_queue_gives_nothing(harness);
    each_ended_chain_settles_once(harness);
    two_chains_out_each_settle_with_their_own_plan(harness);
    a_kept_frame_stays_at_the_front_as_rewritten(harness);
    a_withdrawal_takes_the_oldest_that_waits(harness);
    a_rewrite_lends_each_frame_that_waits_whatever_is_on_the_air(harness);
    a_chain_is_of_one_seal(harness);
    a_block_is_lent_for_no_queue_and_laid_in_one(harness);
    a_single_that_asks_for_a_block_ack_is_told_it(harness);
    an_unanswered_chain_acknowledges_nothing(harness);
    a_frame_that_solicits_nothing_ends_as_delivered(harness);
    a_ready_chain_goes_behind_a_whole_end(harness);
    a_ready_chain_is_none_behind_another_end(harness);
    a_ready_chain_is_taken_back(harness);
    a_read_counts_the_frames_and_names_the_air(harness);
    a_stop_ends_the_air_and_drops_nothing(harness);
}
