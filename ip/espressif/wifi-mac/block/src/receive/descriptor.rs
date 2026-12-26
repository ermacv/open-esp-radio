//! A receive descriptor's words, by the operations of its ring: the generated layout
//! (`../../../facts/layouts/`) and the words the ring publishes in it.

use oer_portable_memory_dma::{DmaRef, DmaWindow, DmaWindowAddress};
use oer_portable_values_bounded::{Index, bits::U16};

use crate::registers::layouts::{
    WifiRxDmaDescriptor, WifiRxDmaDescriptorBuffer, WifiRxDmaDescriptorControl,
    WifiRxDmaDescriptorNext,
};
use crate::registers::rx_last_descriptor;

/// The ring index of the descriptor whose low address bits a walker cursor
/// register (`RX_LAST_DESCRIPTOR`, `RX_NEXT_DESCRIPTOR`) read as `low`, in the
/// ring of `N` descriptors at DMA address `ring_base`; `None` between
/// descriptors or outside the ring.
#[inline]
pub(super) fn cursor_ring_index<M: DmaWindow, const N: usize>(
    low: u32,
    ring_base: u32,
) -> Option<Index<N>> {
    const BITS: u32 = rx_last_descriptor::ADDRESS_LOW_MAX;
    let offset = low.wrapping_sub(ring_base & BITS) & BITS;
    let offset = usize::try_from(offset).ok()?;
    if !offset.is_multiple_of(WifiRxDmaDescriptor::<M>::SIZE) {
        return None;
    }
    Index::new(offset.checked_div(WifiRxDmaDescriptor::<M>::SIZE)?).ok()
}

/// One receive descriptor in the ring's table: the exact three-word layout
/// the Wi-Fi MAC's RX walker follows, by the operations of its ring.
///
/// Its words are the generated layout's volatile cells, which can change
/// outside Rust through DMA without leaking raw pointers into the MAC
/// backend. Zero bytes are the empty, software-owned descriptor.
pub(super) struct RxDescriptor<'d, M: DmaWindow>(&'d WifiRxDmaDescriptor<M>);

impl<M: DmaWindow> Clone for RxDescriptor<'_, M> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<M: DmaWindow> Copy for RxDescriptor<'_, M> {}

impl<'d, M: DmaWindow> RxDescriptor<'d, M> {
    /// The descriptor `layout` holds.
    pub(super) const fn of(layout: &'d WifiRxDmaDescriptor<M>) -> Self {
        Self(layout)
    }

    /// The control word (word 0).
    #[inline]
    pub(super) fn word0(self) -> WifiRxDmaDescriptorControl {
        self.0.control().read()
    }

    /// Writes address/link first and publishes the ownership word last.
    #[inline]
    pub(super) fn publish_owned(
        self,
        word0: WifiRxDmaDescriptorControl,
        buffer: DmaWindowAddress<M>,
        next: Option<DmaRef<WifiRxDmaDescriptor<M>>>,
    ) {
        self.0
            .buffer()
            .write(WifiRxDmaDescriptorBuffer::ZERO.with_address(buffer));
        self.publish_next(next);
        self.0.control().write(word0);
    }

    /// Model one hardware ownership-word update.
    ///
    /// Production target code cannot call this safe method: live descriptor
    /// mutation belongs exclusively to the ring owner and the DMA actor. It
    /// exists only for native models and the explicit raw-DMA validation
    /// feature used by compiled vendor probes.
    #[cfg(test)]
    #[inline]
    pub(super) fn write_word0(self, word0: WifiRxDmaDescriptorControl) {
        self.0.control().write(word0);
    }

