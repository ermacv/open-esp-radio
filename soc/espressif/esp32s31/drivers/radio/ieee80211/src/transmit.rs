//! The port's transmit device: the book's [`Device`] over the MAC's
//! transmit queues and the installation's buffers.
//!
//! The book (`oer-soc-espressif-family-radio-ieee80211-transmit-book`) keeps the
//! order of the buffers and lends the device for each call; the device
//! writes the buffers and the queues and keeps what only its hardware
//! holds, in its place ([`TxAir`]): the chain each queue carries. What each
//! call writes:
//! - a lay ([`Device::lay`]): what goes around the MPDU, which its queue's writers
//!   wrote in the buffer's room ([`TxRoom`]), through the installation, open or
//!   with the MIC its seal asks for; its answer ([`TxLaid`]), the
//!   interface the frame goes as and its PSDU, the book keeps for the start;
//! - a link: each frame's entry fields of the PPDU and its descriptor's
//!   link word. A single ([`Free::link_single`]) is its chain's last: its
//!   link word is zero. An aggregate's frames ([`Free::link_aggregate`]) are
//!   linked as the book gives them, from the head on, each with the place of the next: its empty
//!   delimiters and its link word name that, and the last has none; the A-MPDU's length and its
//!   frames are counted on the way ([`TxLinking`]);
//! - a start ([`Linked::start`]): the queue's program, then ENABLE|VALID.
//!   The PPDU's part is of the publication ([`program`]); the queue's
//!   settings are the device's: the lifetime and the contention the
//!   publication gave, the interface the chain's frames go as, the entry of the
//!   key the publication names ([`entries`]) and the profile's priorities. The MAC seals a
//!   frame whose header's Protected bit is set, by the entry the queue names: an open chain
//!   names entry 0, which nothing of it goes under;
//! - an end ([`Device::ended`]) and its settlement ([`Ended::settle`]): the queue's completion,
//!   taken with the BlockAck its publication solicits. The MAC has let the chain go with it and
//!   cleared the queue's ENABLE and VALID itself, so the queue is free with no write more, as at the
//!   vendor (`HW_WIFIMAC_TX_COMPLETION_RELEASES_20261227`). With no completion, the queue's
//!   timeout edge or its collision, on which the queue is disabled, as the vendor's abort does.
//!
//! A completion the hardware must not give raises one indication
//! ([`TxIndication`]); the queue's chain stays where it is, and gives
//! nothing, until the MAC's reset ends it ([`TxAir::ended_by_reset`]).
//!
//! The publications are the contract's ([`SinglePpdu`], [`AggregatePpdu`])
//! at rates of the port's capabilities: each goes in its rate's format, an
//! HE single in the S-MPDU container. The least octets between two subframes'
//! starts of an aggregate come once, from its publication: the delimiters of
//! its frames' entries and the queue's program carry the one number.

use core::marker::PhantomData;

/// MEASURE: how the next chain goes: 0 as published, 1 behind an RTS, 2 at 40 MHz behind one.
pub static RESERVES: core::sync::atomic::AtomicU8 = core::sync::atomic::AtomicU8::new(0);

oer_soc_espressif_family_contracts_layout::zeroed_static! {
    /// MEASURE (tasks/772, 3): the starts and the ends of the chains, sixteen words each, thirty-two of them.
    pub static STEPS: [core::sync::atomic::AtomicU32; 512] = zeroed in critical_bss "steps";
}

oer_soc_espressif_family_contracts_layout::zeroed_static! {
    /// MEASURE: how many there were.
    pub static STEPPED: core::sync::atomic::AtomicU32 = zeroed in critical_bss "stepped";
}

oer_soc_espressif_family_contracts_layout::zeroed_static! {
    /// MEASURE: the sequence number's field of the chain's first frame, linked last.
    static HEAD: core::sync::atomic::AtomicU32 = zeroed in critical_bss "head";
}

/// MEASURE: a frame of the chain that is being linked, the first of it or a further one.
fn frame_linked(first: bool, octets: PsduOctets, frame: &[u8]) {
    use core::sync::atomic::Ordering::SeqCst;
    let [frames @ .., linked] = &oer_ip_espressif_wifi_mac_block::LINKED;
    let at = if first { 0 } else { linked.load(SeqCst) };
    if let Some(place) = frames.get(at as usize) {
        place.store(octets.get(), SeqCst);
    }
    linked.store(at.saturating_add(1), SeqCst);
    if first && let Some(&[low, high]) = frame.get(22..24) {
        HEAD.store(u16::from_le_bytes([low, high]).into(), SeqCst);
    }
}

/// MEASURE: a step of `queue`: 1, a start, behind it; 2, a completion; 3, no slot; 4, another end, each before it is taken.
fn stepped(kind: u32, queue: usize, micros: u64) {
    use core::sync::atomic::Ordering::SeqCst;
    use oer_ip_espressif_wifi_mac_block::{FREE, LINKED};
    use oer_portable_machine_mmio::measured_word;
    let step = STEPPED.fetch_add(1, SeqCst) as usize;
    let vector = |word: usize| word.wrapping_sub(queue.wrapping_mul(0x7c));
    let bank = |word: usize| word.wrapping_sub(queue.wrapping_mul(0x10));
    let [.., linked] = &LINKED;
    let told = [
        kind | (queue as u32) << 8 | linked.load(SeqCst) << 16 | FREE.load(SeqCst) & 1 << 31,
        micros as u32,
        HEAD.load(SeqCst),
        measured_word(vector(0x2010_4000 + 0x11d8 + 7 * 0x7c)),
        measured_word(vector(0x2010_4000 + 0x11dc + 7 * 0x7c)),
        measured_word(vector(0x2010_4000 + 0x1524)),
        measured_word(vector(0x2010_4000 + 0x11e8 + 7 * 0x7c)),
        measured_word(0x2010_4cb4),
        measured_word(bank(0x2010_4000 + 0xd00 + 7 * 0x10)),
        measured_word(bank(0x2010_4000 + 0xcf8 + 7 * 0x10)),
        measured_word(bank(0x2010_4000 + 0xcfc + 7 * 0x10)),
        measured_word(0x2010_4d74_usize.wrapping_add(queue.wrapping_mul(8))),
        measured_word(0x2010_4dbc_usize.wrapping_add((queue & 3).wrapping_mul(4))),
        measured_word(0x2010_43a4),
        measured_word(vector(0x2010_4000 + 0x152c)),
        measured_word(vector(0x2010_4000 + 0x1530)),
    ];
    let places = STEPS.iter().skip((step & 31).wrapping_mul(16));
    for (place, word) in places.zip(told) {
        place.store(word, SeqCst);
    }
}
use core::mem::MaybeUninit;
use oer_ip_espressif_wifi_mac_block::registers::dictionaries::{RtsErrorDetail, TxErrorDetail};
use oer_ip_espressif_wifi_mac_block::{
    ChannelBusy, MacAckLevel, MacAifsn, MacHtLength, MacKeyEntryIndex, MacMinimumMpduLength,
    MacTxAbortOutcome, MacTxBlockAck, MacTxBlockAckCompletion, MacTxCompletionObservation,
    MacTxCompletionStatus, MacTxDescriptorCount, MacTxDetail, MacTxEnd, MacTxKey, MacTxPtiCount,
    MacTxQueueIndex, MacTxQueueSettings, MacTxTimeout, Pti, TxMic, TxPsdu,
};
use oer_portable_values_power::Snr;
use oer_protocols_ieee80211_contracts_lower_mac::{AckSnr, BlockAckSnr, Protection, SnrSample};

use crate::client::ResetMac;
use crate::places::MacPlaces;
use oer_ip_espressif_wifi_mac_block::TxPowerTable;
use oer_ip_espressif_wifi_mac_block::registers::dictionaries::Interface as MacInterface;
use oer_ip_espressif_wifi_mac_block::transmit::TxQueues;
use oer_ip_espressif_wifi_mac_block::transmit::{
    TxContainer, TxExtraDelimiters, TxInstallation, TxPublication, TxRoom,
};
use oer_portable_memory_dma::arena::Brand;
use oer_portable_memory_placement::Occupied;
use oer_portable_time_contracts_clock::Clock;
use oer_portable_time_contracts_settle::SettleCounter;
use oer_portable_time_values::{Duration, Instant};
use oer_portable_values_bounded::bits::U32;
use oer_portable_values_bounded::{Index, Length};
use oer_portable_values_counter::{Reading, Ticks};
use oer_protocols_ieee80211_contracts_lower_mac::{
    AggregateEnd, AggregateOutcome, AggregatePpdu, AggregateWent, BlockAckReport, ByCategory,
    ByContender, CHAIN_FRAMES, ChainKey, Contention, Ieee80211Capabilities, IndeterminateCause,
    InterfaceRole, Ppdu, RemainingLifetime, Seal, Sent, Signal, Single, SingleEnd, SingleOutcome,
    SinglePpdu, SingleResponse, SingleWent, TxOutcome, VifRole,
};
use oer_protocols_ieee80211_wire::ampdu::{
    AmpduLength, EmptyDelimiters, PsduOctets, SubframeDistance,
};
use oer_protocols_ieee80211_wire::phy::{LegacyRate, PhyRate};
use oer_protocols_ieee80211_wire::sequence::SequenceNumber;
use oer_soc_espressif_esp32s31_hal::layouts::DmaWindow;
use oer_soc_espressif_family_radio_ieee80211_transmit_book::{
    AirIs, Device, DeviceTypes, Ended, Laid, Linked, Linking, Links, Next, Rests, Settled,
};

