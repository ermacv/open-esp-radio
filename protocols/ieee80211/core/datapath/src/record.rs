//! What the engine lays with each frame in the port's book, its record,
//! and the settlement both forms answer a chain's end with.
//!
//! The port carries a record beside each frame and never reads it
//! ([`TxPort`]): the engine reads it back when the frame's chain is
//! published, when it ends and when it is withdrawn. So the engine keeps
//! no book of what it laid: what a frame needs at its end (its number, its
//! link's generation, its length on the air, when it was admitted and how
//! often it went) rides with it. Whose it is and of which TID its list
//! says ([`TxList`]); a frame that is no data of the network's says so in its record.

use crate::AggregateRetry;
use crate::events::{AggregateSettled, AloneEnd, DataEvent, DataLoss};
use crate::numbers::{Drawn, KeySerial};
use crate::own::{Came, Manner, OwnEnd, OwnEnded, OwnId, came};
use crate::plane::{PpduPlan, Publishing, RateLesson};
use crate::queues::{QueueId, QueueSet, TxList};
use core::num::NonZeroU16;
use oer_portable_records_contracts_events::{EventSink, report};
use oer_portable_time_values::{Duration, Instant};
use oer_portable_values_bounded::Index;
use oer_protocols_ieee80211_contracts_lower_mac::{
    AckSnr, Behind, BlockAckSnr, CHAIN_FRAMES, Frames, Single, SingleResponse, Start, TxTypes,
};
use oer_protocols_ieee80211_contracts_lower_mac::{
    AggregateEnd, AggregateOutcome, BlockAckReport, ChainKey, DataPlanePort, Delivery, FrameSet,
    HardwareIs, Ieee80211Capabilities, PairwiseAt, PhyRate, PortBase, PortRates, Sent, SentOf,
    Settlement, SingleEnd, SingleOutcome, SupportedEdca, TxContender, TxEstimate, TxOutcome,
    TxPort, VifRole,
};
use oer_protocols_ieee80211_core_upper_mac::block_ack::{self, Told};
use oer_protocols_ieee80211_core_upper_mac::rate_control::{AloneLeft, BlockAckTally};
use oer_protocols_ieee80211_wire::ampdu::{AmpduLength, PsduOctets};
use oer_protocols_ieee80211_wire::frame::{set_more_data, set_retry_bit};
use oer_protocols_ieee80211_wire::qos::{Priorities, WmmAccessCategory};
use oer_protocols_ieee80211_wire::sequence::SequenceNumber;
use oer_protocols_ieee80211_wire::station_beacon::BufferedTraffic;

use crate::cost::{aggregate_cost, single_cost};

/// The transmit side of an engine's port: its capabilities and its book
/// over buffers of `BYTES` octets, `FRAMES` of them, a list a TID of
/// each of its `PEERS` and one an interface ([`TxList`]), and the engine's record beside each frame. The data plane lays, publishes,
/// settles and withdraws through it alone.
pub trait EngineTx<'id, const PEERS: usize, const BYTES: usize, const FRAMES: usize>:
    PortBase<'id> + TxPort<TxList<PEERS>, Frame, <Self as PortBase<'id>>::Caps, BYTES, FRAMES>
{
}

impl<'id, P, const PEERS: usize, const BYTES: usize, const FRAMES: usize>
    EngineTx<'id, PEERS, BYTES, FRAMES> for P
where
    P: PortBase<'id> + TxPort<TxList<PEERS>, Frame, <P as PortBase<'id>>::Caps, BYTES, FRAMES>,
{
}

/// The port an engine of `PEERS` peers runs on: the data plane's port and its transmit
/// side ([`EngineTx`]). The radio's life is not in it.
pub trait EnginePort<'id, const PEERS: usize, const BYTES: usize, const FRAMES: usize>:
    DataPlanePort<'id>
    + PortRates<'id>
    + EngineTx<'id, PEERS, BYTES, FRAMES>
    + TxTypes<Ack: AckSnr, BlockAck: BlockAckSnr>
{
}

impl<'id, P, const PEERS: usize, const BYTES: usize, const FRAMES: usize>
    EnginePort<'id, PEERS, BYTES, FRAMES> for P
where
    P: DataPlanePort<'id>
        + PortRates<'id>
        + EngineTx<'id, PEERS, BYTES, FRAMES>
        + TxTypes<Ack: AckSnr, BlockAck: BlockAckSnr>,
{
}

/// The serial of a link, its generation: each link is given the next, and the record
/// of a frame carries the one it was laid for, so that a frame of an ended
/// link is told from those of the link that holds. It wraps, and no two links that hold have one
/// ([`DataPlane::link`](crate::plane::DataPlane::link)): a frame waits for no 2^16 links to end.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct LinkSerial(u16);

impl LinkSerial {
    /// The generation before the first link.
    pub(crate) const BEFORE_ANY: Self = Self(0);

    /// The generation of the next link.
    #[must_use]
    pub(crate) const fn next(self) -> Self {
        Self(self.0.wrapping_add(1))
    }

    /// The generation of this number, for the cases of the wrap.
    #[cfg(test)]
    pub(crate) const fn of(number: u16) -> Self {
        Self(number)
    }
}

/// The record of one frame the engine laid: what its end and its
/// withdrawal need of it. A record is plain data; the port copies it and
/// never reads it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Frame {
    /// Its Sequence Number.
    pub(crate) sequence: SequenceNumber,
    /// The generation of the link it was written for: a frame of an ended
    /// link neither retries nor teaches.
    pub(crate) link: LinkSerial,
    /// The place that a key of its link lies in: what its chain names, when it is sealed.
    pub(crate) key: ChainKey,
    /// Whose packet number it has.
    pub(crate) number: PacketNumberOf,
    /// Its PSDU on the air as one MPDU: the MPDU, a protected one's CCMP
    /// MIC and the FCS.
    pub(crate) psdu: PsduOctets,
    /// When its MSDU was admitted, or it was written.
    pub(crate) admitted: Instant,
    /// What it is, with what went of it on the air.
    pub(crate) what: What,
}

/// What a frame is, with what went of it on the air.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum What {
    /// The network's MSDU.
    Msdu(Tries),
    /// What the engine wrote itself or its controller gave it.
    Own(OwnId, Tries),
}

/// Whose packet number a frame has.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PacketNumberOf {
    /// Nobody's: a frame of an open link has none, and one of a protected group has none until
    /// it is published.
    Nobody,
    /// This installation's of its link's key.
    Key(KeySerial),
}

impl PacketNumberOf {
    /// Of a frame laid with what was `drawn` for it.
    pub(crate) fn drawn(drawn: Option<Drawn>) -> Self {
        drawn.map_or(Self::Nobody, |drawn| Self::Key(drawn.under))
    }
}