    /// Links a prepared chain after the current hardware-visible tail.
    ///
    /// SOURCE(esp32s31): ROM_REV0_WDEV_APPEND_RX_BLOCKS: the complete ROM body at
    /// `0x2f838a7e` stores the new head through the old tail's `next` word
    /// before calling `rom[]::hal_mac_rx_set_dscr_reload`; the production RX-ring
    /// owner retains the same ownership order.
    ///
    /// This crate-private edge is called only by the live RX-ring owner after
    /// it has validated the accepted tail and prepared an unreachable append
    /// chain. Publication is completed by the MAC append-reload doorbell.
    #[inline]
    pub(super) fn publish_next(self, next: Option<DmaRef<WifiRxDmaDescriptor<M>>>) {
        self.0
            .next()
            .write(WifiRxDmaDescriptorNext::ZERO.with_address(next));
    }

    /// Rewrites only the ownership word, keeping the buffer and the link.
    ///
    /// The receive ring's re-arm atom uses it to re-arm a unit's own
    /// descriptors with the buffers they hold, once the frame is copied out
    /// or discarded; the order then links them behind the tail.
    #[inline]
    pub(super) fn publish_word0(self, word0: WifiRxDmaDescriptorControl) {
        self.0.control().write(word0);
    }
}

/// A number of a descriptor's SIZE or LENGTH field: the receive and the
/// transmit descriptor's fields are of one width.
type DescriptorBytes = U16<{ WifiRxDmaDescriptorControl::SIZE_WIDTH }>;

/// The numbers either field holds.
const NUMBERS: usize = 1 << WifiRxDmaDescriptorControl::SIZE_WIDTH;

/// A number of bytes both fields hold, or `None`: made where it comes in.
const fn field(bytes: usize) -> Option<DescriptorBytes> {
    let Ok(bytes) = Index::<NUMBERS>::new(bytes) else {
        return None;
    };
    match DescriptorBytes::new(bytes.to_u16()) {
        Ok(field) => Some(field),
        Err(_) => None,
    }
}

/// A capacity both size fields hold, or `None`.
const fn capacity_field(capacity: usize) -> Option<DescriptorBytes> {
    if capacity == 0 { None } else { field(capacity) }
}

/// Fresh/recycled RX word: `OWNER` set, `RX_DONE` and `SOSF`
/// clear, length equals capacity.
///
/// S31 keeps `OWNER` set when it completes RX and sets `RX_DONE` as the
/// completion marker (SOURCE\[HIL_W1_OWNER_BIT_2026_10_18]). Software
/// ownership must therefore be tested with `rx_done`, not by waiting for
/// the owner bit to clear.
pub(super) const fn rx_armed_word(capacity: usize) -> Option<WifiRxDmaDescriptorControl> {
    let Some(capacity) = capacity_field(capacity) else {
        return None;
    };
    let word0 = WifiRxDmaDescriptorControl::ZERO.with_size(capacity);
    Some(word0.with_length(capacity).with_owner())
}

/// The word the hardware leaves on a descriptor it filled with `length`
/// bytes: the armed `word0` with that length, `OWNER` still set and
/// `RX_DONE` on the unit's terminal descriptor
/// (SOURCE\[HIL_W1_OWNER_BIT_2026_10_18]). A model of the hardware, for
/// native models, tests and probe images.
#[cfg(test)]
pub(super) const fn rx_completed_word(
    word0: WifiRxDmaDescriptorControl,
    length: usize,
    terminal: bool,
) -> Option<WifiRxDmaDescriptorControl> {
    let Some(length) = field(length) else {
        return None;
    };
    let word0 = word0.with_length(length).with_owner();
    Some(word0.with_rx_done_assigned(terminal))
}

/// The word the hardware leaves on an armed descriptor of `capacity` bytes
/// it filled with `length` bytes, terminal or not. A model of the hardware,
/// for native models and tests.
#[cfg(test)]
pub(super) const fn rx_landed_word(
    capacity: usize,
    length: usize,
    terminal: bool,
) -> WifiRxDmaDescriptorControl {
    match rx_armed_word(capacity) {
        Some(armed) => match rx_completed_word(armed, length, terminal) {
            Some(word0) => word0,
            None => panic!("a modelled length fits the length field"),
        },
        None => panic!("a modelled capacity fits the size field"),
    }
}

#[cfg(test)]
mod publish_tests;
#[cfg(test)]
mod tests;