use bound::Bound;
pub use bound::TxTime;
use program::{Ampdu, Burst, Vector};

mod backoff;
mod bound;
pub mod entries;
pub(crate) mod program;

#[cfg(test)]
pub(crate) mod tests;

/// The hardware queues: the vendor's four and the beacon's.
pub const TX_QUEUES: usize = MacTxQueueIndex::ALL.len();

/// The hardware queue of each contender. The categories have the vendor's.
///
/// SOURCE(esp32s31): complete
/// `libnet80211.a[ieee80211_sta.o]::ieee80211_wme_standard_ac_to_esp_ac`, whose
/// four octets by the category's index are 2, 3, 1 and 0; complete
/// `libpp[lmac.o]::lmacInit` gives the same queues these categories' contention.
pub const CONTENDER_QUEUES: ByContender<Index<TX_QUEUES>> = ByContender {
    categories: ByCategory {
        best_effort: Index::constant::<2>(),
        background: Index::constant::<3>(),
        video: Index::constant::<1>(),
        voice: Index::constant::<0>(),
    },
    // A queue of its own, so that a beacon waits for no chain of voice's in it. A tie it loses to
    // every category, and goes again behind that exchange. SOURCE:
    // HW_WIFIMAC_EIGHT_TX_QUEUES_ALIKE_20261227, HW_WIFIMAC_BEACON_ON_QUEUE_4_20261227,
    // HW_WIFIMAC_TX_TIE_OF_TWO_QUEUES_20261225.
    //
    // The vendor gives it voice's queue. SOURCE(esp32s31): complete
    // `libnet80211.a[ieee80211_output.o]::ieee80211_set_tx_desc` +0x96..0xa6 gives a beacon, whose
    // TID is 7 (`ieee80211_beacon_alloc` +0x260), the first access category's queue.
    beacon: Index::constant::<4>(),
};

/// What the MAC adds after a frame of `seal`.
const fn mic(seal: Seal) -> TxMic {
    match seal {
        Seal::Open => TxMic::None,
        Seal::Ccmp128 => TxMic::Ccmp128,
    }
}

/// The air's denial on this chip: none is observed, so it has no value.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NoDenial {}

/// The one that is told of an anomaly: the core that owns the port's life,
/// which answers with its stop.
pub trait TxIndication {
    /// The hardware did what it must not; the observation is the device's
    /// diagnostic ([`TxAir::anomaly`]).
    fn raise(&mut self);
}

/// What the hardware did that it must not.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TxAnomaly {
    /// A completion whose status the model does not name (3, above 5), or
    /// whose detail ends in no handler of the vendor: the observation.
    Completion(MacTxCompletionObservation),
    /// A chain on the air had no end within the longest exchange there is.
    NoEnd,
}

/// The device's diagnostic of an anomaly: what was observed, on which
/// queue.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TxAnomalyRecord {
    /// The hardware queue.
    pub queue: Index<TX_QUEUES>,
    /// What the hardware did.
    pub observed: TxAnomaly,
}

/// The signal-to-noise ratio of a response, by the level at which the MAC measured it: the evidence
/// that a frame was answered. The rate control reads it in dB.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ResponseSnr(MacAckLevel);

impl ResponseSnr {
    /// How far below 0 dBm the noise is taken to be; nothing measures it. SOURCE(esp32s31):
    /// complete `libpp[trc.o]::rcUpdateTxDone`, which adds the byte `wDevCtrl[0x2e]`, initialized
    /// to this, and narrows the sum to a signed octet before `rcUpdateAckSnr`
    /// (BLOB_LIBPP_ACK_LEVEL_20261227).
    const NOISE_BELOW_ZERO: u8 = 96;

    /// The ratio in dB.
    const fn sample(self) -> SnrSample {
        let db = self.0.bits().wrapping_add(Self::NOISE_BELOW_ZERO);
        SnrSample::Measured(Snr::new(db.cast_signed()))
    }
}

impl AckSnr for ResponseSnr {
    fn snr_sample(&self) -> SnrSample {
        self.sample()
    }
}

impl BlockAckSnr for ResponseSnr {
    fn snr_sample(&self) -> SnrSample {
        self.sample()
    }
}

/// A chain of this device as it went. Its evidence of a response is the response's
/// signal-to-noise ratio, which the rate control reads; the rest of the
/// completion is read here.
pub type TxSent = Sent<ResponseSnr, ResponseSnr, NoDenial>;

/// How a single of this device ended.
type TxSingleOutcome = SingleOutcome<ResponseSnr, NoDenial>;

/// How an aggregate of this device ended.
type TxAggregateOutcome = AggregateOutcome<ResponseSnr, NoDenial>;

/// The BlockAck's window: its starting sequence number and its bitmap.
fn report(block_ack: MacTxBlockAck) -> BlockAckReport {
    BlockAckReport::new(
        // Twelve bits: the sum is the number itself.
        SequenceNumber::ZERO.wrapping_add(block_ack.starting_sequence.to_u16()),
        block_ack.bitmap,
    )
}

/// The BlockAck that answered a single, if one came.
fn answered(completion: &MacTxBlockAckCompletion) -> Option<SingleResponse<ResponseSnr>> {
    completion
        .block_ack
        .map(|block_ack| SingleResponse::BlockAck {
            report: report(block_ack),
            ack: ResponseSnr(completion.tx.ack_level()),
        })
}

/// What went of a publication, by its kind: kept while its chain is on a queue. Its rate and what
/// it solicits read the chain's end.
type OnQueue = Ppdu<SingleWent, AggregateWent>;

/// The end of `ppdu` whose fate is not known: its outcome aborted.
fn aborted(ppdu: OnQueue) -> TxSent {
    match ppdu {
        Ppdu::Single(went) => Sent::Single {
            went,
            outcome: TxOutcome::Indeterminate(IndeterminateCause::Aborted),
        },
        Ppdu::Aggregate(went) => Sent::Aggregate {
            went,
            outcome: TxOutcome::Indeterminate(IndeterminateCause::Aborted),
        },
    }
}

/// The end of `ppdu` that the port took back before the air: nothing went, and it is no attempt.
fn withdrawn(ppdu: OnQueue) -> TxSent {
    match ppdu {
        Ppdu::Single(went) => Sent::Single {
            went,
            outcome: TxOutcome::Withdrawn,
        },
        Ppdu::Aggregate(went) => Sent::Aggregate {
            went,
            outcome: TxOutcome::Withdrawn,
        },
    }
}

/// The end of `ppdu` that the air did not take, another queue of ours first in its slot:
/// contention kept it. Behind such a collision the engine draws the
/// next backoff from a wider window (IEEE Std 802.11-2024, 10.23.2.4).
fn kept_by_contention(ppdu: OnQueue) -> TxSent {
    match ppdu {
        Ppdu::Single(went) => Sent::Single {
            went,
            outcome: TxOutcome::Ended(SingleEnd::ContentionLimit),
        },
        Ppdu::Aggregate(went) => Sent::Aggregate {
            went,
            outcome: TxOutcome::Ended(AggregateEnd::ContentionLimit),
        },
    }
}

/// What a chain is taken back by before the air.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum TakenBack {
    /// Its queue's timeout edge.
    TimedOut,
    /// Its bound, without an edge.
    NoEdge,
    GateCloses,
}

/// Who ends the chain a view of an end names.
enum EndedBy<'d, 'a, 'm, M: MacPlaces> {
    /// The MAC: the right to what it says of the end, which it holds until
    /// the settlement takes it.
    Mac(MacTxEnd, Starts<'d, 'a, 'm, M>),
    /// Nobody: its bound came without an end.
    Bound(&'d mut TxQueues<'m, M::WifiMac, DmaWindow>),
    /// The MAC's reset: the end lies in the queue's state.
    Reset,
}