/// The failed attempts of a frame, and whether it was sent in one.
///
/// SOURCE: IEEE Std 802.11-2024, 10.23.2.12.1: the retry count takes every failed transmission of the
/// frame, that of an RTS before it too, and an internal collision; the Retry bit is of a frame whose own acknowledgement
/// failed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Tries {
    /// Whether it may have reached a receiver.
    seen: Seen,
    /// The aggregates it went in: counted against the agreement's
    /// `AggregateRetry::attempts`. A miss of a client that fell asleep is none of the counts
    /// ([`Miss::Excused`]).
    aggregates: u8,
    /// Its attempts as a single MPDU in which it was on the air: they choose its plan's stage, so a
    /// slower rate follows only what the channel lost. A member that leaves the aggregates starts
    /// its plan from the first stage.
    sent: u8,
    /// Those in which it was not. With the others they are counted against its plan's
    /// transmissions.
    off_air: u8,
}

/// Whether a frame may have reached a receiver.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Seen {
    /// Nobody has seen its number.
    ByNobody,
    Maybe,
}

/// What an attempt of a frame came to that did not deliver it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Tried {
    /// It was none: nothing was sent, or nobody knows.
    Not,
    /// It counts, and the frame itself was not on the air: its RTS found no answer, or another queue
    /// of ours took its slot.
    OffAir,
    /// It went, or may have gone.
    Sent,
}

impl Tries {
    pub(crate) const NONE: Self = Self {
        seen: Seen::ByNobody,
        aggregates: 0,
        sent: 0,
        off_air: 0,
    };

    /// Whether the frame may have reached a receiver.
    #[optimize(speed)] pub(crate) const fn seen(self) -> bool {
        matches!(self.seen, Seen::Maybe)
    }

    /// The attempts as a single MPDU.
    #[optimize(speed)] pub(crate) const fn singles(self) -> u8 {
        self.sent.saturating_add(self.off_air)
    }

    /// Those of them in which the frame was on the air.
    pub(crate) const fn sent(self) -> u8 {
        self.sent
    }

    /// The same after one more attempt of the frame alone, `counts` of them.
    #[must_use]
    #[optimize(speed)] pub(crate) const fn single(self, tried: Tried, counts: u8) -> Self {
        let counted = match tried {
            Tried::Not => self,
            Tried::OffAir => Self {
                off_air: self.off_air.saturating_add(counts),
                ..self
            },
            Tried::Sent => Self {
                sent: self.sent.saturating_add(counts),
                ..self
            },
        };
        self.after(tried, counted)
    }

    /// The same after one more in an aggregate.
    #[must_use]
    #[optimize(speed)] const fn aggregate(self, tried: Tried, counts: u8) -> Self {
        let counted = Self {
            aggregates: self.aggregates.saturating_add(counts),
            ..self
        };
        self.after(tried, counted)
    }

    #[optimize(speed)] const fn after(self, tried: Tried, counted: Self) -> Self {
        match tried {
            Tried::Not => self,
            Tried::OffAir => counted,
            Tried::Sent => Self {
                seen: Seen::Maybe,
                ..counted
            },
        }
    }
}

impl Frame {
    /// Whether a transmission of it may have reached a receiver, as a
    /// single or in an aggregate.
    #[optimize(speed)] pub(crate) const fn reached_air(&self) -> bool {
        self.tries().seen()
    }

    /// Its failed attempts.
    #[optimize(speed)] pub(crate) const fn tries(&self) -> Tries {
        match self.what {
            What::Msdu(tries) | What::Own(_, tries) => tries,
        }
    }

    /// Since when it could go: it was laid, and its link's data was let go at `let_go`. Its
    /// MSDU's lifetime counts from here, so what waited for a client that slept is not old
    /// as the client asks for it.
    #[optimize(speed)] pub(crate) fn could_go(&self, let_go: Instant) -> Instant {
        self.admitted.max(let_go)
    }
}

impl Frame {
    /// The record of a frame that no engine reads: of a probe that lays its frames itself.
    pub const NONE: Self = Self {
        sequence: SequenceNumber::ZERO,
        link: LinkSerial::BEFORE_ANY,
        key: ChainKey::Pairwise(PairwiseAt::at(Index::<1>::FIRST)),
        number: PacketNumberOf::Nobody,
        psdu: PsduOctets::ZERO,
        admitted: Instant::EPOCH,
        what: What::Msdu(Tries::NONE),
    };
}

/// What an aggregate's end says of the attempt of its frames.
#[optimize(speed)] const fn aggregate_tried<B, D>(outcome: &AggregateOutcome<B, D>) -> Tried {
    match outcome {
        TxOutcome::Ended(AggregateEnd::Delivered { .. } | AggregateEnd::AckTimeout)
        | TxOutcome::Indeterminate(_) => Tried::Sent,
        TxOutcome::Ended(AggregateEnd::CtsTimeout | AggregateEnd::ContentionLimit) => Tried::OffAir,
        TxOutcome::Ended(AggregateEnd::AirDenied(_)) | TxOutcome::Withdrawn => Tried::Not,
    }
}

/// The same of a single's: its MPDU went on the air, or whether it went is not known.
#[optimize(speed)] pub(crate) const fn single_tried<A, D>(outcome: &SingleOutcome<A, D>) -> Tried {
    match outcome {
        TxOutcome::Ended(SingleEnd::Delivered(_) | SingleEnd::AckTimeout)
        | TxOutcome::Indeterminate(_) => Tried::Sent,
        TxOutcome::Ended(SingleEnd::CtsTimeout | SingleEnd::ContentionLimit) => Tried::OffAir,
        TxOutcome::Ended(SingleEnd::AirDenied(_)) | TxOutcome::Withdrawn => Tried::Not,
    }
}

/// Whether the end of `sent` moves the contention window of its category: a transmission does, or a
/// collision, and nothing else.
///
/// SOURCE: IEEE Std 802.11-2024, 10.23.2.2: the window stays where a backoff is invoked with
/// neither, reasons a), g) and h).
#[optimize(speed)] pub(crate) const fn moves_the_window<K, B, D>(sent: &Sent<K, B, D>) -> bool {
    let tried = match sent {
        Sent::Single { outcome, .. } => single_tried(outcome),
        Sent::Aggregate { outcome, .. } => aggregate_tried(outcome),
    };
    !matches!(tried, Tried::Not)
}

