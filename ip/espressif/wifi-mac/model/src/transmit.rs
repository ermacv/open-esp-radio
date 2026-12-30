//! The MAC's five transmit queues that a chain of ours goes on, as a device model for the journal of
//! register accesses. The model is told of the writes to each queue's
//! control word, to the completion acknowledge and to the clears of the timeout and the collision,
//! and it answers their reads. Every other word of `WIFI_MAC` reads as
//! written. A written field is read through the block's host placement over
//! a copy of the block. A read-only field is placed by its generated mask
//! over the word as written.
//!
//! The model is made up for the tests: what the air does with a published
//! chain is the test's lever. It does not come from a run.
//! - A published queue reads VALID set until the air takes its chain
//!   ([`MacTransmitQueues::take_on_air`]).
//! - Once the chain is on the air, VALID reads clear.
//! - [`MacTransmitQueues::end`] raises the queue's completion; its result
//!   word (the status and its detail) reads as the test gives it
//!   ([`MacTransmitQueues::end_with`]), zero (success) otherwise.
//! - An end gives the queue the BlockAck that the test let the MAC capture
//!   ([`MacTransmitQueues::capture`]), or none, for its captured words and their
//!   bit.
//! - A publication is kept with what the queue's words held as it was made
//!   ([`MacTransmitQueues::started`]).
//! - `COMPLETE_CLEAR` reads clear while completions are raised: this alone
//!   comes from a run (`HW_WIFIMAC_TX_COMPLETE_CLEAR_READS_ZERO_20261221`).
//! - Every write that clears a queue's ENABLE is counted
//!   ([`MacTransmitQueues::disables`]).
//! - A queue that collides ([`MacTransmitQueues::collide`]) sends nothing while its bit stands, and
//!   goes on with its chain when the bit alone is cleared
//!   (`HW_WIFIMAC_TX_TIE_OF_TWO_QUEUES_20261225`).
//! - The channel's busy time grows by what the test has another station send
//!   ([`MacTransmitQueues::another_sends`]); the board's own frames, which the MAC counts too, are not in it.
//! - A queue the test sticks ([`MacTransmitQueues::stick`]) reads ENABLE and
//!   VALID set whatever is written.

use core::cell::{Cell, RefCell};
use oer_ip_espressif_wifi_mac_block::{MacKeyEntryIndex, MacTxQueueIndex};

use std::{vec, vec::Vec};

use oer_ip_espressif_wifi_mac_block::registers::{
    MacWords, alternate, aux_c, complete_clear, complete_state, config, control_n, plcp1, primary,
    primary_busy_micros, queue_state, queue_state_clear, tx_block_ack_bitmap_high_q0,
    tx_block_ack_bitmap_high_q1, tx_block_ack_bitmap_high_q2, tx_block_ack_bitmap_high_q3,
    tx_block_ack_bitmap_high_q4, tx_block_ack_bitmap_low_q0, tx_block_ack_bitmap_low_q1,
    tx_block_ack_bitmap_low_q2, tx_block_ack_bitmap_low_q3, tx_block_ack_bitmap_low_q4,
    tx_block_ack_control_sequence_q0, tx_block_ack_control_sequence_q1,
    tx_block_ack_control_sequence_q2, tx_block_ack_control_sequence_q3,
    tx_block_ack_control_sequence_q4, tx_block_ack_transmitter_address_high_q0,
    tx_block_ack_transmitter_address_high_q1, tx_block_ack_transmitter_address_high_q2,
    tx_block_ack_transmitter_address_high_q3, tx_block_ack_transmitter_address_high_q4,
    tx_queue_information_q0 as information, tx_queue_information_q1, tx_queue_information_q2,
    tx_queue_information_q3, tx_queue_information_q4,
};
use oer_portable_machine_model::{Answers, BlockFacts, BlockWords, Read, Region, Write, offset};
use oer_portable_memory_dma::DmaWindow;
use oer_portable_values_address_space::Offset;
use oer_portable_values_bounded::bits::U32;