/// A queue's air: the chain value `C` the last start put on it, with what went
/// of its publication.
///
/// Its tag is its own and nought where there is no chain, so that the place of an opening is a clear and
/// no copy.
#[repr(u8)]
enum Air<C, const N: usize> {
    /// No chain, and none ended since the opening or the MAC's reset.
    Free,
    /// No chain. The last one's end was read then, the channel's busy time beside it.
    Settled {
        read: Instant,
        busy: Reading<ChannelBusy>,
    },
    /// The chain is on the queue. Its end is awaited, or the MAC holds it
    /// until the settlement. It has one within its bound.
    Sending {
        chain: C,
        ppdu: OnQueue,
        bound: Bound,
        /// The chain that is ready behind it. What it is made of lies in descriptors that the MAC does
        /// not read before its start.
        next: Option<Ready<C, N>>,
    },
    /// The MAC's reset ended the chain, not yet settled: its queue is
    /// disabled.
    Ended { chain: C, sent: TxSent },
    /// The hardware holds the queue until the MAC's reset, which gives the
    /// chain its end: the one already observed, or aborted.
    UntilReset { chain: C, sent: TxSent },
}

/// A chain linked behind one that is out, as plain values: what its start needs besides the
/// contention and the time its frames have left.
#[derive(Clone, Copy)]
struct Ready<C, const N: usize> {
    chain: C,
    head: Index<N>,
    ppdu: OnQueue,
    vector: Vector,
    role: VifRole,
    key: MacKeyEntryIndex,
}

impl<C: Copy, const N: usize> Copy for Air<C, N> {}
impl<C: Copy, const N: usize> Clone for Air<C, N> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<C, const N: usize> Air<C, N> {
    /// The instant of its chain's bound.
    const fn until(&self) -> Option<Instant> {
        match self {
            Self::Sending { bound, .. } => bound.at(),
            Self::Free | Self::Settled { .. } | Self::Ended { .. } | Self::UntilReset { .. } => {
                None
            }
        }
    }
}

/// What a lay answers of its frame for each chain it goes in: the interface
/// the frame goes as and its PSDU.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TxLaid<const BYTES: usize> {
    role: VifRole,
    psdu: TxPsdu<BYTES>,
}

/// The last anomaly of an opening. Its tag is nought where there was none ([`Air`]).
#[derive(Clone, Copy)]
#[repr(u8)]
enum LastAnomaly {
    None,
    Was(TxAnomalyRecord),
}

/// The device's place for the MAC's opening: each queue's air and the
/// diagnostic of the last anomaly. The right to the queues is the open MAC's,
/// which lends them to the device for each call ([`TxQueues`]).
pub struct TxAir<C, const N: usize> {
    queues: [Air<C, N>; TX_QUEUES],
    /// The last anomaly: a record for [`Self::anomaly`], which no
    /// transition reads.
    anomaly: LastAnomaly,
    /// The diagnostic of what ended without a completion's word: no transition reads it.
    counts: TxCounts,
}

/// How often a chain of this opening had an end that its frames are not told, each counted apart.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct TxCounts {
    /// Taken back at its queue's timeout edge.
    pub timed_out: u32,
    /// Taken back at its bound: no edge had come.
    pub edge_missed: u32,
    /// Taken back by the closing gate.
    pub gate_closed: u32,
    /// Ended by an RTS error whose detail has no name. The vendor's handler of it only logs. SOURCE:
    /// BLOB_LMAC_TX_COMPLETE_STATUS_DISPATCH_20261221.
    pub rts_unnamed: u32,
}

impl<C: Copy, const N: usize> TxAir<C, N> {
    /// The place, built in `place` for an opening: every queue free.
    pub fn build(place: &mut MaybeUninit<Self>) -> Occupied<'_, Self> {
        Occupied::fill(
            place,
            const {
                Self {
                    queues: [const { Air::Free }; TX_QUEUES],
                    anomaly: LastAnomaly::None,
                    counts: TxCounts {
                        timed_out: 0,
                        edge_missed: 0,
                        gate_closed: 0,
                        rts_unnamed: 0,
                    },
                }
            },
        )
    }

    /// What the air of `hardware` is now ([`Device::air_is`]).
    pub fn is(&self, hardware: Index<TX_QUEUES>) -> AirIs<C> {
        match *hardware.entry(&self.queues) {
            Air::Free | Air::Settled { .. } => AirIs::Free,
            Air::Sending { chain, .. } | Air::UntilReset { chain, .. } => AirIs::Sending(chain),
            Air::Ended { chain, .. } => AirIs::Ended(chain),
        }
    }

    /// The value of the chain that is ready on `hardware` ([`Device::ready_is`]).
    pub fn ready(&self, hardware: Index<TX_QUEUES>) -> Option<C> {
        match hardware.entry(&self.queues) {
            Air::Sending { next, .. } => next.map(|ready| ready.chain),
            Air::Free | Air::Settled { .. } | Air::Ended { .. } | Air::UntilReset { .. } => None,
        }
    }

    /// The MAC's reset ended every queue's chain
    /// (`HW_WIFIMAC_RESET_TX_CHAIN_UNCHANGED_20261118`): a chain on a queue
    /// ends aborted, for its settlement; one held for the reset and an ended
    /// one keep the end they have. The MAC at its reset is the proof.
    pub fn ended_by_reset<M: MacPlaces>(&mut self, _mac: &ResetMac<M>) {
        for air in &mut self.queues {
            let (chain, sent) = match *air {
                Air::Free | Air::Settled { .. } => continue,
                Air::Sending { chain, ppdu, .. } => (chain, aborted(ppdu)),
                Air::UntilReset { chain, sent } | Air::Ended { chain, sent } => (chain, sent),
            };
            *air = Air::Ended { chain, sent };
        }
    }

    /// The place's take-down at the MAC's reset. A chain not settled is let go:
    /// its records are the book's, which the engine empties.
    pub fn retire<M: MacPlaces>(air: Occupied<'_, Self>, _mac: &ResetMac<M>) {
        let (Self { .. }, _) = Occupied::vacate(air);
    }

    /// What of the port is on the air. A chain that ended and is not settled is not.
    pub fn out(&self) -> AirOut<'_> {
        let held = |air: &Air<C, N>| matches!(air, Air::UntilReset { .. });
        let sending = |air: &Air<C, N>| matches!(air, Air::Sending { .. });
        if self.queues.iter().any(held) {
            AirOut::UntilReset
        } else if self.queues.iter().any(sending) {
            AirOut::Ends
        } else {
            AirOut::Nothing(crate::run::NothingOut::proved())
        }
    }

    /// The gate closes: each chain that waits for the air is taken back at the next look at what
    /// ended. One that was found on the air ends as it would.
    pub fn gate_closes(&mut self) {
        for air in &mut self.queues {
            if let Air::Sending {
                bound: bound @ Bound::Waits(_),
                ..
            } = air
            {
                *bound = Bound::GateCloses;
            }
        }
    }

    /// Each chain that is ready behind another is none: what it was made of changes.
    pub fn take_back(&mut self) {
        for air in &mut self.queues {
            if let Air::Sending { next, .. } = air {
                *next = None;
            }
        }
    }

    /// The nearest instant at which a chain is looked at though its MAC said nothing.
    pub fn deadline(&self) -> Option<Instant> {
        self.queues.iter().filter_map(Air::until).min()
    }

    /// What ended in this opening without a completion's word.
    pub fn counts(&self) -> TxCounts {
        self.counts
    }

    /// The last thing the hardware did in this opening that it must not:
    /// the diagnostic record, which the reset leaves.
    pub fn anomaly(&self) -> Option<TxAnomalyRecord> {
        match self.anomaly {
            LastAnomaly::None => None,
            LastAnomaly::Was(record) => Some(record),
        }
    }
}

/// What of the port is on the air, as its queues have it.
#[must_use = "nothing is out only where it says so"]
pub enum AirOut<'p> {
    /// Nothing: no queue has a chain that the hardware may still hold.
    Nothing(crate::run::NothingOut<'p>),
    /// A chain, on the air or waiting for it. It ends within its bound: by the MAC, whose event wakes
    /// the port, or by the port's look at the bound ([`TxAir::deadline`]).
    Ends,
    /// A chain that has no end before the MAC's reset. The stop was asked as it was found.
    UntilReset,
}

/// The device, lent for one call of the book: the MAC's queues, while the MAC runs, and the
/// parts that are the port's in every state of the radio. Its publications are at rates of the
/// capabilities `Caps`.
///
/// Of a stopped radio it lends and lays buffers, and settles the chains that the MAC's reset
/// ended; it has no queue that is free.
pub struct TxDevice<
    'a,
    'm,
    M,
    Caps,
    K,
    R,
    C,
    B,
    const PLACE: usize,
    const N: usize,
    const BYTES: usize,
> where
    M: MacPlaces,
    K: SettleCounter + ?Sized,
    B: Brand<Window = DmaWindow>,
{
    /// The MAC's queues.
    pub mac: TxMac<'a, 'm, M>,
    /// The port's own.
    pub parts: TxParts<'a, K, R, C, B, PLACE, N, BYTES>,
    /// The capabilities whose rates it sends at.
    pub sends: PhantomData<fn() -> Caps>,
}

