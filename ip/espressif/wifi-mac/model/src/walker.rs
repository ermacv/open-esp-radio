//! The MAC's receive walker as a device model for the journal of register accesses: it follows the
//! descriptors that the ring published, by the addresses in them, and writes into the buffers that
//! are lent to it.
//!
//! What it does is the records', as the list of [`Model`](crate::Model) does it over a table of its own:
//!
//! - it begins at `RX_DESCRIPTOR_BASE` when it is enabled, and goes on at `LAST`'s link
//!   (`HW_RX_BASE_HEAD_20261122`);
//! - it writes a frame into the armed descriptors ahead of it, as many as the frame takes; without
//!   as many the frame is not stored (`HW_RX_UNFIT_FRAME_LEAVES_LIST_20261129`), nor an addressed one
//!   where the last of them has a zero link (`HW_RX_ADDRESSED_TAIL_REFUSED_20261127`);
//! - standing with `NEXT` zero, it goes on at `LAST`'s link when the doorbell is rung, which it takes
//!   at once;
//! - the MAC's reset leaves its enable set over a cursor of zeros, and it stores nothing until it is
//!   disabled and enabled anew (`HW_WIFIMAC_RESET_SETS_WALKER_ENABLE_20261116`,
//!   `HW_WIFIMAC_RESET_RING_MEMORY_UNTOUCHED_20261223`).
//!
//! A frame is written into the buffer that the descriptor names, by [`Device`]: into one that the ring
//! took back it is refused, and [`MacReceiveWalker::refused`] tells it.
//!
//! What it does not model: a start with a `BASE` of a running walker, the limits' two words, timing.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    vec::Vec,
};

use oer_ip_espressif_wifi_mac_block::receive::{FRAME_AT, RxDescriptors};
use oer_ip_espressif_wifi_mac_block::registers::{
    layouts::{WifiRxDmaDescriptor, WifiRxDmaDescriptorControl},
    rx_control, rx_descriptor_base, rx_last_descriptor, rx_next_descriptor,
};
use oer_portable_machine_model::{Answers, BlockFacts, BlockWords, Read, Region, Write, offset};
use oer_portable_memory_dma::{
    DmaWindow, DmaWindowAddress,
    arena::{Brand, Device, Refused},
};
use oer_portable_values_address_space::Offset;
use oer_portable_values_bounded::bits::U16;

use crate::{Air, Fate};

/// The memory that a walker reaches: one ring's descriptors and the arena of its buffers.
pub trait Reached {
    /// The control word and the link of the descriptor at `at`; none where none lies.
    fn descriptor(&self, at: u32) -> Option<(WifiRxDmaDescriptorControl, u32)>;
    /// The hardware completes the descriptor at `at`, whose buffer has `octets` from its first on:
    /// the buffer is written, then the control word.
    ///
    /// # Errors
    ///
    /// The buffer is not the hardware's; the descriptor is left as it was.
    fn complete(
        &self,
        at: u32,
        octets: &[u8],
        control: WifiRxDmaDescriptorControl,
    ) -> Result<(), Refused>;
}

impl<R: Reached + ?Sized> Reached for Rc<R> {
    fn descriptor(&self, at: u32) -> Option<(WifiRxDmaDescriptorControl, u32)> {
        R::descriptor(self, at)
    }
    fn complete(
        &self,
        at: u32,
        octets: &[u8],
        control: WifiRxDmaDescriptorControl,
    ) -> Result<(), Refused> {
        R::complete(self, at, octets, control)
    }
}

/// The ring of `N` descriptors that lie at `at`, over the arena that `device` reaches.
pub struct RingMemory<B: Brand + 'static, const BYTES: usize, const N: usize> {
    /// The descriptors, beside the ring that holds them.
    pub descriptors: &'static RxDescriptors<B::Window, N>,
    /// The first one's address.
    pub at: u32,
    /// The hardware's way to the buffers.
    pub device: Device<B, BYTES>,
}

impl<B: Brand, const BYTES: usize, const N: usize> RingMemory<B, BYTES, N> {
    fn at(&self, at: u32) -> Option<&WifiRxDmaDescriptor<B::Window>> {
        let inside = usize::try_from(at.checked_sub(self.at)?).ok()?;
        let size = WifiRxDmaDescriptor::<B::Window>::SIZE;
        inside
            .is_multiple_of(size)
            .then(|| self.descriptors.get(inside.checked_div(size)?))?
    }
}

impl<B: Brand, const BYTES: usize, const N: usize> Reached for RingMemory<B, BYTES, N> {
    fn descriptor(&self, at: u32) -> Option<(WifiRxDmaDescriptorControl, u32)> {
        let descriptor = self.at(at)?;
        Some((
            descriptor.control().read(),
            descriptor.next().read().address(),
        ))
    }

    fn complete(
        &self,
        at: u32,
        octets: &[u8],
        control: WifiRxDmaDescriptorControl,
    ) -> Result<(), Refused> {
        let descriptor = self.at(at).ok_or(Refused::Outside)?;
        let buffer = descriptor.buffer().read().address();
        self.device.write(address::<B::Window>(buffer), octets)?;
        descriptor.control().write(control);
        Ok(())
    }
}

const fn address<W: DmaWindow>(at: u32) -> DmaWindowAddress<W> {
    DmaWindowAddress::model(at)
}