/// The words of the block a copy holds: the block's window.
const WIFI_MAC_WORDS: usize = oer_ip_espressif_wifi_mac_block::registers::SIZE / 4;

/// The memory of a descriptor's address in the copy: a copy reaches any, and the model moves
/// none of its bits.
enum Kept {}

impl DmaWindow for Kept {
    const RANGE: core::ops::Range<u32> = 0..1 << 20;
}

/// Where one queue's chain stands, as the hardware holds it.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum QueueIs {
    /// Not published, disabled, or its chain's completion acknowledged.
    #[default]
    Idle,
    /// Published: ENABLE and VALID set, the chain not yet on the air.
    Published,
    /// The air took the chain: VALID reads clear.
    OnAir,
    /// The chain ended: its completion is raised until acknowledged.
    Ended,
}

/// A publication as its queue's words held it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Started {
    /// The queue.
    pub queue: MacTxQueueIndex,
    /// The low twenty bits of the head descriptor's address.
    pub head: u32,
    /// What the PPDU awaits, a code of [`control_n::PlcpFormat`].
    pub format: U32<{ control_n::PLCP_FORMAT_WIDTH }>,
    /// The AIFSN, in slots.
    pub aifsn: u8,
    /// The backoff, in slots.
    pub backoff: u16,
    /// The time after which the hardware takes the chain back, in TU.
    pub timeout: u16,
    /// The entry of the key table that the queue names, whether a frame of the chain is sealed
    /// or not.
    pub key: MacKeyEntryIndex,
}

/// A BlockAck that the MAC captured for a queue.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Captured {
    /// The sequence number of its window's first frame.
    pub start: u16,
    /// The frames it acknowledges, from the first.
    pub bitmap: u64,
}

/// What the queues' words hold that the hardware writes and of which no record says when or what: the
/// model asks its test for it. Each queue reads the same, and each word is given whole, of which the
/// model takes the bits that are the hardware's and not its own to say.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Unrecorded {
    /// The queues that `QUEUE_STATE` gives as in a trigger's flow, a bit a queue.
    pub in_flow: U32<8>,
    /// `TX_QUEUE_INFORMATION`: the frames that answered triggers.
    pub information: u32,
    /// `PRIMARY` beside its status and its detail: the answer's level among them.
    pub primary: u32,
    /// `ALTERNATE`, the result of a frame that answered a trigger.
    pub alternate: u32,
    /// `AUX_C`: when the frame went and its answer came.
    pub aux_c: u32,
    /// `TX_BLOCK_ACK_CONTROL_SEQUENCE` beside the sequence number: the TID or the control.
    pub control: u32,
    /// `TX_BLOCK_ACK_TRANSMITTER_ADDRESS_HIGH` beside the BlockAck's own bit.
    pub address: u32,
}

impl Unrecorded {
    /// Each of them zero: for a run whose code decides nothing by them.
    pub const ZERO: Self = Self {
        in_flow: U32::ZERO,
        information: 0,
        primary: 0,
        alternate: 0,
        aux_c: 0,
        control: 0,
        address: 0,
    };
}

/// The bits of a queue's information word that the hardware writes.
const INFORMATION_BITS: u32 = information::TRIGGER_BASED_PACKET_COUNT_MASK
    | information::LAST_TX_WAS_TRIGGER_BASED_MASK
    | information::BITS_25_31_OPAQUE_MASK;
/// The same of `PRIMARY` but its status and detail.
const PRIMARY_BITS: u32 = primary::ACK_LEVEL_MASK
    | primary::MATCH_MASK
    | primary::TIMES_VALID_MASK
    | primary::WENT_BANDWIDTH_MASK
    | primary::BITS_27_31_OPAQUE_MASK;
/// The same of `ALTERNATE`.
const ALTERNATE_BITS: u32 = alternate::DETAIL_MASK
    | alternate::STATUS_MASK
    | alternate::MATCH_MASK
    | alternate::BITS_16_30_OPAQUE_MASK;