/// The MAC's queues, as the device has them.
pub enum TxMac<'a, 'm, M: MacPlaces> {
    /// Of a MAC that runs, with the powers of its channel
    /// ([`ChannelPowers`](crate::powers::ChannelPowers)).
    Runs(
        &'a mut TxQueues<'m, M::WifiMac, DmaWindow>,
        &'a TxPowerTable,
    ),
    /// The radio is stopped: the MAC is at its reset or away, and nothing is asked of it.
    Stopped,
}

/// What of the device is the port's own: the installation, its place, the power table, the counter
/// of the abort's settle and the one told of an anomaly.
pub struct TxParts<'a, K, R, C, B, const PLACE: usize, const N: usize, const BYTES: usize>
where
    K: SettleCounter + ?Sized,
    B: Brand<Window = DmaWindow>,
{
    /// The installation.
    pub installation: &'a mut TxInstallation<B, PLACE, N, BYTES>,
    /// The device's place.
    pub air: &'a mut TxAir<C, N>,
    /// The counter the abort's settle is held on, and the clock of the chains' bounds ([`TxTime`]).
    pub counter: &'a K,
    /// The one told of an anomaly.
    pub indication: &'a mut R,
}

/// The view of one queue: the device's parts, lent, and the queue. Two words.
pub struct TxView<'d, 'a, K, R, C, B, const PLACE: usize, const N: usize, const BYTES: usize>
where
    K: SettleCounter + ?Sized,
    B: Brand<Window = DmaWindow>,
{
    parts: &'d mut TxParts<'a, K, R, C, B, PLACE, N, BYTES>,
    queue: Index<TX_QUEUES>,
}

impl<K, R, C, B, const PLACE: usize, const N: usize, const BYTES: usize>
    TxView<'_, '_, K, R, C, B, PLACE, N, BYTES>
where
    K: SettleCounter + ?Sized,
    B: Brand<Window = DmaWindow>,
{
    /// The queue as the MAC names it.
    fn mac_queue(&self) -> MacTxQueueIndex {
        self.queue.read(&MacTxQueueIndex::ALL)
    }

    /// The queue's air is `air` from now on.
    fn becomes(&mut self, air: Air<C, N>) {
        *self.queue.slot(&mut self.parts.air.queues) = air;
    }

    /// The queue's chain ended, and the port read it now, when the channel had been busy for `busy`.
    fn settled(&mut self, busy: Reading<ChannelBusy>)
    where
        K: Clock,
    {
        let read = self.parts.counter.now();
        self.becomes(Air::Settled { read, busy });
    }

    /// How long before `now` the queue's last end was read, if the channel, `busy` for so long by now, was idle
    /// all that time. None since the opening, or where anybody sent: the counter sees the shortest frame.
    ///
    /// SOURCE(esp32s31): HW_WIFIMAC_PRIMARY_BUSY_SEES_A_SHORT_FRAME_20261230.
    fn idle_since_the_last_end(
        &self,
        now: Instant,
        busy: Reading<ChannelBusy>,
    ) -> Option<Duration> {
        match *self.queue.entry(&self.parts.air.queues) {
            Air::Settled { read, busy: then } if busy.since(then) == Ticks::ZERO => {
                Some(now.saturating_duration_since(read))
            }
            Air::Settled { .. }
            | Air::Free
            | Air::Sending { .. }
            | Air::Ended { .. }
            | Air::UntilReset { .. } => None,
        }
    }

    /// The queue's wait was stopped, `by` what: its chain comes back unsent, or was on the air
    /// already and has its end from there.
    fn stopped(
        &mut self,
        (stopped, by): (MacTxAbortOutcome<()>, TakenBack),
        (chain, ppdu, next): (C, OnQueue, Option<Ready<C, N>>),
        bound: Bound,
        busy: Reading<ChannelBusy>,
    ) -> Option<(C, TxSent)>
    where
        K: Clock,
        C: Copy,
    {
        match stopped {
            MacTxAbortOutcome::Aborted(()) => {
                let counts = &mut self.parts.air.counts;
                let count = match by {
                    TakenBack::TimedOut => &mut counts.timed_out,
                    TakenBack::NoEdge => &mut counts.edge_missed,
                    TakenBack::GateCloses => &mut counts.gate_closed,
                };
                *count = count.wrapping_add(1);
                self.settled(busy);
                Some((chain, withdrawn(ppdu)))
            }
            MacTxAbortOutcome::OnAir => {
                let bound = bound.found_on_air(self.parts.counter.now());
                self.becomes(Air::Sending {
                    chain,
                    ppdu,
                    bound,
                    next,
                });
                None
            }
        }
    }

    /// The hardware did what it must not, as `observed`: the queue holds
    /// `chain`, whose end is `sent`, until the MAC's reset, the observation
    /// goes to the diagnostic, and the one who ends the port's life is told.
    fn held_until_reset(&mut self, chain: C, sent: TxSent, observed: TxAnomaly)
    where
        R: TxIndication,
    {
        self.becomes(Air::UntilReset { chain, sent });
        self.parts.air.anomaly = LastAnomaly::Was(TxAnomalyRecord {
            queue: self.queue,
            observed,
        });
        self.parts.indication.raise();
    }
}

/// What starts a chain: the MAC of a free queue, with the powers of its channel.
pub struct Starts<'d, 'a, 'm, M: MacPlaces> {
    mac: &'d mut TxQueues<'m, M::WifiMac, DmaWindow>,
    powers: &'a TxPowerTable,
}

/// The chain does not start: it rests behind the one that is out.
pub struct AtRest;

/// The view of a queue that links a chain, at rates of the capabilities `Caps`; what becomes of the chain
/// `S` says: it starts ([`Starts`]) or is ready ([`AtRest`]).
pub struct TxLinks<
    'd,
    'a,
    S,
    Caps,
    K,
    R,
    C,
    B,
    const PLACE: usize,
    const N: usize,
    const BYTES: usize,
> where
    K: SettleCounter + ?Sized,
    B: Brand<Window = DmaWindow>,
{
    goes: S,
    view: TxView<'d, 'a, K, R, C, B, PLACE, N, BYTES>,
    sends: PhantomData<fn() -> Caps>,
}

/// A chain linked from `head`, neither started nor ready; its frames go as `role`.
pub struct TxLinked<'d, 'a, S, K, R, C, B, const PLACE: usize, const N: usize, const BYTES: usize>
where
    K: SettleCounter + ?Sized,
    B: Brand<Window = DmaWindow>,
{
    goes: S,
    view: TxView<'d, 'a, K, R, C, B, PLACE, N, BYTES>,
    head: Index<N>,
    role: VifRole,
    ppdu: Ppdu<Single<LegacyRate, PhyRate>, (PhyRate, SubframeDistance)>,
    vector: Vector,
}

/// A chain that was ready, its queue free: with the MAC that starts it.
pub struct TxNext<'d, 'a, 'm, M, K, R, C, B, const PLACE: usize, const N: usize, const BYTES: usize>
where
    M: MacPlaces,
    K: SettleCounter + ?Sized,
    B: Brand<Window = DmaWindow>,
{
    starts: Starts<'d, 'a, 'm, M>,
    view: TxView<'d, 'a, K, R, C, B, PLACE, N, BYTES>,
    ready: Ready<C, N>,
}

/// The view of an ended chain, and who ended it. Its value and its plan lie
/// in its queue's state, how it went in the MAC: a view let go took
/// nothing.
pub struct TxEnded<
    'd,
    'a,
    'm,
    M,
    K,
    R,
    C,
    B,
    const PLACE: usize,
    const N: usize,
    const BYTES: usize,
> where
    M: MacPlaces,
    K: SettleCounter + ?Sized,
    B: Brand<Window = DmaWindow>,
{
    view: TxView<'d, 'a, K, R, C, B, PLACE, N, BYTES>,
    by: EndedBy<'d, 'a, 'm, M>,
}

impl<M, Caps, K, R, C, B, const PLACE: usize, const N: usize, const BYTES: usize> DeviceTypes
    for TxDevice<'_, '_, M, Caps, K, R, C, B, PLACE, N, BYTES>
where
    M: MacPlaces,
    K: SettleCounter + ?Sized,
    B: Brand<Window = DmaWindow>,
{
    type Ack = ResponseSnr;
    type BlockAck = ResponseSnr;
    type Denial = NoDenial;
    type Memory = TxRoom<B, PLACE, BYTES>;
    type Laid = TxLaid<BYTES>;
}

/// The hardware queues, in order.
fn queues() -> impl Iterator<Item = Index<TX_QUEUES>> {
    core::iter::successors(Some(Index::constant::<0>()), |queue| queue.next())
}

impl<K, R, C, B, const PLACE: usize, const N: usize, const BYTES: usize>
    TxParts<'_, K, R, C, B, PLACE, N, BYTES>
