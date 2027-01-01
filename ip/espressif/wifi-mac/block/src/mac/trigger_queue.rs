//! A transmit queue whose frames may go as the answer to a Trigger: the table
//! of its MPDUs' lengths, its control word and its buffer status.

use oer_portable_machine_mmio::Placement;
use oer_portable_values_bounded::{Index, bits::U32};

use super::{Mac, MacHeTid, values::MacTxQueueIndex};
use crate::registers::{he_scratch, queue_control, software_bsr, timer};

/// One MPDU length of a Trigger-based queue: non-zero, within the
/// fourteen-bit length of its link entry.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MacHeMpduLength(U32<{ he_scratch::MPDU_LENGTH_WIDTH }>);

impl MacHeMpduLength {
    /// The length, or none for zero.
    pub const fn new(octets: U32<{ he_scratch::MPDU_LENGTH_WIDTH }>) -> Option<Self> {
        if octets.get() == 0 {
            None
        } else {
            Some(Self(octets))
        }
    }
}

oer_portable_values_bounded::members! {
    /// A queue whose chain may answer a Trigger: one of the four that have a timer of MU EDCA and a
    /// part of the table. A chain of the beacon's queue is no answer.
    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    #[repr(u8)]
    pub enum MacHeTbQueue {
        Zero,
        One,
        Two,
        Three,
    }
}

impl MacHeTbQueue {
    pub const ALL: [Self; 4] = [Self::Zero, Self::One, Self::Two, Self::Three];

    /// The same as any transmit queue.
    pub const fn queue(self) -> MacTxQueueIndex {
        match self {
            Self::Zero => MacTxQueueIndex::Zero,
            Self::One => MacTxQueueIndex::One,
            Self::Two => MacTxQueueIndex::Two,
            Self::Three => MacTxQueueIndex::Three,
        }
    }

    /// The queue by its own number, as its timer and its buffer status lie.
    const fn number(self) -> Index<{ timer::COUNT }> {
        match self {
            Self::Zero => Index::constant::<0>(),
            Self::One => Index::constant::<1>(),
            Self::Two => Index::constant::<2>(),
            Self::Three => Index::constant::<3>(),
        }
    }
}

/// How many traffic identifiers an answer to a Trigger may hold, which says
/// which of them and how the table of lengths is divided.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum MacHeTbTidLimit {
    /// TID 0.
    One,
    /// TIDs 0 and 7.
    Two,
    /// TIDs 0, 5 and 7.
    #[default]
    Three,
    /// TIDs 0, 1, 5 and 7.
    Four,
}

impl MacHeTbTidLimit {
    /// SOURCE(esp32s31): complete
    /// `libpp[if_hecfg.o]::wifi_he_get_hetb_tid_bitmap` and its four octets,
    /// `0x01`, `0x81`, `0xa1` and `0xa3`.
    const fn holds(self, tid: MacHeTid) -> bool {
        match self {
            Self::One => matches!(tid.get(), 0),
            Self::Two => matches!(tid.get(), 0 | 7),
            Self::Three => matches!(tid.get(), 0 | 5 | 7),
            Self::Four => matches!(tid.get(), 0 | 1 | 5 | 7),
        }
    }
}

/// An entry of the table of MPDU lengths.
type Link = Index<{ he_scratch::COUNT }>;

/// What an entry links to: the next one, or the end.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum NextLink {
    Link(Link),
    End,
}

/// The first entry of `queue`'s part of the table and its entries: the parts
/// of one limit do not meet, and one aggregate of a queue is in the hardware at
/// a time, so the part's beginning is free where the vendor asks a bitmap for a
/// free entry. Parts of two limits do meet, so every queue that is prepared at
/// once has the same limit.
///
/// SOURCE(esp32s31): complete
/// `libpp[hal_he_common.o]::hal_he_get_mplen_addr_start`,
/// `libpp[hal_he_common.o]::hal_he_get_mplen_addr_end` and their tables: one
/// division for a single TID, another for every other limit.
const fn links_of(limit: MacHeTbTidLimit, queue: MacHeTbQueue) -> (Link, usize) {
    match limit {
        MacHeTbTidLimit::One => match queue {
            MacHeTbQueue::Zero => (Index::constant::<64>(), 18),
            MacHeTbQueue::One => (Index::constant::<82>(), 18),
            MacHeTbQueue::Two => (Index::constant::<0>(), 64),
            MacHeTbQueue::Three => (Index::constant::<100>(), 18),
        },
        MacHeTbTidLimit::Two | MacHeTbTidLimit::Three | MacHeTbTidLimit::Four => match queue {
            MacHeTbQueue::Zero => (Index::constant::<32>(), 32),
            MacHeTbQueue::One => (Index::constant::<64>(), 32),
            MacHeTbQueue::Two => (Index::constant::<0>(), 32),
            MacHeTbQueue::Three => (Index::constant::<96>(), 24),
        },
    }
}