/// Whether `record`'s MSDU, of a link whose data was let go at `let_go`, outlived `lifetime`,
/// its access category's, at `now`: no further attempt is made then (IEEE Std 802.11-2024,
/// 10.23.2.12.1; the attribute is dot11EDCATableMSDULifetime at a station and
/// dot11QAPEDCATableMSDULifetime at an access point).
///
/// DEPARTURE: IEEE Std 802.11-2024, 10.23.2.12.1, starts the timer as the MSDU is passed to the MAC. Ours
/// counts from when the frame could go ([`Frame::could_go`]): it was laid, and its link's data was
/// let go. What waited for a client that slept would else be old as the client asks for it, while
/// 11.2.3.10 lets no aging discard a frame that is buffered for a client before the client's listen
/// interval is over; and how long the network keeps what it has not given is the network's. The
/// owner's word, 2026-12-26.
#[optimize(speed)] pub(crate) fn expired(record: &Frame, let_go: Instant, now: Instant, lifetime: Duration) -> bool {
    now.checked_duration_since(record.could_go(let_go))
        .is_some_and(|age| age >= lifetime)
}

/// When a chain's end is settled.
pub enum Settling<'s, Caps> {
    /// While the data runs, at `now`: its frames' fates as the end tells
    /// them, every frame kept until its access category's MSDU lifetime in
    /// `edca`.
    Running {
        now: Instant,
        edca: &'s SupportedEdca<Caps>,
    },
    /// At the radio's stop, which ended every chain on the air: each of
    /// its frames is lost with its fate unknown, and leaves.
    Resting,
}

/// What a settlement reads of the link of a frame, while that holds.
#[derive(Clone, Copy)]
pub(crate) struct Holds {
    /// How often a frame a BlockAck missed is retried.
    pub(crate) retry: Option<AggregateRetry>,
    /// Since when its data goes.
    pub(crate) let_go: Instant,
    pub(crate) miss: Miss,
    pub(crate) believes: Believes,
    /// Whether the agreement that the chain went under still runs.
    pub(crate) under: Under,
    /// How a frame of the controller's goes, while it is not given up.
    pub(crate) manner: Option<Manner>,
}

/// Of which numbers a BlockAck of the TID is believed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Believes {
    /// Of those up to the newest that was on the air under the agreement that runs.
    UpTo(SequenceNumber),
    /// Of all: no agreement runs, so nothing is sent again.
    All,
}

/// Whether a chain was on the air.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WasOnAir {
    /// No frame of it: the air was denied, its RTS found no answer, or it was withdrawn before.
    No,
    /// It was, or nobody knows.
    Maybe,
}

/// What a chain that is on the air went under.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum Under {
    /// The agreement that runs, or none.
    #[default]
    Runs,
    /// An agreement that ended since. What it leaves unacknowledged is discarded (IEEE Std
    /// 802.11-2024, 11.5.3.4).
    Ended,
}

/// What a chain comes to that no response answered.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum Miss {
    /// An attempt of its frames, and a lesson for the rates.
    #[default]
    Counts,
    /// Neither: the client fell asleep under it, and says nothing of the rate or of the
    /// frames. The category's window moves as after any miss.
    ///
    /// DEPARTURE: IEEE Std 802.11-2024, 10.23.2.12.1, counts every failed transmission of an MSDU. We
    /// do not count this one.
    /// What is buffered for a client that sleeps stays until it asks (11.2.3.6, a) and h)), and a
    /// miss that its sleep made is no word of the frame. Every scan of a phone begins so. The owner's
    /// word, 2026-12-26.
    /// What this leaves open: a client that falls asleep under each chain keeps its frame
    /// each time, until the MSDU's lifetime ends it at a settlement.
    Excused,
}

/// A chain's end as both forms settle it: its frames' fates, asked frame
/// by frame by the port ([`Settlement`]), told to the events, and the
/// tally the engine charges and teaches after.
pub(crate) struct ChainEnd<'a, Caps, E, C, T, K, B, D, const PEERS: usize> {
    /// The queue the chain went from.
    queue: QueueId<PEERS>,
    sent: Sent<K, B, D>,
    settling: Settling<'a, Caps>,
    /// The link of a record, while it still holds.
    current: C,
    /// The transmissions a single's retry plan makes now.
    budget: T,
    events: &'a mut E,
    tally: Tally,
}

/// Whether a chain's frames were all of links that still hold.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum ChainLink {
    /// Every frame so far is of a link that holds.
    #[default]
    Current,
    /// Frames of an ended link went in it, and what became of its MSDUs. They stand apart from the tally: they are
    /// told of, and move and teach nothing.
    Ended { acknowledged: u8, lost: u8 },
}

impl ChainLink {
    /// How many of an ended link's MSDUs were acknowledged, and how many were lost.
    #[optimize(speed)] const fn of_the_ended(self) -> (u8, u8) {
        match self {
            Self::Current => (0, 0),
            Self::Ended { acknowledged, lost } => (acknowledged, lost),
        }
    }
}

/// Whether a chain's frames were all at their first transmission.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum Transmission {
    /// Every frame so far went for the first time.
    #[default]
    First,
    /// A frame went again.
    Retried,
}

/// What a chain's frames came to.
#[derive(Clone, Copy, Debug, Default)]
struct Tally {
    /// The frames asked, each a position of the chain: at most a frame
    /// set's 64.
    went: u8,
    /// Where its TID's window moves.
    moves: Moves,
    /// Whether a frame of an ended link went in it.
    chain_link: ChainLink,
    delivered: u8,
    dropped: u8,
    kept: u8,
    /// The positions this end left unacknowledged.
    missed: FrameSet,
    /// Whether every frame was at its first transmission.
    transmission: Transmission,
    /// What it comes to that nothing answered it.
    miss: Miss,
    says: Says,
    /// The frames before the start of the BlockAck that answered.
    not_told: u8,
    /// The PSDU its frames went in.
    psdu: Psdu,
    /// What the data frame that went alone was given up after, if it was.
    given_up: GivenUp,
    /// Its attempts on the air alone.
    sent: u8,
    /// What became of a frame of the controller's, which goes alone.
    given: Came,
}

/// Whether the answer to a chain says anything of its frames.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum Says {
    #[default]
    OfThem,
    /// Its recipient's window is past them ([`Told::Past`]): no lesson for the rates either.
    Nothing,
}

/// The PSDU a chain went in, as its frames are asked in their order.
#[derive(Clone, Copy, Debug, Default)]
enum Psdu {
    /// No frame was asked.
    #[default]
    Nothing,
    /// One MPDU's.
    Single(PsduOctets),
    /// The A-MPDU of the frames so far.
    Aggregate(AmpduLength),
}