where
    K: SettleCounter + ?Sized,
    B: Brand<Window = DmaWindow>,
{
    /// The first queue whose chain the MAC's reset ended.
    fn ended_by_reset(&self) -> Option<Index<TX_QUEUES>> {
        queues().find(|queue| matches!(queue.entry(&self.air.queues), Air::Ended { .. }))
    }

    /// The first queue whose chain `mac` ended, and what it says of it; else the first whose bound
    /// came. The MAC's two words of the queues' ends are read once, and only with a chain
    /// on the air.
    fn ended_by_mac<M: MacPlaces>(
        &self,
        mac: &TxQueues<'_, M::WifiMac, DmaWindow>,
    ) -> Option<(Index<TX_QUEUES>, Look)>
    where
        K: Clock,
    {
        let sending =
            |queue: &Index<TX_QUEUES>| matches!(queue.entry(&self.air.queues), Air::Sending { .. });
        queues().find(sending)?;
        let mut ends = mac.tx_ends();
        let ended = queues().filter(sending).find_map(|queue| {
            let end = ends.take(queue.read(&MacTxQueueIndex::ALL))?;
            Some((queue, Look::Ended(end)))
        });
        ended.or_else(|| {
            let now = self.counter.now();
            queues()
                .find(|queue| {
                    matches!(queue.entry(&self.air.queues),
                        Air::Sending { bound, .. } if bound.came(now))
                })
                .map(|queue| (queue, Look::BoundCame))
        })
    }
}

/// What a look found of a chain.
enum Look {
    /// The end that the MAC gave it.
    Ended(MacTxEnd),
    /// Its bound came, and no end.
    BoundCame,
}

impl<M, Caps, K, R, C, B, const PLACE: usize, const N: usize, const BYTES: usize>
    TxDevice<'_, '_, M, Caps, K, R, C, B, PLACE, N, BYTES>
where
    M: MacPlaces,
    K: SettleCounter + ?Sized,
    B: Brand<Window = DmaWindow>,
{
    /// Whether a chain ended and is not settled: the port's transmit fact, which stands until
    /// a settlement finds none. A chain held until the MAC's reset is none: nobody can take it
    /// before.
    pub fn has_ended(&self) -> Signal
    where
        K: Clock,
    {
        let by_mac = || match &self.mac {
            TxMac::Runs(mac, _) => self.parts.ended_by_mac::<M>(mac).is_some(),
            TxMac::Stopped => false,
        };
        match self.parts.ended_by_reset().is_some() || by_mac() {
            true => Signal::Raised,
            false => Signal::Quiet,
        }
    }
}

impl<'a, 'm, M, Caps, K, R, C, B, const PLACE: usize, const N: usize, const BYTES: usize>
    Device<N, BYTES, TX_QUEUES, C, Caps> for TxDevice<'a, 'm, M, Caps, K, R, C, B, PLACE, N, BYTES>
where
    M: MacPlaces,
    Caps: Ieee80211Capabilities,
    K: SettleCounter + Clock + ?Sized,
    B: Brand<Window = DmaWindow>,
    R: TxIndication,
    C: Copy,
{
    type Free<'d>
        = TxLinks<'d, 'a, Starts<'d, 'a, 'm, M>, Caps, K, R, C, B, PLACE, N, BYTES>
    where
        Self: 'd;
    type Behind<'d>
        = TxLinks<'d, 'a, AtRest, Caps, K, R, C, B, PLACE, N, BYTES>
    where
        Self: 'd;
    type Ended<'d>
        = TxEnded<'d, 'a, 'm, M, K, R, C, B, PLACE, N, BYTES>
    where
        Self: 'd;

    fn air_is(&self, hardware: Index<TX_QUEUES>) -> AirIs<C> {
        self.parts.air.is(hardware)
    }

    fn free(&mut self, hardware: Index<TX_QUEUES>) -> Option<Self::Free<'_>> {
        let Self { mac, parts, .. } = self;
        match (hardware.entry(&parts.air.queues), mac) {
            (Air::Free | Air::Settled { .. }, TxMac::Runs(mac, powers)) => Some(TxLinks {
                goes: Starts { mac, powers },
                view: TxView {
                    parts,
                    queue: hardware,
                },
                sends: PhantomData,
            }),
            (Air::Free | Air::Settled { .. }, TxMac::Stopped)
            | (Air::Sending { .. } | Air::Ended { .. } | Air::UntilReset { .. }, _) => None,
        }
    }

    fn ready_is(&self, hardware: Index<TX_QUEUES>) -> Option<C> {
        self.parts.air.ready(hardware)
    }

    fn behind(&mut self, hardware: Index<TX_QUEUES>) -> Option<Self::Behind<'_>> {
        self.unready(hardware);
        matches!(hardware.entry(&self.parts.air.queues), Air::Sending { .. }).then_some(TxLinks {
            goes: AtRest,
            view: TxView {
                parts: &mut self.parts,
                queue: hardware,
            },
            sends: PhantomData,
        })
    }

    fn unready(&mut self, hardware: Index<TX_QUEUES>) {
        if let Air::Sending { next, .. } = hardware.slot(&mut self.parts.air.queues) {
            *next = None;
        }
    }

    fn ended(&mut self) -> Option<Self::Ended<'_>> {
        let Self { mac, parts, .. } = self;
        let (queue, by) = match (parts.ended_by_reset(), mac) {
            (Some(queue), _) => (queue, EndedBy::Reset),
            (None, TxMac::Runs(mac, powers)) => {
                let (queue, came) = parts.ended_by_mac::<M>(mac)?;
                let by = match came {
                    Look::Ended(end) => EndedBy::Mac(end, Starts { mac, powers }),
                    Look::BoundCame => EndedBy::Bound(mac),
                };
                (queue, by)
            }
            // The MAC may not be clocked after its reset: it is not asked.
            (None, TxMac::Stopped) => return None,
        };
        Some(TxEnded {
            view: TxView { parts, queue },
            by,
        })
    }

    fn lay<I: InterfaceRole>(
        &mut self,
        at: Index<N>,
        room: &mut TxRoom<B, PLACE, BYTES>,
        seal: Seal,
        length: Length<BYTES>,
    ) -> TxLaid<BYTES> {
        TxLaid {
            role: I::ROLE,
            psdu: self.parts.installation.lay(at, room, mic(seal), length),
        }
    }

    fn rewrite(
        &mut self,
        (_, laid): (Index<N>, TxLaid<BYTES>),
        room: &mut TxRoom<B, PLACE, BYTES>,
        write: impl FnOnce(&mut [u8]),
    ) {
        // The descriptor's control word and the entry stay as the lay wrote
        // them: the MAC leaves them unchanged through a completion
        // (HW_WIFIMAC_TX_DESCRIPTOR_CONTROL_KEPT_20261221).
        write(room.laid(laid.psdu));
    }
}

/// The MAC's interface of a role: the station's context and the access
/// point's, as the vendor's callers select them (the model's dictionary).
const fn interface(role: VifRole) -> MacInterface {
    match role {
        VifRole::Station => MacInterface::Station,
        VifRole::AccessPoint => MacInterface::AccessPoint,
    }
}

impl<'d, 'a, S, Caps, K, R, C, B, const PLACE: usize, const N: usize, const BYTES: usize>
    Links<N, Caps> for TxLinks<'d, 'a, S, Caps, K, R, C, B, PLACE, N, BYTES>
where
    Caps: Ieee80211Capabilities,
    K: SettleCounter + ?Sized,
    B: Brand<Window = DmaWindow>,
{
    type Linked = TxLinked<'d, 'a, S, K, R, C, B, PLACE, N, BYTES>;
    type Linking = TxLinking<'d, 'a, S, Caps, K, R, C, B, PLACE, N, BYTES>;
    type Laid = TxLaid<BYTES>;
    type Memory = TxRoom<B, PLACE, BYTES>;

    fn link_single<'c>(
        self,
        frame: Laid<'_, Self::Memory, Self::Laid, N>,
        plan: &SinglePpdu<'c, Caps>,
    ) -> Self::Linked {
        let Self { goes, view, .. } = self;
        let Laid { at, laid, memory } = frame;
        // The format's container, and no delimiters.
        memory.publish(TxPublication {
            container: program::container(*plan),
            delimiters: TxExtraDelimiters::NONE,
        });
        frame_linked(true, octets(laid.psdu), memory.octets());
        view.parts.installation.link(at, None);
        TxLinked {
            goes,
            view,
            head: at,
            role: laid.role,
            ppdu: Ppdu::Single(plan.map(|rate| rate.get(), |rate| rate.get())),
            vector: program::single(*plan, laid.psdu),
        }
    }

    fn link_aggregate<'c>(
        self,
        first: Laid<'_, Self::Memory, Self::Laid, N>,
        next: Option<Index<N>>,
        plan: &AggregatePpdu<'c, Caps>,
    ) -> Self::Linking {
        let Self { goes, view, sends } = self;
        let mut linking = TxLinking {
            goes,
            view,
            sends,
            head: first.at,
            role: first.laid.role,
            went: (plan.rate.get(), plan.minimum.distance()),
            burst: program::burst(plan),
            minimum: SubframeDistance::new(program::minimum(plan).get()),
            length: AmpduLength::of_head(placed(first.laid.psdu)),
            after_head: Length::ZERO,
            gap: EmptyDelimiters::NONE,
        };
        frame_linked(true, octets(first.laid.psdu), first.memory.octets());
        linking.goes(first, next);
        linking
    }
}

