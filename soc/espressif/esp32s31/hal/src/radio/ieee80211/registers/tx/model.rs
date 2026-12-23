//! The MAC's four transmit queues as a device model for the journal of
//! register accesses. The model is told of the writes to each queue's
//! control word, to the completion acknowledge and to the timeout clear,
//! and it answers their reads. Every other word of `WIFI_MAC` reads as
//! written. A written field is read through the PAC's host placement over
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
//! - `COMPLETE_CLEAR` reads clear while completions are raised: this alone
//!   comes from a run (`HW_WIFIMAC_TX_COMPLETE_CLEAR_READS_ZERO_20261221`).
//! - Every write that clears a queue's ENABLE is counted
//!   ([`MacTransmitQueues::disables`]).
//! - A queue the test sticks ([`MacTransmitQueues::stick`]) reads ENABLE and
//!   VALID set whatever is written.

use core::cell::Cell;

use alloc::vec;

use oer_ip_espressif_wifi_mac_block::registers::{
    TxQueueControl, complete_clear, complete_state, control_n, primary, queue_state,
    queue_state_clear,
};
use oer_portable_machine_model::{Answers, Read, Write, offset};
use oer_portable_values_bounded::Index;
use oer_portable_values_bounded::bits::U32;
use oer_soc_espressif_esp32s31_pac::instances;

use crate::layouts::DmaWindow;
use crate::types::MacTxQueueIndex;
use oer_soc_espressif_esp32s31_testing_models::regions;

/// The words of the block a copy holds: the block's window.
const WIFI_MAC_WORDS: usize = instances::wifi_mac::SIZE / 4;

/// Where one queue's chain stands, as the hardware holds it.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum QueueIs {
    /// Not published, or disabled.
    #[default]
    Idle,
    /// Published: ENABLE and VALID set, the chain not yet on the air.
    Published,
    /// The air took the chain: VALID reads clear.
    OnAir,
    /// The chain ended: its completion is raised until acknowledged.
    Ended,
}

/// One queue as the model holds it.
#[derive(Debug, Default)]
struct Queue {
    is: Cell<QueueIs>,
    /// The completion raised and not acknowledged.
    completion: Cell<bool>,
    /// The timeout edge raised and not cleared.
    timeout: Cell<bool>,
    /// ENABLE and VALID read set whatever is written.
    stuck: Cell<bool>,
    /// The publications counted.
    publications: Cell<usize>,
    /// The writes that cleared ENABLE, counted.
    disables: Cell<usize>,
    /// The status and detail of the last end, in their fields' places.
    result: Cell<u32>,
}

/// The MAC's four transmit queues, routed by `WIFI_MAC`, over `rest`, the
/// answers of every other region.
#[derive(Debug)]
pub struct MacTransmitQueues<A> {
    queues: [Queue; 4],
    /// The answers of the words no model owns.
    pub rest: A,
}

impl<A> MacTransmitQueues<A> {
    /// Every queue idle, over `rest`.
    pub fn new(rest: A) -> Self {
        Self {
            queues: Default::default(),
            rest,
        }
    }

    fn queue(&self, queue: MacTxQueueIndex) -> &Queue {
        bank(queue).entry(&self.queues)
    }

    /// Where `queue`'s chain stands.
    pub fn is(&self, queue: MacTxQueueIndex) -> QueueIs {
        self.queue(queue).is.get()
    }

    /// How many times `queue` was published.
    pub fn publications(&self, queue: MacTxQueueIndex) -> usize {
        self.queue(queue).publications.get()
    }

    /// How many writes cleared `queue`'s ENABLE.
    pub fn disables(&self, queue: MacTxQueueIndex) -> usize {
        self.queue(queue).disables.get()
    }

    /// The air takes `queue`'s published chain.
    pub fn take_on_air(&self, queue: MacTxQueueIndex) {
        let queue = self.queue(queue);
        if queue.is.get() == QueueIs::Published {
            queue.is.set(QueueIs::OnAir);
        }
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
            queue.result.set(
                (status.get() << primary::STATUS_START) | (detail.get() << primary::DETAIL_START),
            );
        }
    }

    /// `queue`'s timeout edge rises.
    pub fn time_out(&self, queue: MacTxQueueIndex) {
        self.queue(queue).timeout.set(true);
    }

    /// `queue` reads ENABLE and VALID set from now on, whatever is written.
    pub fn stick(&self, queue: MacTxQueueIndex) {
        self.queue(queue).stuck.set(true);
    }

    /// The queues told of `write`, a write of `WIFI_MAC`.
    fn written(&self, write: &Write) {
        let word = write.offset.get() / 4;
        if word == offset!(complete_clear::OFFSET).get() / 4 {
            for (queue, mask) in each_queue(COMPLETE_CLEAR_MASKS) {
                if write.value & mask != 0 {
                    self.queue(queue).completion.set(false);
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
                QueueIs::Published
            }
            // Invalidated before the air took it: the hardware sends nothing.
            (QueueIs::Published, true, false) => QueueIs::Idle,
            (is, true, _) => is,
        };
        held.is.set(is);
    }

    /// The answer of `read`, a read of `WIFI_MAC`, if a queue owns its word.
    fn answer(&self, read: &Read) -> Option<u32> {
        let word = read.offset.get() / 4;
        if word == offset!(complete_state::OFFSET).get() / 4 {
            return Some(self.place(read.written(), COMPLETE_STATE_MASKS, |queue| {
                queue.completion.get()
            }));
        }
        if word == offset!(complete_clear::OFFSET).get() / 4 {
            // SOURCE: HW_WIFIMAC_TX_COMPLETE_CLEAR_READS_ZERO_20261221.
            return Some(self.place(read.written(), COMPLETE_CLEAR_MASKS, |_| false));
        }
        if word == offset!(queue_state::OFFSET).get() / 4 {
            return Some(self.place(read.written(), TIMEOUT_STATE_MASKS, |queue| {
                queue.timeout.get()
            }));
        }
        if let Some(queue) = result_queue(read.offset.get()) {
            let fields = primary::STATUS_MASK | primary::DETAIL_MASK;
            return Some(read.written() & !fields | self.queue(queue).result.get());
        }
        let queue = control_queue(read.offset.get())?;
        let held = self.queue(queue);
        let (enable, valid) = if held.stuck.get() {
            (true, true)
        } else {
            let (enable, _) = control_fields(queue, read.written())?;
            (enable, held.is.get() == QueueIs::Published)
        };
        with_control(queue, read.written(), enable, valid)
    }

    /// The read-only bits of each queue in `masks`, set where `raised`
    /// says, over the word as written.
    fn place(&self, written: u32, masks: [u32; 4], raised: impl Fn(&Queue) -> bool) -> u32 {
        each_queue(masks).fold(
            written & !masks.iter().fold(0, |all, mask| all | mask),
            |word, (queue, mask)| {
                if raised(self.queue(queue)) {
                    word | mask
                } else {
                    word
                }
            },
        )
    }
}