/// One queue as the model holds it.
#[derive(Debug, Default)]
struct Queue {
    is: Cell<QueueIs>,
    /// The completion raised and not acknowledged.
    completion: Cell<bool>,
    /// The timeout edge raised and not cleared.
    timeout: Cell<bool>,
    /// The collision raised and not cleared.
    collision: Cell<bool>,
    /// The publications counted.
    publications: Cell<usize>,
    /// The writes that cleared ENABLE, counted.
    disables: Cell<usize>,
    /// The status and detail of the last end, in their fields' places.
    result: Cell<u32>,
    /// `CONFIG` as it was last written.
    config: Cell<u32>,
    /// `PLCP1` as it was last written.
    plcp1: Cell<u32>,
    /// The BlockAck of the next end, then that of the last.
    next: Cell<Option<Captured>>,
    captured: Cell<Option<Captured>>,
}

/// The MAC's five transmit queues that a chain of ours goes on, routed by `WIFI_MAC`, over `rest`,
/// the answers of every other region.
#[derive(Debug)]
pub struct MacTransmitQueues<A> {
    /// By their banks.
    queues: [Queue; control_n::COUNT],
    started: RefCell<Vec<Started>>,
    /// How long the channel was busy, in microseconds.
    busy: Cell<u32>,
    /// The block's region in the journal.
    region: Region,
    unrecorded: Unrecorded,
    /// The answers of the words no model owns.
    pub rest: A,
}

impl<A> MacTransmitQueues<A> {
    /// Every queue idle, over `rest`, the block at `region`; `unrecorded` is what no record says of the
    /// queues' words.
    pub fn new(region: Region, unrecorded: Unrecorded, rest: A) -> Self {
        Self {
            region,
            unrecorded,
            queues: Default::default(),
            started: RefCell::default(),
            busy: Cell::default(),
            rest,
        }
    }

    fn queue(&self, queue: MacTxQueueIndex) -> &Queue {
        queue.bank().entry(&self.queues)
    }

    /// Where `queue`'s chain stands.
    pub fn is(&self, queue: MacTxQueueIndex) -> QueueIs {
        self.queue(queue).is.get()
    }

    /// How many times `queue` was published.
    pub fn publications(&self, queue: MacTxQueueIndex) -> usize {
        self.queue(queue).publications.get()
    }

    /// The publications of every queue since the last call, in their order.
    pub fn started(&self) -> Vec<Started> {
        self.started.take()
    }

    /// The next end of `queue`'s chain comes with the BlockAck `captured`.
    pub fn capture(&self, queue: MacTxQueueIndex, captured: Captured) {
        self.queue(queue).next.set(Some(captured));
    }

    /// How many writes cleared `queue`'s ENABLE.
    pub fn disables(&self, queue: MacTxQueueIndex) -> usize {
        self.queue(queue).disables.get()
    }

    /// The air takes `queue`'s published chain.
    pub fn take_on_air(&self, queue: MacTxQueueIndex) {
        let queue = self.queue(queue);
        if queue.is.get() == QueueIs::Published && !queue.collision.get() {
            queue.is.set(QueueIs::OnAir);
        }
    }

    /// Another station keeps the channel busy for `micros`.
    pub fn another_sends(&self, micros: u32) {
        self.busy.set(self.busy.get().wrapping_add(micros));
    }

    /// `queue`'s chain on the air ends in success: its completion is
    /// raised.
    pub fn end(&self, queue: MacTxQueueIndex) {
        self.end_with(queue, U32::ZERO, U32::ZERO);
    }

    /// `queue`'s chain on the air ends with `status` and its `detail`: its
    /// completion is raised.
    pub fn end_with(
        &self,
        queue: MacTxQueueIndex,
        status: U32<{ primary::STATUS_WIDTH }>,
        detail: U32<{ primary::DETAIL_WIDTH }>,
    ) {
        let queue = self.queue(queue);
        if queue.is.get() == QueueIs::OnAir {
            queue.is.set(QueueIs::Ended);
            queue.completion.set(true);
            queue.captured.set(queue.next.take());
            queue.result.set(
                (status.get() << primary::STATUS_START) | (detail.get() << primary::DETAIL_START),
            );
        }
    }