/// An aggregate whose frames are being linked, with what of it is counted so far.
pub struct TxLinking<
    'd,
    'a,
    S,
    Caps,
    K,
    R,
    C,
    B,
    const PLACE: usize,
    const N: usize,
    const BYTES: usize,
> where
    K: SettleCounter + ?Sized,
    B: Brand<Window = DmaWindow>,
{
    goes: S,
    view: TxView<'d, 'a, K, R, C, B, PLACE, N, BYTES>,
    sends: PhantomData<fn() -> Caps>,
    head: Index<N>,
    role: VifRole,
    /// The rate it goes at, and the least distance as its publication counts it.
    went: (PhyRate, SubframeDistance),
    burst: Burst,
    /// The least distance of two subframes' starts.
    minimum: SubframeDistance,
    /// The aggregate up to the frame linked last.
    length: AmpduLength,
    after_head: Length<REST>,
    /// The empty delimiters behind the frame linked last.
    gap: EmptyDelimiters,
}

impl<S, Caps, K, R, C, B, const PLACE: usize, const N: usize, const BYTES: usize>
    TxLinking<'_, '_, S, Caps, K, R, C, B, PLACE, N, BYTES>
where
    K: SettleCounter + ?Sized,
    B: Brand<Window = DmaWindow>,
{
    /// `frame`, which is counted, goes before the one at `next`, or last: then nothing follows it,
    /// neither a frame nor a delimiter.
    fn goes(
        &mut self,
        frame: Laid<'_, TxRoom<B, PLACE, BYTES>, TxLaid<BYTES>, N>,
        next: Option<Index<N>>,
    ) {
        self.gap = match next {
            Some(_) => self.length.empty_delimiters(self.minimum),
            None => EmptyDelimiters::NONE,
        };
        frame.memory.publish(TxPublication {
            container: TxContainer::Mpdu,
            delimiters: extra_delimiters(self.gap),
        });
        self.view.parts.installation.link(frame.at, next);
    }
}

impl<'d, 'a, S, Caps, K, R, C, B, const PLACE: usize, const N: usize, const BYTES: usize> Linking<N>
    for TxLinking<'d, 'a, S, Caps, K, R, C, B, PLACE, N, BYTES>
where
    K: SettleCounter + ?Sized,
    B: Brand<Window = DmaWindow>,
{
    type Linked = TxLinked<'d, 'a, S, K, R, C, B, PLACE, N, BYTES>;
    type Laid = TxLaid<BYTES>;
    type Memory = TxRoom<B, PLACE, BYTES>;

    fn frame(&mut self, frame: Laid<'_, Self::Memory, Self::Laid, N>, next: Option<Index<N>>) {
        self.length = self.length.with(self.gap, placed(frame.laid.psdu));
        self.after_head = self.after_head.increment();
        frame_linked(false, octets(frame.laid.psdu), &[]);
        self.goes(frame, next);
    }

    fn linked(self) -> Self::Linked {
        TxLinked {
            goes: self.goes,
            view: self.view,
            head: self.head,
            role: self.role,
            ppdu: Ppdu::Aggregate(self.went),
            vector: self.burst.of(Ampdu {
                octets: self.length.octets(),
                count: MacTxDescriptorCount::of_head_and(self.after_head),
            }),
        }
    }
}

/// The most frames of an aggregate after its head.
const REST: usize = CHAIN_FRAMES.saturating_sub(1);

/// The octets of a PSDU, which HT-SIG's LENGTH holds for every buffer.
const fn octets<const BYTES: usize>(psdu: TxPsdu<BYTES>) -> PsduOctets {
    PsduOctets::new(MacHtLength::of_psdu(psdu).get() as u32)
}

/// MEASURE: with the HE Control that the MAC puts in.
fn placed<const BYTES: usize>(psdu: TxPsdu<BYTES>) -> PsduOctets {
    let place = oer_ip_espressif_wifi_mac_block::PLACE.load(core::sync::atomic::Ordering::SeqCst);
    let more = if place & 1 == 1 { 4 } else { 0 };
    PsduOctets::new((MacHtLength::of_psdu(psdu).get() as u32).saturating_add(more))
}

/// The `empty` delimiters, counted of a [`MacMinimumMpduLength`], as an
/// entry holds them.
const fn extra_delimiters(empty: EmptyDelimiters) -> TxExtraDelimiters {
    const {
        // The shortest subframe holds its own delimiter already.
        let most = SubframeDistance::new(MacMinimumMpduLength::MAX);
        if AmpduLength::of_head(PsduOctets::ZERO)
            .empty_delimiters(most)
            .count()
            > u8::MAX as u32
        {
            panic!("an entry's field holds the delimiters of the largest minimum");
        }
    }
    // Every bit past the eight is zero, by the check above.
    let [count, ..] = empty.count().to_le_bytes();
    TxExtraDelimiters::new(count)
}

/// The settings of a queue's start: the device's.
fn settings<K: Ieee80211Capabilities>(
    contention: Contention<K>,
    lifetime: RemainingLifetime,
    interface: MacInterface,
    key: MacKeyEntryIndex,
    idle: Option<Duration>,
) -> MacTxQueueSettings {
    MacTxQueueSettings {
        // The frames' remaining lifetime the engine gave: on its timeout
        // edge the vendor's abort disables the queue
        // (`libpp[lmac.o]::lmacProcessTxTimeout`). When the hardware begins
        // counting (at the publication or at the first attempt) is not
        // known.
        timeout: MacTxTimeout::time_units(lifetime.time_units()),
        // SOURCE: the earlier backend's direct-MPDU profile (scheduler
        // priority, packet priority and count 1), which every transmit run
        // on the stand used; the fields are those of
        // `libpp[hal_coex.o]::hal_set_tx_pti`. The vendor's
        // are of his coexistence table, by the frame's event: a beacon's
        // 10 and Data's 1 to 3 by its category, and in the scheduler's
        // field no more than 5 (`libpp[hal_mac.o]::mac_tx_set_pti`,
        // `libnet80211[ieee80211_output.o]::ieee80211_set_tx_pti`). Ours are
        // one for all while no other radio shares the air.
        scheduler_priority: Pti::from_bits(U32::constant::<1>()),
        packet_priority: Pti::from_bits(U32::constant::<1>()),
        priority_count: MacTxPtiCount::from_bits(U32::constant::<1>()),
        aifsn: MacAifsn::slots(contention.aifsn),
        backoff: backoff::number(contention, idle),
        interface,
        key: MacTxKey::entry(key),
    }
}

impl<'d, 'a, S, K, R, C, B, const PLACE: usize, const N: usize, const BYTES: usize>
    TxLinked<'d, 'a, S, K, R, C, B, PLACE, N, BYTES>
where
    K: SettleCounter + ?Sized,
    B: Brand<Window = DmaWindow>,
{
    /// The chain as plain values, with what linked it.
    fn ready(
        self,
        chain: C,
        protection: Protection,
        key: Option<ChainKey>,
    ) -> (S, TxView<'d, 'a, K, R, C, B, PLACE, N, BYTES>, Ready<C, N>) {
        let ppdu = match self.ppdu {
            Ppdu::Single(single) => Ppdu::Single(SingleWent { single, protection }),
            Ppdu::Aggregate((rate, minimum)) => Ppdu::Aggregate(AggregateWent {
                rate,
                minimum,
                protection,
            }),
        };
        let ready = Ready {
            chain,
            head: self.head,
            ppdu,
            vector: self.vector,
            role: self.role,
            key: key.map_or(MacKeyEntryIndex::FIRST, |key| {
                entries::entry(self.role, key)
            }),
        };
        (self.goes, self.view, ready)
    }
}

impl<'d, 'a, 'm, M, K, R, C, B, const PLACE: usize, const N: usize, const BYTES: usize> Linked<C>
    for TxLinked<'d, 'a, Starts<'d, 'a, 'm, M>, K, R, C, B, PLACE, N, BYTES>
where
    M: MacPlaces,
    K: SettleCounter + Clock + ?Sized,
    B: Brand<Window = DmaWindow>,
    C: Copy,
{
    fn start<Edca: Ieee80211Capabilities>(
        self,
        chain: C,
        protection: Protection,
        key: Option<ChainKey>,
        contention: Contention<Edca>,
        lifetime: RemainingLifetime,
    ) {
        let (starts, view, ready) = self.ready(chain, protection, key);
        TxNext {
            starts,
            view,
            ready,
        }
        .start(contention, lifetime);
    }
}

