//! The MAC RX descriptor walker's register operations.
//!
//! `RX_DESCRIPTOR_BASE` is set only from a typed descriptor reference,
//! `RX_DESCRIPTOR_HIGH_WINDOW` only to its placement's prefix, and the
//! append/reload request is the generated doorbell with its pending read.

use core::ops::Range;

use oer_portable_machine_mmio::{Fence, Placement, Reaches};
use oer_portable_memory_dma::{DmaRef, DmaWindow};
use oer_portable_values_bounded::bits::U32;

use super::walker::ReceiveWalker;
use crate::Prepared;
use crate::registers::layouts::WifiRxDmaDescriptor;
use crate::registers::{rx_control::WalkerEnable, rx_descriptor_base};

/// Field-level observation of `RX_NEXT_DESCRIPTOR`.
///
/// Keeping the address and unknown hardware state separate preserves the
/// vendor's complete-word zero predicate without publishing a register image.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MacRxNextDescriptorObservation {
    address_low: u32,
    upper_opaque: u16,
}

impl MacRxNextDescriptorObservation {
    pub const fn address_low(self) -> u32 {
        self.address_low
    }

    pub const fn is_zero(self) -> bool {
        self.address_low == 0 && self.upper_opaque == 0
    }

    pub const fn has_unknown_upper_state(self) -> bool {
        self.upper_opaque != 0
    }
}

/// The memory the MAC is held to, by the offsets of its first octet and its last: the image's whole
/// DMA memory, as its link gives it.
///
/// **A departure from the vendor**, whose two words are the whole of the chip's internal SRAM, from
/// its fifth octet. The owner's word, 2026-12-26; the pair `mac-start` names it. The walker takes a
/// descriptor or a buffer that starts within. Outside it stands and tells nothing, and a transmit
/// buffer above the upper one is not sent, without a word of it; a chain whose
/// descriptors lay below the lower one, the ring with them, ended in a completion that it may not
/// have. What of the transmission the lower one holds, a descriptor or a buffer, was not told apart.
///
/// **What they do not hold: a buffer's end.** The walker is asked a buffer's start alone, so into the
/// last buffer it may write past the upper limit: that a descriptor's length is its buffer's stays
/// the ring's to keep.
///
/// They are round every address that the MAC is given, and not round the ring's alone: each is a
/// `DmaRef` or a `DmaWindowAddress`, which a value placed in that memory alone gives. The block's
/// reset gives the two words the whole SRAM back.
/// SOURCE(esp32s31): `HW_WIFIMAC_RX_LIMITS_HOLD_THE_WALKER_20261225`,
/// `HW_WIFIMAC_LIMITS_HOLD_THE_TRANSMISSION_20261226`,
/// `HW_WIFIMAC_LIMITS_ROUND_THE_DMA_MEMORY_20261226`,
/// `HW_WIFIMAC_LIMITS_BEHIND_A_RESET_20261225`.
///
/// The vendor's upper one was `0xfffff`, half a megabyte past the memory, until its
/// "workaround to fix cpu lockup caused by rx reload null". Our ring does bring
/// the walker to a null: a tail's link is zero, and `NEXT` reads zero once the
/// tail is written (`HW_RX_BASE_TAKEN_AT_NEXT_ZERO_20261127`); a doorbell
/// follows the link that ends it. A null lies under the lower limit: the script keeps every DMA
/// output off its region's first address. No run of ours has shown the lockup. How a
/// null comes to an address above the memory is not known.
/// SOURCE(esp32s31): `BLOB_LIBPP_RX_DESCRIPTOR_LIMITS_20261125`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Limits {
    first: U32<20>,
    last: U32<20>,
}

impl Limits {
    /// Round `memory`, a range of addresses within one memory of the MAC's, whose high bits the
    /// window's register holds.
    pub const fn round(memory: Range<usize>) -> Self {
        Self {
            first: offset(memory.start),
            last: offset(memory.end.wrapping_sub(1)),
        }
    }
}

/// The low twenty bits of an address, which the two words hold.
const fn offset(address: usize) -> U32<20> {
    let [first, second, third, ..] = address.to_le_bytes();
    U32::field::<0>(u32::from_le_bytes([first, second, third, 0]))
}

impl<P: Placement> ReceiveWalker<P> {
    /// Order descriptor memory and MMIO at a hardware ownership boundary.
    pub(super) fn order_device_accesses(&mut self) {
        self.0.order(Fence::All);
    }