    /// `queue`'s published chain loses its slot to another queue's.
    pub fn collide(&self, queue: MacTxQueueIndex) {
        let queue = self.queue(queue);
        if queue.is.get() == QueueIs::Published {
            queue.collision.set(true);
        }
    }

    /// `queue`'s timeout edge rises.
    pub fn time_out(&self, queue: MacTxQueueIndex) {
        self.queue(queue).timeout.set(true);
    }

    /// The MAC's reset: no queue has a chain and none has an end raised.
    pub fn reset(&self) {
        for queue in &self.queues {
            queue.is.set(QueueIs::Idle);
            queue.completion.set(false);
            queue.timeout.set(false);
            queue.collision.set(false);
            queue.next.set(None);
        }
    }

    /// The queues told of `write`, a write of `WIFI_MAC`.
    fn written(&self, write: &Write) {
        let word = write.offset.get() / 4;
        if word == offset!(complete_clear::OFFSET).get() / 4 {
            for (queue, mask) in each_queue(COMPLETE_CLEAR_MASKS) {
                if write.value & mask != 0 {
                    let held = self.queue(queue);
                    held.completion.set(false);
                    if held.is.get() == QueueIs::Ended {
                        held.is.set(QueueIs::Idle);
                    }
                }
            }
            return;
        }
        if word == offset!(queue_state_clear::OFFSET).get() / 4 {
            for (queue, mask) in each_queue(TIMEOUT_CLEAR_MASKS) {
                if write.value & mask != 0 {
                    self.queue(queue).timeout.set(false);
                }
            }
            for (queue, mask) in each_queue(COLLISION_CLEAR_MASKS) {
                if write.value & mask != 0 {
                    self.queue(queue).collision.set(false);
                }
            }
            return;
        }
        if let Some(queue) = queue_at(write.offset.get(), config::OFFSET, config::STRIDE) {
            self.queue(queue).config.set(write.word);
            return;
        }
        if let Some(queue) = queue_at(write.offset.get(), plcp1::OFFSET, plcp1::STRIDE) {
            self.queue(queue).plcp1.set(write.word);
            return;
        }
        let Some(queue) = control_queue(write.offset.get()) else {
            return;
        };
        let Some((enable, valid)) = control_fields(queue, write.word) else {
            return;
        };
        let held = self.queue(queue);
        if !enable {
            held.disables.set(held.disables.get().saturating_add(1));
        }
        let is = match (held.is.get(), enable, valid) {
            (_, false, _) => QueueIs::Idle,
            (QueueIs::Idle, true, true) => {
                held.publications
                    .set(held.publications.get().saturating_add(1));
                self.started.borrow_mut().extend(publication(
                    queue,
                    write.word,
                    held.config.get(),
                    held.plcp1.get(),
                ));
                QueueIs::Published
            }
            // Invalidated before the air took it: the hardware sends nothing.
            (QueueIs::Published, true, false) => QueueIs::Idle,
            (is, true, _) => is,
        };
        held.is.set(is);
    }