impl Psdu {
    /// Its octets.
    #[optimize(speed)] const fn octets(self) -> PsduOctets {
        match self {
            Self::Nothing => PsduOctets::ZERO,
            Self::Single(octets) => octets,
            Self::Aggregate(length) => length.octets(),
        }
    }
}

/// Where a chain's frames move their TID's window.
#[derive(Clone, Copy, Debug, Default)]
enum Moves {
    /// No frame left or was kept: the window stays.
    #[default]
    Stays,
    /// Frames left and none was kept: the window moves past the last.
    Left(SequenceNumber),
    /// A frame was kept for a retry: the window moves to the oldest kept.
    Kept(SequenceNumber),
}

impl Moves {
    /// The chain's frame `sequence` left.
    const fn left(self, sequence: SequenceNumber) -> Self {
        match self {
            Self::Stays | Self::Left(_) => Self::Left(sequence),
            kept @ Self::Kept(_) => kept,
        }
    }

    /// The chain's frame `sequence` was kept for a retry: the first kept
    /// is the oldest.
    const fn kept(self, sequence: SequenceNumber) -> Self {
        match self {
            Self::Stays | Self::Left(_) => Self::Kept(sequence),
            kept @ Self::Kept(_) => kept,
        }
    }

    /// The number the window moves to; `None` when it stays.
    #[optimize(speed)] fn window_to(self) -> Option<SequenceNumber> {
        match self {
            Self::Stays => None,
            Self::Left(last) => Some(last.wrapping_add(1)),
            Self::Kept(oldest) => Some(oldest),
        }
    }
}

impl<'a, Caps, E, C, T, K, B, D, const PEERS: usize> ChainEnd<'a, Caps, E, C, T, K, B, D, PEERS> {
    /// The end of `sent`, settled as `settling` says: `current` tells a
    /// record of a link that still holds, `budget` the transmissions of a
    /// single's plan.
    #[optimize(speed)] pub(crate) fn new(
        queue: QueueId<PEERS>,
        sent: Sent<K, B, D>,
        settling: Settling<'a, Caps>,
        current: C,
        budget: T,
        events: &'a mut E,
    ) -> Self {
        Self {
            queue,
            sent,
            settling,
            current,
            budget,
            events,
            tally: Tally::default(),
        }
    }
}

impl<'a, Caps, E, C, T, K, B, D, const PEERS: usize> Settlement<Frame>
    for ChainEnd<'a, Caps, E, C, T, K, B, D, PEERS>
where
    Caps: Ieee80211Capabilities,
    E: EventSink<DataEvent>,
    C: Fn(QueueId<PEERS>, &Frame) -> Option<Holds>,
    T: FnMut(PpduPlan<PEERS>) -> u16,
{
    #[optimize(speed)] fn frame(&mut self, record: &mut Frame) -> Delivery {
        self.settled(record)
    }

    fn left(&mut self, record: &mut Frame) {
        // The one who let the ready chain go found the link current and the frame acknowledged.
        let _: Index<CHAIN_FRAMES> = self.goes(record);
        let tries = match &self.sent {
            Sent::Single { .. } => record.tries().single(Tried::Sent, 1),
            Sent::Aggregate { .. } => record.tries().aggregate(Tried::Sent, 1),
        };
        let tally = &mut self.tally;
        if record.reached_air() {
            tally.transmission = Transmission::Retried;
        }
        record.what = What::Msdu(tries);
        tally.miss = Miss::Counts;
        tally.sent = tries.sent();
        tally.delivered = tally.delivered.saturating_add(1);
        tally.moves = tally.moves.left(record.sequence);
    }

    fn retry(&mut self, record: &Frame, mpdu: &mut [u8]) {
        // A transmission of the frame went without its ACK: its next send
        // is a retransmission (IEEE Std 802.11-2024, 9.2.4.1.6). A frame
        // whose MPDU never reached the air (a CTS timeout before it) goes
        // as it was. The MPDU the book lends holds its two Frame Control
        // octets; a shorter one keeps what it holds.
        //
        // What waits says of no more: a publication to a client that sleeps
        // writes it, and to one that listens the bit is zero (11.2.3.6, h)).
        if let Some(field) = mpdu.first_chunk_mut::<2>() {
            set_more_data(field, BufferedTraffic::Clear);
            if record.reached_air() {
                set_retry_bit(field);
            }
        }
    }
}