impl<A: Answers> Answers for MacTransmitQueues<A> {
    fn kept(&self, write: &Write) -> u32 {
        if write.region == regions::wifi_mac::REGION {
            write.word
        } else {
            self.rest.kept(write)
        }
    }

    fn written(&self, write: &Write) {
        if write.region == regions::wifi_mac::REGION {
            Self::written(self, write);
        } else {
            self.rest.written(write);
        }
    }

    fn answer(&self, read: &Read) -> u32 {
        if read.region == regions::wifi_mac::REGION
            && let Some(answer) = Self::answer(self, read)
        {
            return answer;
        }
        self.rest.answer(read)
    }
}

const COMPLETE_STATE_MASKS: [u32; 4] = [
    complete_state::QUEUE_0_MASK,
    complete_state::QUEUE_1_MASK,
    complete_state::QUEUE_2_MASK,
    complete_state::QUEUE_3_MASK,
];
const COMPLETE_CLEAR_MASKS: [u32; 4] = [
    complete_clear::QUEUE_0_MASK,
    complete_clear::QUEUE_1_MASK,
    complete_clear::QUEUE_2_MASK,
    complete_clear::QUEUE_3_MASK,
];
const TIMEOUT_STATE_MASKS: [u32; 4] = [
    queue_state::TIMEOUT_QUEUE_0_MASK,
    queue_state::TIMEOUT_QUEUE_1_MASK,
    queue_state::TIMEOUT_QUEUE_2_MASK,
    queue_state::TIMEOUT_QUEUE_3_MASK,
];
const TIMEOUT_CLEAR_MASKS: [u32; 4] = [
    queue_state_clear::TIMEOUT_QUEUE_0_MASK,
    queue_state_clear::TIMEOUT_QUEUE_1_MASK,
    queue_state_clear::TIMEOUT_QUEUE_2_MASK,
    queue_state_clear::TIMEOUT_QUEUE_3_MASK,
];

const QUEUES: [MacTxQueueIndex; 4] = [
    MacTxQueueIndex::Zero,
    MacTxQueueIndex::One,
    MacTxQueueIndex::Two,
    MacTxQueueIndex::Three,
];

/// Each queue with its bit of `masks`.
fn each_queue(masks: [u32; 4]) -> impl Iterator<Item = (MacTxQueueIndex, u32)> {
    QUEUES.into_iter().zip(masks)
}

/// The control word's bank of `queue`.
fn bank(queue: MacTxQueueIndex) -> Index<4> {
    super::queue::bank(queue)
}

/// The queue whose control word lies at byte `at`, if one does.
fn control_queue(at: u32) -> Option<MacTxQueueIndex> {
    QUEUES
        .into_iter()
        .find(|queue| control_word(*queue) == usize::try_from(at / 4).unwrap_or(usize::MAX))
}

/// The queue whose primary result word lies at byte `at`, if one does.
fn result_queue(at: u32) -> Option<MacTxQueueIndex> {
    QUEUES.into_iter().find(|queue| {
        (primary::OFFSET + primary::STRIDE * bank(*queue).get()) / 4
            == usize::try_from(at / 4).unwrap_or(usize::MAX)
    })
}

/// ENABLE and VALID of `queue`'s control word `word`, read through the
/// PAC's part over a copy of the block.
fn control_fields(queue: MacTxQueueIndex, word: u32) -> Option<(bool, bool)> {
    let mut words = vec![0; WIFI_MAC_WORDS];
    *words.get_mut(control_word(queue))? = word;
    let control = TxQueueControl::host(&mut words).ok()?;
    let read = control.read_control_n(bank(queue));
    Some((read.enable(), read.valid()))
}

/// `queue`'s control word `word` with ENABLE and VALID as given.
fn with_control(queue: MacTxQueueIndex, word: u32, enable: bool, valid: bool) -> Option<u32> {
    let mut words = vec![0; WIFI_MAC_WORDS];
    *words.get_mut(control_word(queue))? = word;
    TxQueueControl::host(&mut words).ok()?.modify_control_n(
        bank(queue),
        |w: &mut control_n::W<DmaWindow>| {
            w.assign_enable(enable).assign_valid(valid);
        },
    );
    words.get(control_word(queue)).copied()
}

/// The word index of `queue`'s control word in the block.
fn control_word(queue: MacTxQueueIndex) -> usize {
    (control_n::OFFSET + control_n::STRIDE * bank(queue).get()) / 4
}