    /// The word that `read`, a read of `WIFI_MAC`, finds if a queue owns it.
    fn found(&self, read: &Read) -> Option<(u32, u32)> {
        let word = read.offset.get() / 4;
        if word == offset!(complete_state::OFFSET).get() / 4 {
            let (ours, ended) = self.place(COMPLETE_STATE_MASKS, |queue| queue.completion.get());
            return Some((ours | OTHER_COMPLETIONS, ended));
        }
        if word == offset!(complete_clear::OFFSET).get() / 4 {
            // SOURCE: HW_WIFIMAC_TX_COMPLETE_CLEAR_READS_ZERO_20261221.
            return Some(self.place(COMPLETE_CLEAR_MASKS, |_| false));
        }
        if word == offset!(queue_state::OFFSET).get() / 4 {
            let (timeout, timed_out) = self.place(TIMEOUT_STATE_MASKS, |queue| queue.timeout.get());
            let (collision, collided) =
                self.place(COLLISION_STATE_MASKS, |queue| queue.collision.get());
            return Some((
                timeout | collision | OTHER_QUEUE_STATES | TRIGGER_FLOW,
                self.unrecorded
                    .in_flow
                    .place::<{ queue_state::TRIGGER_FLOW_QUEUE_0_START }>(timed_out | collided),
            ));
        }
        if let Some(queue) = result_queue(read.offset.get()) {
            let fields = primary::STATUS_MASK | primary::DETAIL_MASK;
            let result = self.queue(queue).result.get() & fields;
            return Some((
                fields | PRIMARY_BITS,
                result | self.unrecorded.primary & PRIMARY_BITS,
            ));
        }
        if queue_at(read.offset.get(), alternate::OFFSET, alternate::STRIDE).is_some() {
            return Some((ALTERNATE_BITS, self.unrecorded.alternate));
        }
        if queue_at(read.offset.get(), aux_c::OFFSET, aux_c::STRIDE).is_some() {
            return Some((u32::MAX, self.unrecorded.aux_c));
        }
        if INFORMATION.contains(&read.offset) {
            return Some((INFORMATION_BITS, self.unrecorded.information));
        }
        if let Some(answer) = self.captured(read) {
            return Some(answer);
        }
        let queue = control_queue(read.offset.get())?;
        let held = self.queue(queue);
        let (enable, _) = control_fields(queue, read.word)?;
        // The MAC clears both as the chain ends
        // (`HW_WIFIMAC_TX_COMPLETION_RELEASES_20261227`).
        let enable = enable && !matches!(held.is.get(), QueueIs::Ended | QueueIs::Idle);
        let valid = held.is.get() == QueueIs::Published;
        with_control(queue, read.word, enable, valid).map(|word| (u32::MAX, word))
    }

    /// The word that `read` finds if it is of a queue's captured BlockAck.
    fn captured(&self, read: &Read) -> Option<(u32, u32)> {
        let (queue, word) = QUEUES
            .into_iter()
            .zip(CAPTURED)
            .find_map(|(queue, words)| {
                words
                    .into_iter()
                    .find(|(offset, _)| {
                        offset / 4 == usize::try_from(read.offset.get() / 4).unwrap_or(usize::MAX)
                    })
                    .map(|(_, word)| (queue, word))
            })?;
        let captured = self.queue(queue).captured.get();
        let Captured { start, bitmap } = captured.unwrap_or(Captured {
            start: 0,
            bitmap: 0,
        });
        Some(match word {
            CapturedWord::Sequence { mask, start: place } => {
                let control = tx_block_ack_control_sequence_q0::TID_OR_CONTROL_MASK;
                (
                    mask | control,
                    u32::from(start) << place & mask | self.unrecorded.control & control,
                )
            }
            CapturedWord::BitmapLow => {
                (u32::MAX, u32::try_from(bitmap & u64::from(u32::MAX)).ok()?)
            }
            CapturedWord::BitmapHigh => (u32::MAX, u32::try_from(bitmap >> 32).ok()?),
            CapturedWord::Received { mask } => {
                use tx_block_ack_transmitter_address_high_q0 as high;
                let beside =
                    high::ADDRESS_BYTES_4_5_MASK | high::ACK_TID_MASK | high::ACK_RECEIVED_MASK;
                (
                    mask | beside,
                    self.unrecorded.address & beside | if captured.is_some() { mask } else { 0 },
                )
            }
        })
    }