impl<'a, Caps, E, C, T, K, B, D, const PEERS: usize> ChainEnd<'a, Caps, E, C, T, K, B, D, PEERS>
where
    Caps: Ieee80211Capabilities,
    E: EventSink<DataEvent>,
    C: Fn(QueueId<PEERS>, &Frame) -> Option<Holds>,
    T: FnMut(PpduPlan<PEERS>) -> u16,
{
    /// The chain's next frame is counted, and its octets: its position in the chain.
    #[optimize(speed)] fn goes(&mut self, record: &Frame) -> Index<CHAIN_FRAMES> {
        let tally = &mut self.tally;
        // A chain has no more.
        let position = Index::residue(usize::from(tally.went));
        tally.went = tally.went.saturating_add(1);
        tally.psdu = match (&self.sent, tally.psdu) {
            (Sent::Single { .. }, _) => Psdu::Single(record.psdu),
            // The chain's frames in its order, at the minimum it went with:
            // the length its publication counted.
            (Sent::Aggregate { went, .. }, Psdu::Aggregate(length)) => {
                Psdu::Aggregate(length.with(length.empty_delimiters(went.minimum), record.psdu))
            }
            (Sent::Aggregate { .. }, Psdu::Nothing | Psdu::Single(_)) => {
                Psdu::Aggregate(AmpduLength::of_head(record.psdu))
            }
        };
        position
    }

    /// The chain's next frame: whether it leaves.
    #[optimize(speed)] fn settled(&mut self, record: &mut Frame) -> Delivery {
        let position = self.goes(record);
        let tally = &mut self.tally;
        let (now, edca) = match self.settling {
            Settling::Running { now, edca } => (now, edca),
            Settling::Resting => {
                // The stop ended the chain on the air: what came of it is
                // not known.
                if let What::Msdu(_) = record.what {
                    report(self.events, || DataEvent::DataLost(DataLoss::Indeterminate));
                }
                return Delivery::Leaves;
            }
        };
        let Some(link) = (self.current)(self.queue, record) else {
            // An ended link's frame neither retries nor moves a window.
            let (mut acknowledged, mut lost) = tally.chain_link.of_the_ended();
            match (record.what, &self.sent) {
                // Its controller hears what came of its own all the same.
                (What::Own(id, _), Sent::Single { outcome, .. }) => {
                    tally.given = came(record, id, (outcome, single_tried(outcome)), None, now);
                }
                (What::Msdu(_), sent) => match of_an_ended_link(sent, record.sequence) {
                    Ok(()) => acknowledged = acknowledged.saturating_add(1),
                    Err(loss) => {
                        report(self.events, || DataEvent::DataLost(loss));
                        lost = lost.saturating_add(1);
                    }
                },
                (_, _) => {}
            }
            tally.chain_link = ChainLink::Ended { acknowledged, lost };
            return Delivery::Leaves;
        };
        if record.reached_air() {
            tally.transmission = Transmission::Retried;
        }
        let (tried, answered) = match &self.sent {
            Sent::Single { outcome, .. } => (single_tried(outcome), outcome.is_delivered()),
            Sent::Aggregate { outcome, .. } => (
                aggregate_tried(outcome),
                matches!(outcome, TxOutcome::Ended(AggregateEnd::Delivered { .. })),
            ),
        };
        if let (What::Own(id, _), Sent::Single { outcome, .. }) = (record.what, &self.sent) {
            // EAPOL behind its TID's data: its number moves the window as theirs do.
            let came = came(record, id, (outcome, tried), link.manner, now);
            tally.given = came;
            return match came {
                Came::Stays(..) => {
                    tally.kept = tally.kept.saturating_add(1);
                    tally.moves = tally.moves.kept(record.sequence);
                    Delivery::Kept
                }
                Came::Left(..) | Came::Went(_) | Came::Nothing => {
                    if answered {
                        tally.delivered = tally.delivered.saturating_add(1);
                    } else {
                        tally.dropped = tally.dropped.saturating_add(1);
                    }
                    tally.moves = tally.moves.left(record.sequence);
                    Delivery::Leaves
                }
            };
        }
        tally.miss = if answered { Miss::Counts } else { link.miss };
        // A frame goes once a publication: its count of the publication's
        // kind takes each failed attempt, this one included, unless its miss is excused.
        let counts = u8::from(tally.miss == Miss::Counts);
        let tries = match &self.sent {
            Sent::Single { .. } => record.tries().single(tried, counts),
            Sent::Aggregate { .. } => record.tries().aggregate(tried, counts),
        };
        record.what = What::Msdu(tries);
        tally.sent = tries.sent();
        let delivered = match &self.sent {
            Sent::Single { .. } => answered,
            Sent::Aggregate { outcome, .. } => match outcome {
                // The BlockAck names sequence numbers, not positions: a
                // frame kept from an earlier chain leaves a gap before
                // the younger ones it goes with.
                TxOutcome::Ended(AggregateEnd::Delivered { report, .. }) => {
                    let told = match link.believes {
                        Believes::UpTo(newest) => Told::of(*report, newest),
                        Believes::All => Told::OfThem(*report),
                    };
                    if let Told::Past(_) = told {
                        tally.says = Says::Nothing;
                    }
                    let of_it = told.of_frame(record.sequence);
                    if of_it == block_ack::Fate::NotTold {
                        tally.not_told = tally.not_told.saturating_add(1);
                    }
                    of_it == block_ack::Fate::Delivered
                }
                _ => false,
            },
        };
        if delivered {
            tally.delivered = tally.delivered.saturating_add(1);
            tally.moves = tally.moves.left(record.sequence);
            return Delivery::Leaves;
        }
        tally.missed = tally.missed.union(FrameSet::only(position));
        let loss = match &self.sent {
            // Its agreement ended under it: it is not sent again, alone or under the next one.
            _ if link.under == Under::Ended => Some(DataLoss::LeftBehind),
            Sent::Single {
                outcome: TxOutcome::Indeterminate(_),
                ..
            }
            | Sent::Aggregate {
                outcome: TxOutcome::Indeterminate(_),
                ..
            } => Some(DataLoss::Indeterminate),
            _ if expired(
                record,
                link.let_go,
                now,
                edca.msdu_lifetime(self.queue.category()),
            ) =>
            {
                Some(DataLoss::Expired)
            }
            // A single's plan: its transmissions ran out.
            Sent::Single { .. } => (u16::from(tries.singles())
                >= (self.budget)(PpduPlan::data(self.queue)))
            .then_some(DataLoss::RetryLimit),
            Sent::Aggregate { .. } => link
                .retry
                .is_none_or(|retry| tries.aggregates >= retry.attempts)
                .then_some(DataLoss::RetryLimit),
        };
        match loss {
            Some(loss) => {
                report(self.events, || DataEvent::DataLost(loss));
                tally.given_up = GivenUp::of(loss, tries);
                tally.dropped = tally.dropped.saturating_add(1);
                tally.moves = tally.moves.left(record.sequence);
                Delivery::Leaves
            }
            None => {
                tally.kept = tally.kept.saturating_add(1);
                tally.moves = tally.moves.kept(record.sequence);
                Delivery::Kept
            }
        }
    }
}

/// Where a chain's end moves its access category's contention window
/// (IEEE Std 802.11-2024, 10.23.2.2).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NextWindow {
    /// Back to ECWmin: a frame of it was delivered, or it asked for no answer.
    Least,
    /// Back to ECWmin too, but behind an end like a failure's: nothing was delivered, and what it was of was given
    /// up. The next draw counts from its start ([`CountsFrom`](oer_protocols_ieee80211_contracts_lower_mac::CountsFrom)).
    GivenUp,
    /// Doubled, at most ECWmax: nothing was delivered and a frame is kept
    /// for a retry.
    Widened,
    /// Where it is: there was neither a transmission nor a collision.
    Stays,
}

/// What a chain's end came to, read once its frames were asked.
#[derive(Clone, Copy, Debug)]
pub struct Ended<K, B, D, const PEERS: usize> {
    /// The queue the chain went from.
    pub queue: QueueId<PEERS>,
    /// Where its category's contention window moves.
    pub window: NextWindow,
    /// What one attempt cost on the air.
    pub cost: TxEstimate,
    /// What the end teaches the rate selection; `None` for a chain of an
    /// ended link, at the radio's stop, for an aggregate that a client missed as it fell asleep, and
    /// for a frame alone that did not leave with it.
    pub lesson: Option<RateLesson<K, B, D>>,
    /// Frames delivered.
    pub delivered: u8,
    /// Frames dropped.
    pub dropped: u8,
    /// Frames kept for a retry.
    pub kept: u8,
    /// The number its TID's window moves to: the oldest kept, else the one
    /// after the last that left; `None` when it was not current.
    pub window_to: Option<SequenceNumber>,
    /// Whether its frames were on the air.
    pub was: WasOnAir,
    /// The BlockAck that answered it, when it was an aggregate.
    pub report: Option<BlockAckReport>,
    /// What became of a frame of the controller's; nothing of a chain of data.
    pub(crate) given: Came,
}

