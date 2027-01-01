//! The receive walker's registers as the ring's parts hold them, and its
//! operations, which the ring alone reaches.

use oer_portable_machine_mmio::{On, Placement, Reaches, Shut};
use oer_portable_memory_dma::{DmaRef, DmaWindow};

use super::words::{AddressLow, Limits};
use crate::registers::{RxDma, clocks, layouts::WifiRxDmaDescriptor};
use crate::{Mac, ShowsItsBus};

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
/// At rest they are shut: a MAC whose clocks are on opens them, for one operation of a preparation
/// ([`Self::opened`]), and by value for a ring that is published over it ([`Walking`]).
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct ReceiveWalker<P: Placement>(Shut<RxDma<P>, clocks::Bus>, Limits);

/// The receive walker's registers with the clock of the MAC's bus on: for one operation of a preparation, or a
/// published ring's from its publication to its release.
///
/// It gives none of what moves the walker, which is the ring's alone:
///
/// ```compile_fail,E0624
/// use oer_ip_espressif_wifi_mac_block::receive::Walking;
/// use oer_portable_machine_mmio::Placement;
/// fn started<P: Placement>(walker: &mut Walking<P>) {
///     walker.publish_mac_rx_walker_enable();
/// }
/// ```
///
/// What a preparation writes in its control word is the preparation's alone, which is one of a MAC whose
/// core was not opened, so over no published ring:
///
/// ```compile_fail,E0624
/// use oer_ip_espressif_wifi_mac_block::receive::Walking;
/// use oer_portable_machine_mmio::Placement;
/// fn cleared<P: Placement>(walker: &mut Walking<P>) {
///     walker.clear_enable();
/// }
/// ```
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct Walking<P: Placement>(pub(super) RxDma<P>, pub(super) Limits);

#[cfg(any(test, feature = "test-support"))]
impl<'a, H: oer_portable_machine_mmio::hook::Hook, I: oer_portable_machine_mmio::Instance>
    ReceiveWalker<oer_portable_machine_mmio::hook::Hooked<'a, H, I>>
{
    /// The walker's registers over a test's hook, the MAC to be held to `limits`.
    pub fn hooked(hook: &'a H, limits: Limits) -> Self {
        let registers = oer_portable_machine_mmio::Block::hooked(hook);
        Self::new(Shut::new(RxDma::new(registers)), limits)
    }
}

impl<P: Placement> ReceiveWalker<P> {
    /// Take the walker's registers, the MAC to be held to `limits` at each publication of a ring.
    /// This performs no access.
    pub const fn new(registers: Shut<RxDma<P>, clocks::Bus>, limits: Limits) -> Self {
        Self(registers, limits)
    }

    /// Its registers, for a run over a journal that makes their accesses one by one.
    #[cfg(any(test, feature = "test-support"))]
    pub fn into_modelled(self) -> RxDma<P>
    where
        P: oer_portable_machine_mmio::StandsByStates<clocks::Bus, ()>,
    {
        self.0.by_states(&())
    }

    /// The registers over a test's memory, whose clocks are on.
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn modelled(&mut self) -> Walking<On<'_, P>>
    where
        P: oer_portable_machine_mmio::StandsOn<clocks::Bus, ()>,
    {
        let Self(registers, limits) = self;
        Walking(registers.opened(&()), *limits)
    }

    /// The registers for as long as the clock of the MAC's bus, which `mac` shows, is on.
    pub(crate) fn opened<'c>(&'c mut self, mac: &'c Mac<P>) -> Walking<On<'c, P>>
    where
        P: ShowsItsBus,
    {
        let Self(registers, limits) = self;
        Walking(registers.opened(mac), *limits)
    }
}

impl<P: Placement> Walking<P> {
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
/// impl<M: DmaWindow, P: Placement> Walker<M> for Mine<P> {}
/// ```
pub trait Walker<M: DmaWindow>: held::Held<M> {}

pub(super) mod held {
    use super::{CursorWords, DmaRef, DmaWindow, Mac, Placement, Reload, WifiRxDmaDescriptor};

    /// What the ring's module alone makes, so that the bound of a held walker opens
    /// none of its operations elsewhere.
    pub struct Key {
        pub(in crate::receive) _private: (),
    }

    /// A walker held by a ring or its parts, whose descriptors lie in the memory `M`.
    pub trait Held<M: DmaWindow> {
        /// The placement of the walker's instance: a ring is published over the
        /// open MAC of the same one, and released over the same at its reset.
        type Placement: Placement;
        /// Its operations, which a published ring has.
        type Operations: Operations<M>;
        /// Its operations from here on, for the one who has the key, the clock of the MAC's bus on as `mac`
        /// shows.
        fn walking(self, key: Key, mac: &Mac<Self::Placement>) -> Self::Operations;
        /// The walker at rest again.
        fn rest(operations: Self::Operations, key: Key) -> Self;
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

/// The operations of `walker`, for a ring that is published over the MAC `mac`.
pub(super) fn walking<M: DmaWindow, W: Walker<M>>(
    walker: W,
    mac: &Mac<W::Placement>,
) -> W::Operations {
    walker.walking(Key { _private: () }, mac)
}

/// The walker of a ring that is released.
pub(super) fn rest<M: DmaWindow, W: Walker<M>>(operations: W::Operations) -> W {
    W::rest(operations, Key { _private: () })
}

impl<M: DmaWindow, P: Reaches<M> + ShowsItsBus> Walker<M> for ReceiveWalker<P> {}

impl<M: DmaWindow, P: Reaches<M> + ShowsItsBus> Held<M> for ReceiveWalker<P> {
    type Placement = P;
    type Operations = Walking<P>;

    fn walking(self, Key { _private: () }: Key, mac: &Mac<P>) -> Walking<P> {
        let Self(registers, limits) = self;
        Walking(registers.by_states(mac), limits)
    }

    fn rest(Walking(registers, limits): Walking<P>, Key { _private: () }: Key) -> Self {
        Self(Shut::new(registers), limits)
    }
}

impl<M: DmaWindow, P: Reaches<M>> Operations<M> for Walking<P> {
    #[optimize(speed)] fn cursor(&mut self) -> CursorWords {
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

    #[optimize(speed)] fn ring(&mut self) {
        self.request_mac_rx_descriptor_reload();
    }

    #[optimize(speed)] fn reload(&mut self) -> Reload {
        if self.mac_rx_reload_pending() {
            Reload::Pending
        } else {
            Reload::Accepted
        }
    }

    #[optimize(speed)] fn fence(&mut self) {
        self.order_device_accesses();
    }
}

#[cfg(test)]
mod tests;