impl<K, R, C, B, const PLACE: usize, const N: usize, const BYTES: usize> Rests<C>
    for TxLinked<'_, '_, AtRest, K, R, C, B, PLACE, N, BYTES>
where
    K: SettleCounter + ?Sized,
    B: Brand<Window = DmaWindow>,
{
    fn rest(self, chain: C, protection: Protection, key: Option<ChainKey>) {
        let (AtRest, view, ready) = self.ready(chain, protection, key);
        if let Air::Sending { next, .. } = view.queue.slot(&mut view.parts.air.queues) {
            // COPY: what the start needs, kept from here to the end of the chain ahead.
            *next = Some(ready);
        }
    }
}

impl<'d, 'a, 'm, M, K, R, C, B, const PLACE: usize, const N: usize, const BYTES: usize> Next<C>
    for TxNext<'d, 'a, 'm, M, K, R, C, B, PLACE, N, BYTES>
where
    M: MacPlaces,
    K: SettleCounter + Clock + ?Sized,
    B: Brand<Window = DmaWindow>,
    C: Copy,
{
    fn chain(&self) -> C {
        self.ready.chain
    }

    fn start<Edca: Ieee80211Capabilities>(
        self,
        contention: Contention<Edca>,
        lifetime: RemainingLifetime,
    ) {
        let Self {
            starts: Starts { mac, powers },
            mut view,
            ready,
        } = self;
        let queue = view.mac_queue();
        let now = view.parts.counter.now();
        let settings = settings(
            contention,
            lifetime,
            interface(ready.role),
            ready.key,
            view.idle_since_the_last_end(now, mac.channel_busy()),
        );
        let protection = match ready.ppdu {
            Ppdu::Single(went) => went.protection,
            Ppdu::Aggregate(went) => went.protection,
        };
        // MEASURE: the frame behind an RTS, of 20 MHz or as a duplicate of 40.
        let rts = Protection::RtsCts {
            rate: LegacyRate::Ofdm6M,
        };
        let (vector, protection) = match (ready.vector, RESERVES.load(core::sync::atomic::Ordering::SeqCst)) {
            (vector, 0) => (vector, protection),
            (Vector::Legacy { length, .. }, 2) => (
                Vector::Ht {
                    rate: oer_ip_espressif_wifi_mac_block::MacHtRate {
                        mcs: oer_ip_espressif_wifi_mac_block::MacHtMcs::Mcs0,
                        guard_interval: oer_ip_espressif_wifi_mac_block::registers::dictionaries::GuardInterval::Normal,
                        channel_width: oer_ip_espressif_wifi_mac_block::registers::dictionaries::HtChannelWidth::Mhz40,
                    },
                    format: oer_ip_espressif_wifi_mac_block::MacHtTxFormat::SingleMpdu,
                    length: oer_ip_espressif_wifi_mac_block::MacHtLength::of_ampdu(length.get()),
                    minimum: oer_ip_espressif_wifi_mac_block::MacMinimumMpduLength::octets(U32::ZERO),
                },
                rts,
            ),
            (Vector::Legacy { length, .. }, 3) => (
                Vector::He {
                    rate: oer_ip_espressif_wifi_mac_block::MacHeRate {
                        mcs: oer_ip_espressif_wifi_mac_block::MacHeMcs::Mcs0,
                        guard_interval_and_ltf: oer_ip_espressif_wifi_mac_block::registers::he_su_signal_a1::GiLtf::TwoLtf800ns,
                        fec_coding: oer_ip_espressif_wifi_mac_block::registers::dictionaries::FecCoding::Bcc,
                        dcm: oer_ip_espressif_wifi_mac_block::MacHeDcm::Off,
                    },
                    color: oer_protocols_ieee80211_wire::he::BssColor::ZERO,
                    format: oer_ip_espressif_wifi_mac_block::MacHeTxFormat::Smpdu,
                    length: oer_ip_espressif_wifi_mac_block::MacHeApepLength::octets(
                        core::num::NonZeroU16::MIN.saturating_add({
                            // MEASURE: the padding counted, where the PPDU is to break.
                            let octets = u16::try_from(length.get()).unwrap_or(0);
                            let broken = oer_ip_espressif_wifi_mac_block::AIR
                                .load(core::sync::atomic::Ordering::SeqCst)
                                >> 17
                                & 1
                                == 1;
                            if broken {
                                octets.next_multiple_of(4).saturating_add(3)
                            } else {
                                // MEASURE: with the HE Control that the MAC puts in.
                                octets.saturating_add(3).saturating_add(
                                    (oer_ip_espressif_wifi_mac_block::AIR
                                        .load(core::sync::atomic::Ordering::SeqCst)
                                        >> 18
                                        & 1) as u16
                                        * 4,
                                )
                            }
                        }),
                    ),
                    minimum: oer_ip_espressif_wifi_mac_block::MacMinimumMpduLength::octets(U32::ZERO),
                },
                Protection::None,
            ),
            (vector, _) => (vector, rts),
        };
        let program = vector.program(protection, settings, powers);
        mac.start_chain_tx(queue, view.parts.installation, ready.head, program);
        stepped(1, view.queue.get(), now.as_micros());
        const {
            let longest = TxPsdu::<BYTES>::of(Length::constant::<BYTES>(), TxMic::Ccmp128);
            if !bound::fits(octets(longest)) {
                panic!("a chain on the air has its end within the bound");
            }
        }
        let bound = Bound::of_started(now, lifetime);
        view.becomes(Air::Sending {
            chain: ready.chain,
            ppdu: ready.ppdu,
            bound,
            next: None,
        });
    }
}

/// How a chain ended, by its kind alone: what is read of its completion
/// before its queue is taken down. The outcome is made of it once, where it
/// is answered.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EndIs {
    /// The MAC ended it as sent.
    Sent,
    /// It went and nothing answered.
    AckTimeout,
    /// Its RTS was not answered.
    CtsTimeout,
    /// It did not go: another queue won the internal contention, or its RTS failed.
    NotSent,
    /// Its key was refused.
    KeyRefused,
    /// The stop cut it.
    Aborted,
}

/// What a completion is.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Read {
    /// An end of the contract.
    End(EndIs),
    /// What the hardware must not give.
    Anomaly,
}

/// What the `status` of a completion says. Where it parts from the vendor: the pairs `tx-error` and
/// `rts-error` (`tools/vendor/run`).
///
/// SOURCE: `BLOB_LMAC_TX_COMPLETE_STATUS_DISPATCH_20261221` and
/// `BLOB_LMAC_TX_COMPLETE_DETAIL_DISPATCH_20261221` (the model's
/// dictionaries); `TX_ERROR_DETAIL`'s `REFUSED_BEFORE_AIR_16` and `_24`,
/// which the vendor's branches send to the ACK timeout, are what the stand
/// saw for a frame the MAC refused before the air
/// (`HW_WIFIMAC_TX_ENTRY_REQUIRED_20261117`):
/// never an ACK timeout, so never a retry, but an anomaly; 4/4 is the frame
/// the stop cut (`HW_WIFIMAC_STOP_CUTS_TX_20261118`).
pub fn read(status: MacTxCompletionStatus) -> Read {
    use MacTxDetail::{Named, Unnamed};
    match status {
        MacTxCompletionStatus::Success => Read::End(EndIs::Sent),
        MacTxCompletionStatus::RtsError(Named(RtsErrorDetail::SecurityKeyIndexError))
        | MacTxCompletionStatus::TxError(Named(TxErrorDetail::SecurityKeyIndexError)) => {
            Read::End(EndIs::KeyRefused)
        }
        // The vendor's handler only logs an unnamed one and leaves the frame without an end. The MAC
        // completed it with an error of its RTS: the frame was not on the air.
        MacTxCompletionStatus::RtsError(Named(_) | Unnamed(_))
        | MacTxCompletionStatus::TxError(Named(
            TxErrorDetail::Collision1 | TxErrorDetail::Collision3 | TxErrorDetail::Collision5,
        )) => Read::End(EndIs::NotSent),
        MacTxCompletionStatus::CtsTimeout
        | MacTxCompletionStatus::TxError(Named(TxErrorDetail::CtsTimeout)) => {
            Read::End(EndIs::CtsTimeout)
        }
        MacTxCompletionStatus::AckTimeout
        | MacTxCompletionStatus::TxError(Named(TxErrorDetail::AckTimeout) | Unnamed(_)) => {
            Read::End(EndIs::AckTimeout)
        }
        MacTxCompletionStatus::TxError(Named(TxErrorDetail::Collision4)) => {
            Read::End(EndIs::Aborted)
        }
        MacTxCompletionStatus::TxError(Named(
            TxErrorDetail::RefusedBeforeAir16 | TxErrorDetail::RefusedBeforeAir24,
        ))
        | MacTxCompletionStatus::Unnamed { .. } => Read::Anomaly,
    }
}