impl<Caps, E, C, T, K, B, D, const PEERS: usize> ChainEnd<'_, Caps, E, C, T, K, B, D, PEERS>
where
    E: EventSink<DataEvent>,
    K: Copy,
    B: Copy,
    D: Copy,
{
    /// The tally of the end: its cost, from the single's plan or the
    /// aggregate's octets, its lesson and its window's head.
    #[optimize(speed)] pub(crate) fn ended(self) -> Ended<K, B, D, PEERS> {
        let Self {
            queue,
            sent,
            settling,
            events,
            tally,
            ..
        } = self;
        let window = if !moves_the_window(&sent) {
            NextWindow::Stays
        } else if tally.delivered == 0 && tally.kept > 0 {
            NextWindow::Widened
        } else if tally.delivered == 0 && tally.dropped > 0 {
            NextWindow::GivenUp
        } else {
            NextWindow::Least
        };
        let cost = match &sent {
            Sent::Single { went, outcome } => single_cost(went, tally.psdu.octets(), outcome),
            Sent::Aggregate { went, outcome } => aggregate_cost(went, tally.psdu.octets(), outcome),
        };
        let current =
            matches!(settling, Settling::Running { .. }) && tally.chain_link == ChainLink::Current;
        let miss = tally.miss;
        let tried = match &sent {
            Sent::Single { outcome, .. } => single_tried(outcome),
            Sent::Aggregate { outcome, .. } => aggregate_tried(outcome),
        };
        let was = match tried {
            Tried::Sent => WasOnAir::Maybe,
            Tried::Not | Tried::OffAir => WasOnAir::No,
        };
        let report_of = match &sent {
            Sent::Aggregate {
                outcome: TxOutcome::Ended(AggregateEnd::Delivered { report, .. }),
                ..
            } => Some(*report),
            Sent::Aggregate { .. } | Sent::Single { .. } => None,
        };
        let (acknowledged, lost) = tally.chain_link.of_the_ended();
        let lesson = match sent {
            // It is told as any other, and teaches nothing of a peer that is gone. A group's says nothing of one.
            Sent::Single { went, outcome } if acknowledged != 0 || lost != 0 => {
                if !matches!(went.single, Single::Unanswered(_)) {
                    let (tid, end) = (queue.tid(), alone_end(&outcome));
                    report(events, || DataEvent::AloneSettled { tid, end });
                }
                None
            }
            Sent::Aggregate { went, outcome } if acknowledged != 0 || lost != 0 => {
                let settled = AggregateSettled {
                    tid: queue.tid(),
                    answered: matches!(outcome, TxOutcome::Ended(AggregateEnd::Delivered { .. })),
                    members: tally.went,
                    acknowledged: tally.delivered.saturating_add(acknowledged),
                    retried: tally.kept,
                    dropped: tally.dropped.saturating_add(lost),
                    holes: None,
                    rate: rate_on_air(went.rate, &outcome),
                };
                report(events, || DataEvent::AggregateSettled(settled));
                None
            }
            _ if !current => None,
            // A frame of the controller's goes at a rate that nothing teaches.
            Sent::Single { .. } if !matches!(tally.given, Came::Nothing) => None,
            Sent::Single { went, outcome } => {
                // A group's says nothing of a peer.
                if !matches!(went.single, Single::Unanswered(_)) {
                    let (tid, end) = (queue.tid(), alone_end(&outcome));
                    report(events, || DataEvent::AloneSettled { tid, end });
                }
                alone_lesson(&tally, outcome)
            }
            Sent::Aggregate { went, outcome } => {
                let answered = matches!(outcome, TxOutcome::Ended(AggregateEnd::Delivered { .. }));
                let settled = AggregateSettled {
                    tid: queue.tid(),
                    answered,
                    members: tally.went,
                    acknowledged: tally.delivered,
                    retried: tally.kept,
                    dropped: tally.dropped,
                    holes: (tally.transmission == Transmission::First && answered)
                        .then_some(tally.missed),
                    rate: rate_on_air(went.rate, &outcome),
                };
                report(events, || DataEvent::AggregateSettled(settled));
                if tally.not_told != 0 {
                    report(events, || DataEvent::BlockAckStartsAhead {
                        tid: queue.tid(),
                        frames: tally.not_told,
                    });
                }
                // It is told as any end; the lesson alone is withheld.
                NonZeroU16::new(u16::from(tally.went))
                    .filter(|_| miss == Miss::Counts && tally.says == Says::OfThem)
                    .and_then(|went| BlockAckTally::new(went, u16::from(tally.delivered)).ok())
                    .map(|tally| RateLesson::Aggregate { tally, outcome })
            }
        };
        Ended {
            queue,
            window,
            cost,
            lesson,
            delivered: tally.delivered,
            dropped: tally.dropped,
            kept: tally.kept,
            window_to: tally.moves.window_to().filter(|_| current),
            was,
            report: report_of,
            given: tally.given,
        }
    }
}

/// What became of the MSDU `sequence` of a link that ended while its chain was on the air: acknowledged, or why it is
/// lost, since nothing of an ended link goes again. Whether the answer may be believed was the link's to say, and it is
/// gone: a false one is of a count alone here.
fn of_an_ended_link<K, B, D>(
    sent: &Sent<K, B, D>,
    sequence: SequenceNumber,
) -> Result<(), DataLoss> {
    let acknowledged = match sent {
        Sent::Single { outcome, .. } => outcome.is_delivered(),
        Sent::Aggregate {
            outcome: TxOutcome::Ended(AggregateEnd::Delivered { report, .. }),
            ..
        } => Told::OfThem(*report).of_frame(sequence) == block_ack::Fate::Delivered,
        Sent::Aggregate { .. } => false,
    };
    match sent {
        _ if acknowledged => Ok(()),
        Sent::Single {
            outcome: TxOutcome::Indeterminate(_),
            ..
        }
        | Sent::Aggregate {
            outcome: TxOutcome::Indeterminate(_),
            ..
        } => Err(DataLoss::Indeterminate),
        Sent::Single { .. } | Sent::Aggregate { .. } => Err(DataLoss::LeftBehind),
    }
}

/// `rate` where an aggregate of `outcome` reached the air.
const fn rate_on_air<B, D>(rate: PhyRate, outcome: &AggregateOutcome<B, D>) -> Option<PhyRate> {
    match outcome {
        TxOutcome::Ended(AggregateEnd::Delivered { .. } | AggregateEnd::AckTimeout) => Some(rate),
        _ => None,
    }
}