    /// Initialize the RX walker configuration without publishing a descriptor.
    ///
    /// SOURCE(esp32s31): first four RMWs of complete pinned
    /// `libpp.a[hal_mac.o]::mac_rxbuf_init`. Its final descriptor-base store
    /// is deliberately excluded because the RX ring owner publishes it later.
    /// The first two words' values are ours ([`Limits`]).
    pub(super) fn initialize_mac_rx_buffer_prefix<M: DmaWindow>(&mut self)
    where
        P: Reaches<M>,
    {
        let limits = self.1;
        self.0.modify_rx_descriptor_upper_limit(|w| {
            w.set_offset(limits.last);
        });
        self.0.modify_rx_descriptor_lower_limit(|w| {
            w.set_offset(limits.first);
        });
        // The window the descriptors lie in: the DMA window the link places
        // them in, the field's placement prefix.
        self.0.modify_rx_descriptor_high_window::<M>(|w| {
            w.set_address_high_prefix();
        });
        self.0.modify_word_007c_opaque(|w| {
            w.set_rx_control_buffer_offset(0);
        });
    }

    pub(super) fn mac_rx_last_descriptor_low(&self) -> u32 {
        self.0.read_rx_last_descriptor().address_low().get()
    }

    pub(super) fn mac_rx_next_descriptor(&self) -> MacRxNextDescriptorObservation {
        let observation = self.0.read_rx_next_descriptor();
        MacRxNextDescriptorObservation {
            address_low: observation.address_low().get(),
            upper_opaque: (observation.bits_20_31_opaque()).to_u16(),
        }
    }

    /// Whether the append/reload doorbell is still pending: the hardware
    /// clears it when it accepts the request.
    pub(super) fn mac_rx_reload_pending(&self) -> bool {
        self.0.rx_control_append_descriptor_reload_pending()
    }

    /// Publish a descriptor head: a placed descriptor, so inside the DMA
    /// window by the link's proof.
    ///
    /// The whole word is stored and none of it read, as the vendor's `mac_rxbuf_init` and
    /// `hal_mac_rx_set_base` store it.
    pub(super) fn write_mac_rx_descriptor_base<M: DmaWindow>(
        &mut self,
        head: DmaRef<WifiRxDmaDescriptor<M>>,
    ) where
        P: Reaches<M>,
    {
        self.0
            .store_rx_descriptor_base(rx_descriptor_base::Whole { address: head });
    }

    /// Start the walker.
    pub(super) fn publish_mac_rx_walker_enable(&mut self) {
        self.set_walker(WalkerEnable::Enabled);
    }

    /// Ask the live walker to follow newly published descriptor links: ring
    /// the append/reload doorbell. Its completion is
    /// [`Self::mac_rx_reload_pending`] reading false.
    pub(super) fn request_mac_rx_descriptor_reload(&mut self) {
        self.0.trigger_rx_control_append_descriptor_reload();
    }

    /// Enable the hardware-beacon selection for RX-buffer reload, the edge
    /// complete `hal_init` takes on the walker's control word.
    ///
    /// SOURCE(esp32s31): complete pinned `libpp.a[hal_mac.o]::hal_init`, offsets
    /// `0xcc..0x12a`.
    pub fn enable_hw_beacon_reload(&mut self, _mac: &mut Prepared<P>) {
        self.0.modify_rx_control(|w| {
            w.set_rxbuf_reload_use_hw_beacon_enable();
        });
    }

    /// Clear the walker's enable again, without ordering it, over a MAC that is being prepared: the
    /// last direct edge of
    /// `mac_txrx_init`.
    ///
    /// SOURCE(esp32s31): complete pinned `libpp.a[hal_mac.o]::mac_txrx_init`, offsets
    /// `0xee..0x16e`.
    pub fn clear_enable(&mut self, _mac: &mut Prepared<P>) {
        self.clear_mac_rx_walker_enable();
    }

    /// Clear the walker's enable.
    pub(super) fn clear_mac_rx_walker_enable(&mut self) {
        self.set_walker(WalkerEnable::Disabled);
    }

    fn set_walker(&mut self, walker: WalkerEnable) {
        self.0.modify_rx_control(|w| {
            w.set_walker_enable(walker);
        });
    }
}

#[cfg(test)]
mod tests;