/// Whether a part's entries lie in the table.
const fn lies_in_the_table((first, entries): (Link, usize)) -> bool {
    first.get().saturating_add(entries) <= he_scratch::COUNT
}

/// Every part lies in the table.
const _: () = {
    let mut queues: &[MacHeTbQueue] = &MacHeTbQueue::ALL;
    while let [queue, rest @ ..] = queues {
        if !lies_in_the_table(links_of(MacHeTbTidLimit::One, *queue)) {
            panic!("a queue's part for one traffic identifier passes the table");
        }
        if !lies_in_the_table(links_of(MacHeTbTidLimit::Three, *queue)) {
            panic!("a queue's part for several traffic identifiers passes the table");
        }
        queues = rest;
    }
};

/// Why a chain cannot go as the answer to a Trigger.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MacHeTbProgramError {
    /// The limit leaves the traffic identifier out.
    TidNotEligible,
    /// The queue's part of the table has fewer entries than the chain frames.
    MoreFramesThanLinks,
}

/// A queue's chain as the answer to a Trigger takes it: the lengths of its
/// MPDUs in their order, its traffic identifier and its octets.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MacHeTbProgram<'l> {
    queue: MacHeTbQueue,
    links: Link,
    tid: MacHeTid,
    first: MacHeMpduLength,
    further: &'l [MacHeMpduLength],
    queued: U32<{ software_bsr::VALUE_WIDTH }>,
}