/// The walker of the memory `R` over `rest`, the answers of every other word.
pub struct MacReceiveWalker<R, A> {
    /// The block's region in the journal.
    region: Region,
    memory: R,
    /// Whether it was enabled since the last reset: the enable that a reset leaves set starts nothing.
    runs: Cell<bool>,
    /// The descriptor that it completed last, and where it goes on; zero is none.
    last: Cell<u32>,
    next: Cell<u32>,
    /// How often its cursor was read.
    looks: Cell<u32>,
    refused: RefCell<Vec<Refused>>,
    /// The answers of the words that it does not own.
    pub rest: A,
}

impl<R: Reached, A> MacReceiveWalker<R, A> {
    /// A walker at its reset, its block at `region`, over `memory`.
    pub fn new(region: Region, memory: R, rest: A) -> Self {
        Self {
            region,
            memory,
            runs: Cell::new(false),
            last: Cell::new(0),
            next: Cell::new(0),
            looks: Cell::new(0),
            refused: RefCell::default(),
            rest,
        }
    }

    /// How often its cursor was read: at least once a service of the ring.
    pub fn looks(&self) -> u32 {
        self.looks.get()
    }

    /// Why each write into a buffer was refused: the ring lent none, or took it back too early.
    pub fn refused(&self) -> Vec<Refused> {
        self.refused.borrow().clone()
    }

    /// A frame arrives: `unit` is its receive header and the frame, as they lie in memory.
    pub fn air(&self, unit: &[u8], air: Air) -> Fate {
        self.completes(unit, air, unit.len())
    }

    /// A frame arrives that needs no answer, and the walker leaves a `LENGTH` shorter than the header
    /// that it wrote: what it must not do.
    pub fn air_with_a_wrong_length(&self, unit: &[u8]) -> Fate {
        self.completes(unit, Air::Unacknowledged, FRAME_AT.saturating_sub(1))
    }

    fn completes(&self, unit: &[u8], air: Air, length: usize) -> Fate {
        if !self.runs.get() {
            return Fate::Lost;
        }
        let mut run = Vec::new();
        let (mut at, mut left) = (self.next.get(), unit);
        while !left.is_empty() {
            let Some((control, link)) = self.memory.descriptor(at) else {
                return Fate::Lost;
            };
            if !control.owner() || control.rx_done() {
                return Fate::Lost;
            }
            let (octets, rest) = left
                .split_at_checked(usize::from(control.size()))
                .unwrap_or((left, &[]));
            run.push((at, octets, control, link));
            (at, left) = (link, rest);
        }
        let Some((last, link)) = run.last().map(|(at, _, _, link)| (*at, *link)) else {
            return Fate::Lost;
        };
        if link == 0 && air == Air::Addressed {
            return Fate::Lost;
        }
        let whole: usize = run
            .iter()
            .map(|(.., control, _)| usize::from(control.size()))
            .sum();
        for (at, octets, control, _) in run {
            let control = match at == last {
                // What the last buffer has of the frame.
                true => {
                    let before = whole.saturating_sub(usize::from(control.size()));
                    let octets = length.saturating_sub(before);
                    let octets = u16::try_from(octets).unwrap_or(u16::MAX);
                    let length = U16::new(octets).unwrap_or(U16::ZERO);
                    control.with_length(length).with_rx_done()
                }
                // A continuation reads as an armed one.
                false => control,
            };
            if let Err(refused) = self.memory.complete(at, octets, control) {
                self.refused.borrow_mut().push(refused);
                return Fate::Lost;
            }
        }
        self.last.set(last);
        self.next.set(link);
        Fate::Stored
    }

    fn is(&self, region: Region, at: Offset, word: Offset) -> bool {
        region == self.region && at == word
    }
}

const CONTROL: Offset = offset!(rx_control::OFFSET);
const BASE: Offset = offset!(rx_descriptor_base::OFFSET);
const LAST: Offset = offset!(rx_last_descriptor::OFFSET);
const NEXT: Offset = offset!(rx_next_descriptor::OFFSET);

impl<R: Reached, A: Answers> Answers for MacReceiveWalker<R, A> {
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
        if region == self.region {
            self.runs.set(false);
            self.last.set(0);
            self.next.set(0);
        }
        self.rest.reset(region, block);
    }

    fn written(&self, block: &mut BlockWords<'_>, write: &Write) {
        if self.is(write.region, write.offset, CONTROL) {
            let enabled = |word: u32| word & rx_control::WALKER_ENABLE_MASK != 0;
            if !enabled(write.word) {
                self.runs.set(false);
            } else if !enabled(write.before) {
                self.runs.set(true);
                self.next.set(block.word(BASE));
            } else {
                // It goes on as it did.
            }
            // The doorbell is taken at once: the word keeps none.
            block.put(write.offset, rx_control::APPEND_DESCRIPTOR_RELOAD_MASK, 0);
            let rung = write.value & rx_control::APPEND_DESCRIPTOR_RELOAD_MASK != 0;
            if rung
                && self.next.get() == 0
                && let Some((_, link)) = self.memory.descriptor(self.last.get())
            {
                self.next.set(link);
            }
        }
        self.rest.written(block, write);
    }

    fn read(&self, block: &mut BlockWords<'_>, read: &Read) {
        self.rest.read(block, read);
        if self.is(read.region, read.offset, LAST) {
            self.looks.set(self.looks.get().wrapping_add(1));
            block.set(
                read.offset,
                self.last.get() & rx_last_descriptor::ADDRESS_LOW_MASK,
            );
        }
        if self.is(read.region, read.offset, NEXT) {
            block.set(
                read.offset,
                self.next.get() & rx_next_descriptor::ADDRESS_LOW_MASK,
            );
        }
    }
}

#[cfg(test)]
mod tests;
