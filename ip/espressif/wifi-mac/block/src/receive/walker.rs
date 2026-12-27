//! The receive walker's registers as the ring's parts hold them, and its
//! operations, which the ring alone reaches.

use oer_portable_machine_mmio::{Placement, Reaches};
use oer_portable_memory_dma::{DmaRef, DmaWindow};

use super::words::{AddressLow, Limits};
use crate::registers::{RxDma, layouts::WifiRxDmaDescriptor};

/// The walker's two cursor registers, read one after the other: the low bits of an address each,
/// zero none.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CursorWords {
    /// `RX_LAST_DESCRIPTOR`: the last descriptor it completed.
    pub(super) last: AddressLow,
    /// `RX_NEXT_DESCRIPTOR`: where it goes on.
    pub(super) next: AddressLow,
}

/// The doorbell's state: still pending, or accepted by the walker.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Reload {
    Pending,
    Accepted,
}

/// The receive walker's registers: `RX_CONTROL`, `RX_DESCRIPTOR_BASE`, `RX_NEXT_DESCRIPTOR`,
/// `RX_LAST_DESCRIPTOR`, the high address window and the buffer geometry words. No other register
/// owner reaches them: a ring's parts hold this one, and a preparation borrows it.
///
/// It gives none of what moves the walker, which is the ring's alone:
///
/// ```compile_fail,E0624
/// use oer_ip_espressif_wifi_mac_block::receive::ReceiveWalker;
/// use oer_portable_machine_mmio::Placement;
/// fn started<P: Placement>(walker: &mut ReceiveWalker<P>) {
///     walker.publish_mac_rx_walker_enable();
/// }
/// ```
///
/// What a preparation writes in its control word is written over a MAC of the same placement whose
/// core was not opened, so over no published ring:
///
/// ```compile_fail,E0308
/// use oer_ip_espressif_wifi_mac_block::{Open, receive::ReceiveWalker};
/// use oer_portable_machine_mmio::Placement;
/// fn cleared<P: Placement>(walker: &mut ReceiveWalker<P>, mac: &mut Open<P>) {
///     walker.clear_enable(mac);
/// }
/// ```
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct ReceiveWalker<P: Placement>(pub(super) RxDma<P>, pub(super) Limits);

#[cfg(any(test, feature = "test-support"))]
impl<'a, H: oer_portable_machine_mmio::hook::Hook>
    ReceiveWalker<oer_portable_machine_mmio::hook::Hooked<'a, H>>
{
    /// The walker's registers over `memory` of a test's hook, the MAC to be held to `limits`.
    ///
    /// # Errors
    ///
    /// A memory shorter than the block.
    pub fn hooked(
        hook: &'a H,
        memory: H::Memory,
        limits: Limits,
    ) -> Result<Self, oer_portable_machine_mmio::HostTooSmall> {
        let registers = oer_portable_machine_mmio::Block::hooked(hook, memory)?;
        Ok(Self::new(RxDma::new(registers), limits))
    }
}

impl<P: Placement> ReceiveWalker<P> {
    /// Take the walker's registers, the MAC to be held to `limits` at each publication of a ring.
    /// This performs no access.
    pub const fn new(registers: RxDma<P>, limits: Limits) -> Self {
        Self(registers, limits)
    }

    /// Its registers, for a run over a journal that makes their accesses one by one.
    #[cfg(any(test, feature = "test-support"))]
    pub fn into_modelled(self) -> RxDma<P> {
        self.0
    }

    /// The walker's edge: its enable cleared, then ordered.
    pub(crate) fn edge(&mut self) {
        self.clear_mac_rx_walker_enable();
        self.order_device_accesses();
    }
}

/// The receive walker's registers as a ring's parts hold them: a value that
/// gives nothing. What the ring reads of and writes to them is the ring's.
///
/// ```compile_fail,E0599
/// use oer_ip_espressif_wifi_mac_block::receive::Walker;
/// use oer_portable_memory_dma::DmaWindow;
/// fn started<M: DmaWindow, W: Walker<M>>(walker: &mut W) {
///     walker.enable();
/// }
/// ```
///
/// Sealed: [`ReceiveWalker`] is its implementation, and the
/// ring's host tests model the walker behind it. A caller brings none of its own:
///
/// ```compile_fail,E0277
/// use oer_ip_espressif_wifi_mac_block::receive::Walker;
/// use oer_portable_machine_mmio::Placement;
/// use oer_portable_memory_dma::DmaWindow;
/// struct Mine<P>(P);
/// impl<M: DmaWindow, P: Placement> Walker<M> for Mine<P> {
///     type Placement = P;
/// }
/// ```
pub trait Walker<M: DmaWindow>: held::Held<M> {
    /// The placement of the walker's instance: a ring is published over the
    /// open MAC of the same one, and released over the same at its reset.
    type Placement: Placement;
}

pub(super) mod held {
    use super::{CursorWords, DmaRef, DmaWindow, Reload, WifiRxDmaDescriptor};

    /// What the ring's module alone makes, so that the bound of a held walker opens
    /// none of its operations elsewhere.
    pub struct Key {
        pub(in crate::receive) _private: (),
    }

    /// A walker held by a ring or its parts, whose descriptors lie in the memory `M`.
    pub trait Held<M: DmaWindow> {
        /// Its operations.
        type Operations: Operations<M>;
        /// Its operations, for the one who has the key.
        fn operations(&mut self, key: Key) -> &mut Self::Operations;
    }

    /// The walker's operations.
    pub trait Operations<M: DmaWindow> {
        /// `RX_LAST_DESCRIPTOR` then `RX_NEXT_DESCRIPTOR`, each read after the
        /// one before, then a device fence.
        fn cursor(&mut self) -> CursorWords;
        /// The walker's buffer configuration, the descriptors' address window and the MAC's limits
        /// among it, before the first BASE.
        fn initialize_prefix(&mut self);
        /// Publish `RX_DESCRIPTOR_BASE`.
        fn write_base(&mut self, head: DmaRef<WifiRxDmaDescriptor<M>>);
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
pub(super) fn of<M: DmaWindow, W: Walker<M>>(walker: &mut W) -> &mut W::Operations {
    walker.operations(Key { _private: () })
}

impl<M: DmaWindow, P: Reaches<M>> Walker<M> for ReceiveWalker<P> {
    type Placement = P;
}

impl<M: DmaWindow, P: Reaches<M>> Held<M> for ReceiveWalker<P> {
    type Operations = Self;
    fn operations(&mut self, Key { _private: () }: Key) -> &mut Self {
        self
    }
}

impl<M: DmaWindow, P: Reaches<M>> Operations<M> for ReceiveWalker<P> {
    fn cursor(&mut self) -> CursorWords {
        let last = self.mac_rx_last_descriptor_low();
        self.order_device_accesses();
        let next = self.mac_rx_next_descriptor_low();
        self.order_device_accesses();
        CursorWords { last, next }
    }

    fn initialize_prefix(&mut self) {
        self.initialize_mac_rx_buffer_prefix::<M>();
    }

    fn write_base(&mut self, head: DmaRef<WifiRxDmaDescriptor<M>>) {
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

#[cfg(test)]
mod tests;