    /// The read-only bits of each queue in `masks`, and those of them that stand: where `raised`
    /// says.
    fn place(&self, masks: [u32; QUEUES.len()], raised: impl Fn(&Queue) -> bool) -> (u32, u32) {
        each_queue(masks).fold((0, 0), |(all, stands), (queue, mask)| {
            let stands = match raised(self.queue(queue)) {
                true => stands | mask,
                false => stands,
            };
            (all | mask, stands)
        })
    }
}

impl<A: Answers> Answers for MacTransmitQueues<A> {
    fn facts(&self, region: Region) -> Option<&'static BlockFacts> {
        self.rest.facts(region)
    }

    fn lost_with_the_clock_shut(&self, region: Region, offset: Offset) -> bool {
        self.rest.lost_with_the_clock_shut(region, offset)
    }

    fn resets(&self, write: &Write) -> &'static [Region] {
        self.rest.resets(write)
    }

    fn reset(&self, region: Region, block: &mut BlockWords<'_>) {
        self.rest.reset(region, block);
    }

    fn written(&self, block: &mut BlockWords<'_>, write: &Write) {
        if write.region == self.region {
            Self::written(self, write);
        }
        // The model under it has words of the same block.
        self.rest.written(block, write);
    }

    fn read(&self, block: &mut BlockWords<'_>, read: &Read) {
        if read.region == self.region && read.offset == offset!(primary_busy_micros::OFFSET) {
            block.set(read.offset, self.busy.get());
            return;
        }
        if read.region == self.region
            && let Some((said, word)) = self.found(read)
        {
            block.put(read.offset, said, word);
            return;
        }
        self.rest.read(block, read);
    }
}

const COMPLETE_STATE_MASKS: [u32; QUEUES.len()] = [
    complete_state::QUEUE_0_MASK,
    complete_state::QUEUE_1_MASK,
    complete_state::QUEUE_2_MASK,
    complete_state::QUEUE_3_MASK,
    complete_state::QUEUE_4_MASK,
];
/// The completions of the three queues that no chain of ours goes on: a queue that sends nothing raises
/// none.
///
/// SOURCE: HW_WIFIMAC_TX_QUEUES_4_7_EDCA_20261222: a queue's bit is its own frames' alone.
const OTHER_COMPLETIONS: u32 =
    complete_state::QUEUE_5_MASK | complete_state::QUEUE_6_MASK | complete_state::QUEUE_7_MASK;
/// The timeouts and the collisions of the same three: a queue that no frame waits on has neither.
///
/// SOURCE: HW_WIFIMAC_TX_QUEUES_4_7_EDCA_20261222 and HW_WIFIMAC_EIGHT_TX_QUEUES_ALIKE_20261227: they do as the
/// first five, whose bits rise with a frame of their own.
const OTHER_QUEUE_STATES: u32 = queue_state::TIMEOUT_QUEUE_5_MASK
    | queue_state::TIMEOUT_QUEUE_6_MASK
    | queue_state::TIMEOUT_QUEUE_7_MASK
    | queue_state::COLLISION_QUEUE_5_MASK
    | queue_state::COLLISION_QUEUE_6_MASK
    | queue_state::COLLISION_QUEUE_7_MASK;
/// The byte of the queues in a trigger's flow, from its first queue's bit on.
const TRIGGER_FLOW: u32 = U32::<8>::ONES.place::<{ queue_state::TRIGGER_FLOW_QUEUE_0_START }>(0);
/// Each queue's information word.
const INFORMATION: [Offset; QUEUES.len()] = [
    offset!(information::OFFSET),
    offset!(tx_queue_information_q1::OFFSET),
    offset!(tx_queue_information_q2::OFFSET),
    offset!(tx_queue_information_q3::OFFSET),
    offset!(tx_queue_information_q4::OFFSET),
];
const COMPLETE_CLEAR_MASKS: [u32; QUEUES.len()] = [
    complete_clear::QUEUE_0_MASK,
    complete_clear::QUEUE_1_MASK,
    complete_clear::QUEUE_2_MASK,
    complete_clear::QUEUE_3_MASK,
    complete_clear::QUEUE_4_MASK,
];
const TIMEOUT_STATE_MASKS: [u32; QUEUES.len()] = [
    queue_state::TIMEOUT_QUEUE_0_MASK,
    queue_state::TIMEOUT_QUEUE_1_MASK,
    queue_state::TIMEOUT_QUEUE_2_MASK,
    queue_state::TIMEOUT_QUEUE_3_MASK,
    queue_state::TIMEOUT_QUEUE_4_MASK,
];
const TIMEOUT_CLEAR_MASKS: [u32; QUEUES.len()] = [
    queue_state_clear::TIMEOUT_QUEUE_0_MASK,
    queue_state_clear::TIMEOUT_QUEUE_1_MASK,
    queue_state_clear::TIMEOUT_QUEUE_2_MASK,
    queue_state_clear::TIMEOUT_QUEUE_3_MASK,
    queue_state_clear::TIMEOUT_QUEUE_4_MASK,
];