impl<'l> MacHeTbProgram<'l> {
    /// The chain of `queue` whose first MPDU holds `first` octets and the further ones `further` each, their
    /// MSDUs `queued` in all.
    ///
    /// The sum is the caller's. The vendor adds the first frame's length once
    /// for each frame (`libpp[hal_mac_tx.o]::mac_tx_set_tb`, +0x12e), which is
    /// the sum of a chain whose frames are alike.
    pub const fn new(
        limit: MacHeTbTidLimit,
        queue: MacHeTbQueue,
        tid: MacHeTid,
        (first, further): (MacHeMpduLength, &'l [MacHeMpduLength]),
        queued: U32<{ software_bsr::VALUE_WIDTH }>,
    ) -> Result<Self, MacHeTbProgramError> {
        if !limit.holds(tid) {
            return Err(MacHeTbProgramError::TidNotEligible);
        }
        let (links, entries) = links_of(limit, queue);
        if further.len() >= entries {
            return Err(MacHeTbProgramError::MoreFramesThanLinks);
        }
        Ok(Self {
            queue,
            links,
            tid,
            first,
            further,
            queued,
        })
    }

    /// The table's entries in their order, each with what it links to and its
    /// length.
    fn entries(self) -> impl Iterator<Item = (Link, NextLink, MacHeMpduLength)> {
        let links = core::iter::successors(Some(self.links), |link| link.next());
        let nexts = links
            .clone()
            .skip(1)
            .take(self.further.len())
            .map(NextLink::Link)
            .chain(core::iter::once(NextLink::End));
        let lengths = core::iter::once(self.first).chain(self.further.iter().copied());
        links
            .zip(nexts)
            .zip(lengths)
            .map(|((link, next), length)| (link, next, length))
    }
}

impl<P: Placement> Mac<P> {
    /// Let a queue's chain go as the answer to a Trigger.
    ///
    /// The queue is idle, its PPDU programmed and not started: a program begins
    /// with [`Self::clear_he_trigger_based_queue`], and
    /// [`Self::start_chain_mac_tx`] clears the answer's bit too, so the queue
    /// goes by contention from there. A PPDU with software's HE Control is none
    /// that the vendor prepares (`libpp[hal_mac_tx.o]::mac_tx_set_hesig`).
    /// Nothing calls this: no chain of the port goes as an answer, and without
    /// it the MAC answers a Trigger with a QoS Null. An aggregate of such a queue that goes by contention carries the queue's
    /// buffer status, where its frames have the place for an HE Control: `HW_WIFIMAC_BSR_CONTROL_OF_A_PREPARED_QUEUE_20261231`.
    ///
    /// Of a chain so prepared as many whole frames as have room, from the first on, go in the answer to a Basic
    /// Trigger, and the rest by the next one or by contention (`HW_WIFIMAC_A_TRIGGER_ANSWERED_WITH_DATA_20261231`). The
    /// queue ends once: as the last frame went, or as an answer had no acknowledgment
    /// (`HW_WIFIMAC_ENDS_OF_AN_ANSWER_WITH_DATA_20261231`). The octets that wait are told with this chain's among them
    /// (`HW_WIFIMAC_QUEUE_SIZE_IN_AN_ANSWER_WITH_DATA_20261231`). While the timer runs, which this enables and an
    /// acknowledged answer starts, the queue waits by the timer's AIFSN
    /// (`HW_WIFIMAC_MU_EDCA_TIMER_AND_AIFSN_20261231`).
    ///
    /// The queue's word is read once, before all: of it the vendor keeps one
    /// bit. The validity bit is the last edge and its publication. No read
    /// stands between the buffer status and it: the hardware changes that word
    /// itself.
    ///
    /// SOURCE(esp32s31): complete `libpp[hal_mac_tx.o]::mac_tx_set_tb` and
    /// `libpp[hal_mac_tx.o]::mac_tx_set_mplen`, whose bitmap of free entries
    /// is software's alone; the pair `trigger-queue`.
    pub fn prepare_he_trigger_based_queue(&mut self, program: MacHeTbProgram<'_>) {
        let queue = program.queue;
        let element = queue.queue().bank();
        let kept = self
            .words
            .read_queue_control(element)
            .qos_null_to_translated_bss();

        self.words.modify_timer(queue.number(), |w| {
            w.set_enable();
        });

        let mut entries = program.entries();
        if let Some((link, next, length)) = entries.next() {
            self.link_mpdu_length(queue, link, next, length);
        }
        self.words.store_queue_control(
            element,
            queue_control::Whole {
                low_cleared_by_tb_setup: U32::ZERO,
                qos_null_to_translated_bss: U32::<1>::field::<0>(u32::from(kept)),
                trigger_based_enable: U32::constant::<1>(),
                mu_edca_timer_select: queue.number().into(),
                mpdu_length_link_address: program.links.into(),
                tid: program.tid.into(),
                minimum_tx_power: U32::ZERO,
                high_cleared_by_tb_setup: U32::ZERO,
            },
        );
        for (link, next, length) in entries {
            self.link_mpdu_length(queue, link, next, length);
        }

        let words = &mut self.words;
        words.modify_software_bsr(queue.number().widen(), |w| {
            w.set_value(program.queued);
        });
        words.modify_he_buffer_status_control(|w| {
            match queue {
                MacHeTbQueue::Zero => w.set_valid_0(),
                MacHeTbQueue::One => w.set_valid_1(),
                MacHeTbQueue::Two => w.set_valid_2(),
                MacHeTbQueue::Three => w.set_valid_3(),
            };
        });
    }

    /// Write one entry of the table, and for the last one the queue's tail
    /// before it.
    ///
    /// SOURCE(esp32s31): complete `libpp[hal_mac_tx.o]::mac_tx_set_mplen`: the
    /// entry is stored whole and not read.
    fn link_mpdu_length(
        &mut self,
        queue: MacHeTbQueue,
        link: Link,
        next: NextLink,
        length: MacHeMpduLength,
    ) {
        let next = match next {
            NextLink::Link(next) => next.into(),
            NextLink::End => {
                self.words
                    .modify_he_mpdu_length_tail(queue.queue().bank(), |w| {
                        w.set_link_index(link.into());
                    });
                he_scratch::NextLink::End.into()
            }
        };
        self.words.store_he_scratch(
            link,
            he_scratch::Whole {
                mpdu_length: length.0,
                next_link: next,
                bits_21_31_opaque: U32::ZERO,
            },
        );
    }

    /// The queue's chain is no answer to a Trigger: before a program and a start,
    /// and once a prepared queue has returned to software. That a Trigger which
    /// the MAC has begun to answer no longer takes the queue is not shown.
    ///
    /// SOURCE(esp32s31): complete
    /// `libpp[hal_mac_tx.o]::hal_mac_tx_clr_mplen`, size `0x1aa`, whose one
    /// write is this; its reads find the entries that its bitmap frees. It asks
    /// first whether the bit is set (+0x2e) and writes nothing where it is
    /// clear.
    #[optimize(speed)] pub fn clear_he_trigger_based_queue(&mut self, queue: MacTxQueueIndex) {
        self.words.modify_queue_control(queue.bank(), |w| {
            w.clear_trigger_based_enable();
        });
    }
}

#[cfg(test)]
mod tests;