/// What a data frame that went alone teaches, when it left as its chain ended with `outcome`.
fn alone_lesson<K, B, D>(
    tally: &Tally,
    outcome: SingleOutcome<K, D>,
) -> Option<RateLesson<K, B, D>> {
    if let TxOutcome::Ended(SingleEnd::Delivered(response)) = outcome {
        let left = AloneLeft::Delivered(response);
        return NonZeroU16::new(tally.sent.into())
            .map(|attempts| RateLesson::Single { attempts, left });
    }
    match tally.given_up {
        GivenUp::Unheard => None,
        GivenUp::After(attempts) => Some(RateLesson::Single {
            attempts,
            left: AloneLeft::GivenUp,
        }),
    }
}

/// How a chain of one data frame ended, as it is told.
#[optimize(speed)] const fn alone_end<A, D>(outcome: &SingleOutcome<A, D>) -> AloneEnd {
    match outcome {
        TxOutcome::Ended(SingleEnd::Delivered(_)) => AloneEnd::Acknowledged,
        TxOutcome::Ended(SingleEnd::AckTimeout) => AloneEnd::Unanswered,
        TxOutcome::Ended(SingleEnd::CtsTimeout | SingleEnd::AirDenied(_)) => AloneEnd::NoAir,
        TxOutcome::Ended(SingleEnd::ContentionLimit) => AloneEnd::Collided,
        TxOutcome::Withdrawn => AloneEnd::Withdrawn,
        TxOutcome::Indeterminate(_) => AloneEnd::Unknown,
    }
}

/// A chain's end, of either kind of list.
enum End<A, B> {
    Data(A),
    Own(B),
}

impl<A: Settlement<Frame>, B: Settlement<Frame>> Settlement<Frame> for End<A, B> {
    fn left(&mut self, record: &mut Frame) {
        match self {
            Self::Data(end) => end.left(record),
            Self::Own(end) => end.left(record),
        }
    }

    #[optimize(speed)] fn frame(&mut self, record: &mut Frame) -> Delivery {
        match self {
            Self::Data(end) => end.frame(record),
            Self::Own(end) => end.frame(record),
        }
    }

    fn retry(&mut self, record: &Frame, mpdu: &mut [u8]) {
        match self {
            Self::Data(end) => end.retry(record, mpdu),
            Self::Own(end) => end.retry(record, mpdu),
        }
    }
}

/// What the end of a chain came to, of either kind of list.
#[derive(Clone, Copy, Debug)]
pub enum Settled<K, B, D, const PEERS: usize> {
    Data(Ended<K, B, D, PEERS>),
    Own(OwnEnded),
}

/// How a settlement reads what the engine wrote itself: how the interface of a role settles, and
/// how a record's frame goes, while it is not given up.
pub(crate) struct OwnReads<S, C> {
    pub(crate) settling: S,
    pub(crate) manner: C,
}

/// Settle the first chain the port ended, as `settling` says of its
/// queue: its tally;
/// `None` while no chain ended. What the engine wrote itself is settled as `own` says. `current` gives a record's
/// link while that still holds; `budget` the transmissions a single's retry plan makes, as
/// the policy gives it now (the plan is asked at each publication, and its
/// end at the settlement, so both read the plan as it is then). `next` says whether the chain that is
/// ready behind it goes first ([`TxPort::settle`]).
#[optimize(speed)] pub(crate) fn settle_one<
    'id,
    'e,
    P,
    S,
    C,
    T,
    E,
    OS,
    OC,
    const PEERS: usize,
    const BYTES: usize,
    const FRAMES: usize,
>(
    port: &mut P,
    settling: S,
    current: C,
    budget: T,
    own: OwnReads<OS, OC>,
    next: impl FnOnce(Behind<'_, TxList<PEERS>, Frame, SentOf<P>>) -> Option<Start<P::Caps>>,
    events: &'e mut E,
) -> Option<Settled<P::Ack, P::BlockAck, P::Denial, PEERS>>
where
    P: EngineTx<'id, PEERS, BYTES, FRAMES>,
    P::Ack: Copy,
    P::BlockAck: Copy,
    P::Denial: Copy,
    P::Caps: 'e,
    S: FnOnce(QueueId<PEERS>) -> Settling<'e, P::Caps>,
    C: Fn(QueueId<PEERS>, &Frame) -> Option<Holds>,
    T: FnMut(PpduPlan<PEERS>) -> u16,
    OS: FnOnce(VifRole) -> Settling<'e, P::Caps>,
    OC: Fn(VifRole, &Frame) -> Option<Manner>,
    E: EventSink<DataEvent>,
{
    let OwnReads {
        settling: own_settling,
        manner,
    } = own;
    let end = port.settle(next, |list, sent: SentOf<P>| match list {
        TxList::Data(queue) => End::Data(ChainEnd::new(
            queue,
            sent,
            settling(queue),
            current,
            budget,
            events,
        )),
        TxList::Own(role, list) => End::Own(OwnEnd::new(
            (role, list.contender()),
            sent,
            own_settling(role),
            move |record: &Frame| manner(role, record),
        )),
    })?;
    Some(match end {
        End::Data(end) => Settled::Data(end.ended()),
        End::Own(end) => Settled::Own(end.ended()),
    })
}

/// Whether each frame of the chain `ended` was acknowledged, as its settlement would read `sent`: of a
/// frame alone its ACK; of an aggregate a BlockAck that names each and says nothing of a number that
/// never went. `holds` is what its link says of its first frame.
///
/// The numbers of the chain are a run: one with a gap, as a retry leaves, is settled first.
pub(crate) fn whole<K, B, D, Q>(
    ended: &Frames<'_, Q, Frame>,
    sent: &Sent<K, B, D>,
    holds: Holds,
) -> bool {
    if !matches!(ended.head.what, What::Msdu(_))
        || holds.under == Under::Ended
        || holds.miss != Miss::Counts
    {
        return false;
    }
    match sent {
        Sent::Single { outcome, .. } => matches!(
            outcome,
            TxOutcome::Ended(SingleEnd::Delivered(SingleResponse::Ack(_)))
        ),
        Sent::Aggregate {
            outcome: TxOutcome::Ended(AggregateEnd::Delivered { report, .. }),
            ..
        } => {
            let Believes::UpTo(newest) = holds.believes else {
                return false;
            };
            let first = ended.head.sequence;
            let run = usize::from(first.forward_distance(ended.last.sequence)).saturating_add(1);
            // Where the chain's first bit lies in the bitmap; past it for a number before its start.
            let at = usize::from(report.start_sequence.forward_distance(first));
            let all = FrameSet::prefix(ended.count).bits();
            // The bitmap from its bit `at` on; the two questions of it are shifts, and no walk.
            let bits = |at: usize| {
                let at = u32::try_from(at).unwrap_or(u32::MAX);
                report.bitmap.checked_shr(at).unwrap_or(0)
            };
            run == ended.count.get()
                && at.saturating_add(run) <= CHAIN_FRAMES
                && bits(at) & all == all
                && matches!(Told::of(*report, newest), Told::OfThem(_))
                // None of a number that did not go.
                && bits(usize::from(
                    report
                        .start_sequence
                        .forward_distance(newest.wrapping_add(1)),
                )) == 0
        }
        Sent::Aggregate { .. } => false,
    }
}

/// Withdraw every frame of `queue` that waits, each lost as left behind: at
/// most `FRAMES`, the port's buffers. What is in a chain out leaves at its
/// settlement.
pub(crate) fn withdraw_waiting<
    'id,
    P,
    E,
    const PEERS: usize,
    const BYTES: usize,
    const FRAMES: usize,
>(
    port: &mut P,
    queue: QueueId<PEERS>,
    events: &mut E,
    mut each: impl FnMut(Frame),
) where
    P: EngineTx<'id, PEERS, BYTES, FRAMES>,
    E: EventSink<DataEvent>,
{
    for _ in 0..FRAMES {
        let Some(record) = port.withdraw(queue.list()) else {
            return;
        };
        // Of what is none of the network's its writer is told.
        if let What::Msdu(_) = record.what {
            report(events, || DataEvent::DataLost(DataLoss::LeftBehind));
        }
        each(record);
    }
}

/// Withdraw the MSDUs at the head of `list` that were sent and wait for their retry, each left
/// behind: they lie before all that was not.
pub(crate) fn withdraw_sent<
    'id,
    P,
    E,
    const PEERS: usize,
    const BYTES: usize,
    const FRAMES: usize,
>(
    port: &mut P,
    list: TxList<PEERS>,
    events: &mut E,
) where
    P: EngineTx<'id, PEERS, BYTES, FRAMES>,
    E: EventSink<DataEvent>,
{
    let mut sent = 0_usize;
    let mut goes_on = true;
    port.rewrite(list, |record, _| {
        goes_on &= matches!(record.what, What::Msdu(tries) if tries.seen());
        sent = sent.saturating_add(usize::from(goes_on));
    });
    for _ in 0..sent {
        if port.withdraw(list).is_some() {
            report(events, || DataEvent::DataLost(DataLoss::LeftBehind));
        }
    }
}

/// Whether a frame of `queue` waits in the port, or a buffer is lent for one.
pub(crate) fn engaged<'id, P, const PEERS: usize, const BYTES: usize, const FRAMES: usize>(
    port: &P,
    queue: QueueId<PEERS>,
) -> bool
where
    P: EngineTx<'id, PEERS, BYTES, FRAMES>,
{
    let now = port.queue(queue.list());
    now.waiting().get() != 0 || now.lent.get() != 0
}