const COLLISION_STATE_MASKS: [u32; QUEUES.len()] = [
    queue_state::COLLISION_QUEUE_0_MASK,
    queue_state::COLLISION_QUEUE_1_MASK,
    queue_state::COLLISION_QUEUE_2_MASK,
    queue_state::COLLISION_QUEUE_3_MASK,
    queue_state::COLLISION_QUEUE_4_MASK,
];
const COLLISION_CLEAR_MASKS: [u32; QUEUES.len()] = [
    queue_state_clear::COLLISION_QUEUE_0_MASK,
    queue_state_clear::COLLISION_QUEUE_1_MASK,
    queue_state_clear::COLLISION_QUEUE_2_MASK,
    queue_state_clear::COLLISION_QUEUE_3_MASK,
    queue_state_clear::COLLISION_QUEUE_4_MASK,
];

const QUEUES: [MacTxQueueIndex; 5] = MacTxQueueIndex::ALL;

/// Each queue with its bit of `masks`.
fn each_queue(masks: [u32; QUEUES.len()]) -> impl Iterator<Item = (MacTxQueueIndex, u32)> {
    QUEUES.into_iter().zip(masks)
}

/// The index in the block of `queue`'s word of an array of eight, `stride` octets apart from
/// `first`.
fn word_of(first: usize, stride: usize, queue: MacTxQueueIndex) -> usize {
    first.saturating_add(stride.saturating_mul(queue.bank().get())) / 4
}

/// The queue whose word of an array of eight, `stride` octets apart from `first`,
/// lies at byte `at`, if one does.
fn queue_at(at: u32, first: usize, stride: usize) -> Option<MacTxQueueIndex> {
    QUEUES.into_iter().find(|queue| {
        word_of(first, stride, *queue) == usize::try_from(at / 4).unwrap_or(usize::MAX)
    })
}

/// The queue whose control word lies at byte `at`, if one does.
fn control_queue(at: u32) -> Option<MacTxQueueIndex> {
    queue_at(at, control_n::OFFSET, control_n::STRIDE)
}

/// The queue whose primary result word lies at byte `at`, if one does.
fn result_queue(at: u32) -> Option<MacTxQueueIndex> {
    queue_at(at, primary::OFFSET, primary::STRIDE)
}

/// What `queue`'s publication by the control word `control` started, `config` its
/// other word and `plcp1` its vector's: each read through the unit's division over a copy of the block.
fn publication(queue: MacTxQueueIndex, control: u32, config: u32, plcp1: u32) -> Option<Started> {
    let mut words = vec![0; WIFI_MAC_WORDS];
    *words.get_mut(control_word(queue))? = control;
    *words.get_mut(word_of(config::OFFSET, config::STRIDE, queue))? = config;
    *words.get_mut(word_of(plcp1::OFFSET, plcp1::STRIDE, queue))? = plcp1;
    let key = MacWords::host(&mut words)
        .ok()?
        .read_plcp1(queue.bank())
        .key_entry_index();
    let part = MacWords::host(&mut words).ok()?;
    let config = part.read_config(queue.bank());
    let control = part.read_control_n(queue.bank());
    Some(Started {
        queue,
        head: control.descriptor_address_low().get(),
        format: control.plcp_format(),
        aifsn: u8::try_from(config.aifsn().get()).ok()?,
        backoff: u16::try_from(config.contention_window().get()).ok()?,
        timeout: u16::try_from(config.timeout().get()).ok()?,
        key: MacKeyEntryIndex::new(usize::from(key.to_u8())).ok()?,
    })
}

