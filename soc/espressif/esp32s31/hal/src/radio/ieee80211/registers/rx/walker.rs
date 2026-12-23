//! The receive walker's registers as the ring's parts hold them, and its
//! operations, which this crate alone reaches.

use crate::layouts::{DmaRef, WifiRxDmaDescriptor};
use crate::radio::ieee80211::registers::{MacPlacement, WifiRxDmaRegisters};

/// The doorbell's state: still pending, or accepted by the walker.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Reload {
    Pending,
    Accepted,
}

/// The receive walker's registers as a ring's parts hold them: a value that
/// gives nothing. What the ring reads of and writes to them is this crate's.
///
/// ```compile_fail,E0599
/// use oer_soc_espressif_esp32s31_hal::radio::ieee80211::registers::Walker;
/// fn started<W: Walker>(walker: &mut W) {
///     walker.enable();
/// }
/// ```
///
/// ```compile_fail,E0624
/// use oer_soc_espressif_esp32s31_hal::radio::ieee80211::registers::WifiRxDmaRegisters;
/// fn started(walker: &mut WifiRxDmaRegisters) {
///     walker.publish_mac_rx_walker_enable();
/// }
/// ```
///
/// Sealed: [`WifiRxDmaRegisters`] is its implementation, and the
/// ring's host tests model the walker behind it. A caller brings none of its own:
///
/// ```compile_fail,E0277
/// use oer_soc_espressif_esp32s31_hal::radio::ieee80211::registers::Walker;
/// use oer_soc_espressif_esp32s31_hal::radio::ieee80211::registers::Chip;
/// struct Mine;
/// impl Walker for Mine {
///     type Placement = Chip;
/// }
/// ```
pub trait Walker: held::Held {
    /// The placement of the walker's instance: a ring is published over the
    /// open MAC of the same one, and released over the same at its reset.
    type Placement: MacPlacement;
}

pub(in crate::radio::ieee80211) mod held {
    use super::{DmaRef, Reload, WifiRxDmaDescriptor};

    /// What this crate alone makes, so that the bound of a held walker opens
    /// none of its operations elsewhere.
    pub struct Key {
        pub(in crate::radio::ieee80211) _private: (),
    }

    /// A walker held by a ring or its parts.
    pub trait Held {
        /// Its operations.
        type Operations: Operations;
        /// Its operations, for the one who has the key.
        fn operations(&mut self, key: Key) -> &mut Self::Operations;
    }

    /// The walker's operations.
    pub trait Operations {
        /// `RX_LAST_DESCRIPTOR` then `RX_NEXT_DESCRIPTOR`, each read after the
        /// one before, then a device fence: their low address bits.
        fn cursor(&mut self) -> (u32, u32);
        /// The walker's buffer configuration, before the first BASE.
        fn initialize_prefix(&mut self);
        /// Select the descriptors' address window.
        fn configure_window(&mut self);
        /// Publish `RX_DESCRIPTOR_BASE`.
        fn write_base(&mut self, head: DmaRef<WifiRxDmaDescriptor>);
        /// Start the walker.
        fn enable(&mut self);
        /// Clear the walker's enable: its edge.
        fn disable(&mut self);
        /// Ring the append/reload doorbell.
        fn ring(&mut self);
        /// Whether the walker accepted the doorbell.
        fn reload(&mut self) -> Reload;
        /// Order descriptor memory and MMIO.
        fn fence(&mut self);
    }
}

use held::{Held, Key, Operations};

/// The operations of `walker`.
pub(in crate::radio::ieee80211) fn of<W: Walker>(walker: &mut W) -> &mut W::Operations {
    walker.operations(Key { _private: () })
}

impl<M: MacPlacement> Walker for WifiRxDmaRegisters<M> {
    type Placement = M;
}

impl<M: MacPlacement> Held for WifiRxDmaRegisters<M> {
    type Operations = Self;
    fn operations(&mut self, Key { _private: () }: Key) -> &mut Self {
        self
    }
}

impl<M: MacPlacement> Operations for WifiRxDmaRegisters<M> {
    fn cursor(&mut self) -> (u32, u32) {
        let last = self.mac_rx_last_descriptor_low();
        self.order_device_accesses();
        let next = self.mac_rx_next_descriptor().address_low();
        self.order_device_accesses();
        (last, next)
    }

    fn initialize_prefix(&mut self) {
        self.initialize_mac_rx_buffer_prefix();
    }

    fn configure_window(&mut self) {
        self.configure_mac_rx_descriptor_window();
    }

    fn write_base(&mut self, head: DmaRef<WifiRxDmaDescriptor>) {
        self.write_mac_rx_descriptor_base(head);
    }

    fn enable(&mut self) {
        self.publish_mac_rx_walker_enable();
    }

    fn disable(&mut self) {
        self.clear_mac_rx_walker_enable();
    }

    fn ring(&mut self) {
        self.request_mac_rx_descriptor_reload();
    }

    fn reload(&mut self) -> Reload {
        if self.mac_rx_reload_pending() {
            Reload::Pending
        } else {
            Reload::Accepted
        }
    }

    fn fence(&mut self) {
        self.order_device_accesses();
    }
}