/// What a frame that left without its delivery says to its peer's rate controller.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum GivenUp {
    /// Nothing: it was never on the air alone, or left for a reason of the engine's.
    #[default]
    Unheard,
    /// Its plan or its time ran out, and it was so often on the air alone.
    After(NonZeroU16),
}

impl GivenUp {
    /// Of an MSDU that `loss` took after `tries`.
    pub(crate) fn of(loss: DataLoss, tries: Tries) -> Self {
        match (loss, NonZeroU16::new(tries.sent().into())) {
            (DataLoss::Expired | DataLoss::RetryLimit, Some(attempts)) => Self::After(attempts),
            _ => Self::Unheard,
        }
    }
}

/// What came of publishing one queue's head.
pub enum Attempt {
    /// A chain went.
    Went,
    /// Its hardware queue has a chain out.
    Busy,
    /// The head is not to go any more, and was withdrawn: the next is asked.
    Dropped(GivenUp),
    /// Nothing of the queue goes now.
    Waits,
}

/// Which queues of a category are asked behind an attempt at one.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Asked {
    /// None: the category's hardware queue has its chain.
    NoMore,
    /// All but that one.
    Others,
    /// That one too.
    All,
}

/// Publish, an access category after another, of the queues with a frame that
/// waits the one `choose` names; one that cannot go now makes room for the
/// next. `goes` tells the queues that may go.
///
/// Longest run of a category: a pass takes a frame from the port or a queue
/// from the set, or is the last.
#[optimize(speed)] pub(crate) fn publish_chosen<'id, P, const PEERS: usize, const BYTES: usize, const FRAMES: usize>(
    port: &mut P,
    goes: impl Fn(QueueId<PEERS>) -> bool,
    choose: impl Fn(&QueueSet<PEERS>) -> Option<QueueId<PEERS>>,
    mut attempt: impl FnMut(&mut P, QueueId<PEERS>) -> Attempt,
) -> Publishing
where
    P: EngineTx<'id, PEERS, BYTES, FRAMES>,
{
    let mut went = Publishing::Nothing;
    // Of a category that the port holds nothing of nothing waits, and no publication lays a frame.
    let held = port.held().data.of_any();
    // An attempt at `queue`, and what of it is asked next.
    let mut tries = |port: &mut P, queue: QueueId<PEERS>| match attempt(port, queue) {
        Attempt::Went => {
            went = Publishing::Went;
            Asked::NoMore
        }
        Attempt::Busy => Asked::NoMore,
        Attempt::Waits => Asked::Others,
        Attempt::Dropped(_) => {
            if went == Publishing::Nothing {
                went = Publishing::Dropped;
            }
            if port.queue(queue.list()).waiting().get() == 0 {
                Asked::Others
            } else {
                Asked::All
            }
        }
    };
    for category in WmmAccessCategory::ALL {
        if held.both(Priorities::of(category)).is_empty()
            || port.air(TxContender::Category(category)) != HardwareIs::Free
        {
            continue;
        }
        let waits =
            |queue: &QueueId<PEERS>| goes(*queue) && port.queue(queue.list()).waiting().get() != 0;
        let (first, second) = {
            let held = port.held();
            let mut those = held.data.each_of(category).filter(waits);
            (those.next(), those.next())
        };
        let Some(first) = first else {
            continue;
        };
        // One alone is not chosen.
        if second.is_none() {
            while tries(port, first) == Asked::All {}
            continue;
        }
        let mut among = QueueSet::EMPTY;
        for queue in port.held().data.each_of(category).filter(waits) {
            among.insert(queue);
        }
        while let Some(queue) = choose(&among) {
            match tries(port, queue) {
                Asked::NoMore => break,
                Asked::Others => among.remove(queue),
                Asked::All => {}
            }
        }
    }
    went
}