/// What a word of a queue's captured BlockAck holds of it.
#[derive(Clone, Copy)]
enum CapturedWord {
    Sequence { mask: u32, start: u32 },
    BitmapLow,
    BitmapHigh,
    Received { mask: u32 },
}

/// Each queue's four words by their offsets.
const CAPTURED: [[(usize, CapturedWord); 4]; QUEUES.len()] = {
    macro_rules! words {
        ($sequence:ident, $low:ident, $high:ident, $address:ident) => {
            [
                (
                    $sequence::OFFSET,
                    CapturedWord::Sequence {
                        mask: $sequence::STARTING_SEQUENCE_MASK,
                        start: $sequence::STARTING_SEQUENCE_START,
                    },
                ),
                ($low::OFFSET, CapturedWord::BitmapLow),
                ($high::OFFSET, CapturedWord::BitmapHigh),
                (
                    $address::OFFSET,
                    CapturedWord::Received {
                        mask: $address::BLOCK_ACK_RECEIVED_MASK,
                    },
                ),
            ]
        };
    }
    [
        words!(
            tx_block_ack_control_sequence_q0,
            tx_block_ack_bitmap_low_q0,
            tx_block_ack_bitmap_high_q0,
            tx_block_ack_transmitter_address_high_q0
        ),
        words!(
            tx_block_ack_control_sequence_q1,
            tx_block_ack_bitmap_low_q1,
            tx_block_ack_bitmap_high_q1,
            tx_block_ack_transmitter_address_high_q1
        ),
        words!(
            tx_block_ack_control_sequence_q2,
            tx_block_ack_bitmap_low_q2,
            tx_block_ack_bitmap_high_q2,
            tx_block_ack_transmitter_address_high_q2
        ),
        words!(
            tx_block_ack_control_sequence_q3,
            tx_block_ack_bitmap_low_q3,
            tx_block_ack_bitmap_high_q3,
            tx_block_ack_transmitter_address_high_q3
        ),
        words!(
            tx_block_ack_control_sequence_q4,
            tx_block_ack_bitmap_low_q4,
            tx_block_ack_bitmap_high_q4,
            tx_block_ack_transmitter_address_high_q4
        ),
    ]
};

/// ENABLE and VALID of `queue`'s control word `word`, read through the
/// PAC's part over a copy of the block.
fn control_fields(queue: MacTxQueueIndex, word: u32) -> Option<(bool, bool)> {
    let mut words = vec![0; WIFI_MAC_WORDS];
    *words.get_mut(control_word(queue))? = word;
    let control = MacWords::host(&mut words).ok()?;
    let read = control.read_control_n(queue.bank());
    Some((read.enable(), read.valid()))
}

/// `queue`'s control word `word` with ENABLE and VALID as given.
fn with_control(queue: MacTxQueueIndex, word: u32, enable: bool, valid: bool) -> Option<u32> {
    let mut words = vec![0; WIFI_MAC_WORDS];
    *words.get_mut(control_word(queue))? = word;
    MacWords::host(&mut words).ok()?.modify_control_n(
        queue.bank(),
        |w: &mut control_n::W<Kept>| {
            w.assign_enable(enable).assign_valid(valid);
        },
    );
    words.get(control_word(queue)).copied()
}

/// The word index of `queue`'s control word in the block.
fn control_word(queue: MacTxQueueIndex) -> usize {
    word_of(control_n::OFFSET, control_n::STRIDE, queue)
}