/// The outcome of a single that ended as `is`, with the response
/// it solicited, if one came.
///
/// Its start is one transmission: the MAC repeats no single on its own.
///
/// SOURCE: the radio pair's case `silent`, run
/// `radio-pair-1797884814417827078` of 2026-12-21: over 200 singles to an
/// address no board holds the receiver's MAC counted 223 unicast frames of
/// other stations, 41 over an equal window with the sender quiet. One
/// repeat of each would have made at least 400. An aggregate's start is
/// the same queue's and the same two words'.
fn outcome(is: EndIs, response: Option<SingleResponse<ResponseSnr>>) -> TxSingleOutcome {
    TxOutcome::Ended(match is {
        EndIs::Sent => match response {
            Some(response) => SingleEnd::Delivered(response),
            None => SingleEnd::AckTimeout,
        },
        EndIs::AckTimeout => SingleEnd::AckTimeout,
        EndIs::CtsTimeout => SingleEnd::CtsTimeout,
        EndIs::NotSent => SingleEnd::ContentionLimit,
        EndIs::KeyRefused => {
            return TxOutcome::Indeterminate(IndeterminateCause::KeyRefused);
        }
        EndIs::Aborted => return TxOutcome::Indeterminate(IndeterminateCause::Aborted),
    })
}

/// The outcome of an aggregate that ended as `is`, with what the
/// MAC captured of its BlockAck.
fn aggregate_outcome(is: EndIs, completion: &MacTxBlockAckCompletion) -> TxAggregateOutcome {
    TxOutcome::Ended(match is {
        EndIs::Sent => match completion.block_ack {
            Some(block_ack) => AggregateEnd::Delivered {
                report: report(block_ack),
                ack: ResponseSnr(completion.tx.ack_level()),
            },
            None => AggregateEnd::AckTimeout,
        },
        EndIs::AckTimeout => AggregateEnd::AckTimeout,
        EndIs::CtsTimeout => AggregateEnd::CtsTimeout,
        EndIs::NotSent => AggregateEnd::ContentionLimit,
        EndIs::KeyRefused => {
            return TxOutcome::Indeterminate(IndeterminateCause::KeyRefused);
        }
        EndIs::Aborted => return TxOutcome::Indeterminate(IndeterminateCause::Aborted),
    })
}

impl<'d, 'a, 'm, M, K, R, C, B, const PLACE: usize, const N: usize, const BYTES: usize> Ended<C>
    for TxEnded<'d, 'a, 'm, M, K, R, C, B, PLACE, N, BYTES>
where
    M: MacPlaces,
    K: SettleCounter + Clock + ?Sized,
    B: Brand<Window = DmaWindow>,
    R: TxIndication,
    C: Copy,
{
    type Sent = TxSent;
    type Next = TxNext<'d, 'a, 'm, M, K, R, C, B, PLACE, N, BYTES>;

    fn settle(self) -> Option<Settled<C, TxSent, Self::Next>> {
        let alone = |(chain, sent)| Settled {
            chain,
            next: None,
            sent,
        };
        let Self { mut view, by } = self;
        let queue = view.mac_queue();
        // MEASURE: before anything of it is taken.
        let kind = match &by {
            EndedBy::Mac(MacTxEnd::Completed(_), _) => 2,
            EndedBy::Mac(MacTxEnd::Collided(_), _) => 3,
            _ => 4,
        };
        let number = view.queue.get();
        stepped(kind, number, view.parts.counter.now().as_micros());
        // MEASURE: the chain behind one that was prepared and not answered goes by contention, unless ARMED says otherwise.
        {
            use core::sync::atomic::Ordering::SeqCst;
            use oer_ip_espressif_wifi_mac_block::{ARMED, FREE};
            let prepared = FREE.load(SeqCst) >> 31 == 1;
            let steps = STEPPED.load(SeqCst).wrapping_sub(1) as usize & 31;
            let word = |at: usize| {
                let place = STEPS.get(steps.wrapping_mul(16).wrapping_add(at));
                place.map_or(0, |word| word.load(SeqCst))
            };
            let by_trigger = word(5) >> 20 & 1 == 1;
            let status = if by_trigger { word(4) } else { word(3) } >> 12 & 15;
            if prepared {
                let free = u32::from(status != 0 && ARMED.load(SeqCst) >> 30 & 1 == 0);
                FREE.store(free, SeqCst);
            }
        }
        match (view.queue.entry(&view.parts.air.queues), by) {
            (
                Air::Sending {
                    chain, ppdu, next, ..
                },
                EndedBy::Mac(MacTxEnd::Completed(completed), starts),
            ) => {
                let (chain, ppdu) = (*chain, *ppdu);
                // Read where it lies: it goes out of the queue's state only where there is one, and the state is
                // written over below.
                let next = next.as_ref().map(|ready| *ready);
                let mac = &mut *starts.mac;
                let (tx, sent) = match ppdu {
                    Ppdu::Single(went) => {
                        let (tx, response) = match went.single {
                            Single::Unanswered(_) => (
                                mac.take_tx_completion(completed),
                                Some(SingleResponse::Unsolicited),
                            ),
                            Single::Acked(_) => {
                                let tx = mac.take_tx_completion(completed);
                                (tx, Some(SingleResponse::Ack(ResponseSnr(tx.ack_level()))))
                            }
                            Single::BlockAckReq(_) => {
                                let completion = mac.take_block_ack_completion(completed);
                                (completion.tx, answered(&completion))
                            }
                        };
                        let sent = match read(tx.status()) {
                            Read::End(is) => Some(Sent::Single {
                                went,
                                outcome: outcome(is, response),
                            }),
                            Read::Anomaly => None,
                        };
                        (tx, sent)
                    }
                    Ppdu::Aggregate(went) => {
                        let completion = mac.take_block_ack_completion(completed);
                        let tx = completion.tx;
                        let sent = match read(tx.status()) {
                            Read::End(is) => Some(Sent::Aggregate {
                                went,
                                outcome: aggregate_outcome(is, &completion),
                            }),
                            Read::Anomaly => None,
                        };
                        (tx, sent)
                    }
                };
                let busy = mac.channel_busy();
                if let MacTxCompletionStatus::RtsError(MacTxDetail::Unnamed(_)) = tx.status() {
                    let counts = &mut view.parts.air.counts;
                    counts.rts_unnamed = counts.rts_unnamed.wrapping_add(1);
                }
                let Some(sent) = sent else {
                    view.held_until_reset(chain, aborted(ppdu), TxAnomaly::Completion(tx));
                    return None;
                };
                view.settled(busy);
                // What the completion and its BlockAck say lies in `sent` by now: the next start writes
                // over the queue's words of them.
                Some(Settled {
                    chain,
                    next: next.map(|ready| TxNext {
                        starts,
                        view,
                        ready,
                    }),
                    sent,
                })
            }
            (
                &Air::Sending { chain, ppdu, .. },
                EndedBy::Mac(MacTxEnd::Collided(collided), Starts { mac, .. }),
            ) => {
                mac.take_collided_tx(collided);
                view.settled(mac.channel_busy());
                Some(alone((chain, kept_by_contention(ppdu))))
            }
            (
                &Air::Sending {
                    chain,
                    ppdu,
                    bound,
                    next,
                },
                EndedBy::Mac(MacTxEnd::TimedOut(timed_out), Starts { mac, .. }),
            ) => {
                let stopped = mac.abort_tx_queue(timed_out, view.parts.counter, |_aborted| ());
                let busy = mac.channel_busy();
                view.stopped(
                    (stopped, TakenBack::TimedOut),
                    (chain, ppdu, next),
                    bound,
                    busy,
                )
                .map(alone)
            }
            (
                &Air::Sending {
                    chain,
                    ppdu,
                    bound,
                    next,
                },
                EndedBy::Bound(mac),
            ) => {
                let by = match bound {
                    Bound::GateCloses => TakenBack::GateCloses,
                    Bound::Waits(_) => TakenBack::NoEdge,
                    // Found on the air, and no end came in the longest exchange there is.
                    Bound::OnAir(_) => {
                        view.held_until_reset(chain, aborted(ppdu), TxAnomaly::NoEnd);
                        return None;
                    }
                };
                let stopped = mac.take_back_tx(queue, view.parts.counter);
                let busy = mac.channel_busy();
                view.stopped((stopped, by), (chain, ppdu, next), bound, busy)
                    .map(alone)
            }
            (&Air::Ended { chain, sent }, EndedBy::Reset) => {
                view.becomes(Air::Free);
                Some(alone((chain, sent)))
            }
            // The view is made of these alone.
            _ => None,
        }
    }
}
