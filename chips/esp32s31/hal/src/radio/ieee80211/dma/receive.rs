//! The Wi-Fi receive ring over 5.1's arena: the walker's descriptors, the
//! buffers lent to it and the atoms that exchange them.
//!
//! The ring is `N` descriptors. Every descriptor always holds a buffer lent
//! to the walker: a unit is never taken without its replacement in the same
//! step. The cold publication arms them all (BUFFER, NEXT, CONTROL with
//! OWNER last), links them in ring order with the last one's link zero (the
//! accepted tail), and publishes the ring's head, d0, as
//! `RX_DESCRIPTOR_BASE`, once a publication: the walker begins there, so the
//! first frame it writes is the ring's first unit, a chain from d0 included
//! (`HW_RX_BASE_HEAD_20261122`). The vendor's list is published the same way
//! (`PP[wdev.o]::wDev_Rxbuf_Init`, `PP[hal_mac.o]::mac_rxbuf_init`).
//!
//! No descriptor is kept outside the rotation. One was, while a unit's
//! buffer could be lent on with its descriptor detached (`OWNER` cleared,
//! where the walker stops): BASE then had to name a descriptor that is never
//! detached. Here no descriptor is detached, and the walker reads BASE only
//! at its start after a publication; after a service and after it ran out
//! it continues at `LAST.next` (`HW_RX_BASE_HEAD_20261122`).
//!
//! The ring's order (which units the walker completed, the tail, `LAST`
//! withheld, the doorbell, the lengths the walker must not write) is
//! `oer-chips-family-drivers-receive-list`'s: the ring holds its state
//! ([`ReceiveList`]) and lends it with its atoms, which implement the order's
//! [`Port`], for one service ([`RxRing::service`]). An atom decides nothing:
//! each does the write it names, and the exchange and the re-arm take the
//! order's proof of their limits (`Exchangeable`, `Rearmable`), made from a
//! cursor read of the service (`HW_RX_REBIND_BEFORE_LAST_20261118`,
//! `HW_RX_REBIND_AT_LAST_20261118`, `HW_RX_WITHHELD_LAST_LEAVES_ZERO_20261127`).

use core::mem::{MaybeUninit, replace};

use oer_portable_memory::Occupied;
use oer_portable_memory::arena::{Arena, Brand, Handle, Lent, Quiet, Released, Span};
use oer_portable_settle::{Settle, SettleCounter, SettleLimit, Unsettled, settle};
use oer_portable_time::Duration;

use oer_chips_family_drivers_receive_list::{
    Completed, Exchangeable, Geometry, Index, LeftRaw, Port, Raw, RawNext, Rearmable, ReceiveList,
    Rung, Walk, Word,
};

use crate::layouts::{DmaRef, DmaWindow, WifiRxDmaDescriptor, WifiRxDmaDescriptorControl};
use crate::radio::ieee80211::dma::descriptor::{RxDescriptor, cursor_ring_index, rx_armed_word};
use crate::radio::ieee80211::dma::space::DmaSpace;
use crate::radio::ieee80211::init::MacStopReset;
use crate::radio::ieee80211::mac::MacCoreOpen;
use crate::radio::ieee80211::registers::{MacPlacement, WifiRxDmaRegisters};
use crate::system::memory::dma_address::PlacementProjection;
use crate::system::memory::dma_static::Placed;

#[cfg(test)]
mod tests;

/// How long the doorbell may stay pending once rung, a named settle.
///
/// SOURCE: the W1 runs of 2026-10-19 saw the doorbell accepted at its first
/// observation every time (`max_attempts` 1, the receive path's
/// `RELOAD_SETTLE_LIMIT`); `HW_RX_STALL_UNDER_LOAD_EXIT_20261119`'s 15 817
/// exits rang it under this limit, none unsettled.
pub const RELOAD_SETTLE: SettleLimit = match SettleLimit::new(Duration::from_micros(20)) {
    Some(limit) => limit,
    None => panic!("the doorbell's settle is a valid settle"),
};

/// The descriptors of a receive ring. Placed by the image (`dma_static!`).
#[repr(C)]
#[derive(bytemuck::Zeroable)]
pub struct RxDescriptors<const N: usize> {
    ring: [RxDescriptor; N],
}

/// What the ring reads of and writes to the walker's registers.
///
/// Sealed: [`WifiRxDmaRegisters`] is its implementation, and this module's
/// host tests model the walker behind it.
pub trait Walker: sealed::Sealed {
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

mod sealed {
    pub trait Sealed {}
    impl<M: crate::radio::ieee80211::registers::MacPlacement> Sealed
        for crate::radio::ieee80211::registers::WifiRxDmaRegisters<M>
    {
    }
    #[cfg(test)]
    impl Sealed for super::tests::ModelWalker {}
}

impl<M: MacPlacement> Walker for WifiRxDmaRegisters<M> {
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

/// Where the walker's NEXT points.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NextAt {
    /// NEXT zero.
    Zero,
    /// A descriptor of the ring.
    Ring(usize),
    /// Another address.
    Elsewhere,
}

/// What [`RxRing::standing`] read.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Standing {
    /// LAST's ring index, `None` outside the ring.
    pub last: Option<usize>,
    pub next: NextAt,
    /// The accepted tail's index and whether its descriptor is completed.
    pub tail: usize,
    pub tail_done: bool,
    /// The cursor read the same before and after the tail's word.
    pub unchanged: bool,
}

/// The ring read raw ([`RxRing::observe_raw`]).
#[derive(Clone, Copy, Debug)]
pub struct RawObservation<const N: usize> {
    pub last: u32,
    pub next: u32,
    pub reload_pending: bool,
    pub start: usize,
    pub tail: usize,
    pub links: [u32; N],
    pub floor: [u8; 96],
}

/// The doorbell's state: still pending, or accepted by the walker.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Reload {
    Pending,
    Accepted,
}

/// Why a table was not placed: it has no DMA address in the space.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Unplaced;

/// A ring's descriptor table, placed once: the descriptors and the DMA
/// address of each. Every publication of the ring reuses it.
pub struct RxTable<const N: usize> {
    descriptors: &'static RxDescriptors<N>,
    /// Each ring descriptor's own address.
    links: [DmaRef<WifiRxDmaDescriptor>; N],
    /// The ring's first descriptor's address, the walker's BASE.
    head: DmaRef<WifiRxDmaDescriptor>,
    /// The ring's first address, which the walker's cursor reads against.
    base: u32,
}

impl<const N: usize> RxTable<N> {
    /// Project the placed table in the space `S`, once.
    ///
    /// # Errors
    ///
    /// [`Unplaced`] when it has no DMA address there: the placement comes back
    /// whole, and nothing was written.
    pub fn place<S: DmaSpace>(
        table: Placed<RxDescriptors<N>>,
    ) -> Result<Self, (Unplaced, Placed<RxDescriptors<N>>)> {
        let projected = PlacementProjection::try_with::<S, _, _>(table, |table, projection| {
            let addresses = projection.table(table.ring.iter().map(RxDescriptor::layout))?;
            let mut links = [addresses.first(); N];
            for (link, descriptor) in links.iter_mut().zip(&table.ring) {
                *link = projection.link(descriptor.layout())?;
            }
            Ok((links, addresses.first(), addresses.base()))
        });
        match projected {
            Ok((descriptors, (links, head, base))) => Ok(Self {
                descriptors,
                links,
                head,
                base,
            }),
            Err((_, table)) => Err((Unplaced, table)),
        }
    }
}

/// What a ring is made of while it is not published: its table, the
/// walker's registers, its arena and every buffer's handle. The port holds
/// it between a release and the next publication.
pub struct RxRingParts<B: Brand, const BYTES: usize, const N: usize, W> {
    pub table: RxTable<N>,
    pub walker: W,
    pub arena: Arena<B, BYTES>,
    pub ring: [Handle<B>; N],
}

/// The one start a publication gives: [`RxRing::enable_walker`] takes it.
///
/// Only a publication makes one:
///
/// ```compile_fail,E0451
/// use oer_chips_esp32s31_hal::radio::ieee80211::dma::receive::WalkerStart;
/// let _made = WalkerStart { _private: () };
/// ```
///
/// and it starts the walker once:
///
/// ```compile_fail,E0382
/// use oer_chips_esp32s31_hal::layouts::DmaWindow;
/// use oer_chips_esp32s31_hal::radio::ieee80211::dma::receive::{RxRing, Walker, WalkerStart};
/// use oer_portable_memory::arena::Brand;
/// fn twice<B: Brand<Window = DmaWindow>, const BYTES: usize, const N: usize, W: Walker>(
///     ring: &mut RxRing<B, BYTES, N, W>,
///     start: WalkerStart,
/// ) {
///     let _first = ring.enable_walker(start);
///     let _second = ring.enable_walker(start);
/// }
/// ```
#[must_use = "the walker of a published ring starts with it"]
pub struct WalkerStart {
    _private: (),
}

/// The walker started on a published ring: what the MAC's receive release
/// borrows and the walker's edge takes.
///
/// ```compile_fail,E0451
/// use oer_chips_esp32s31_hal::radio::ieee80211::dma::receive::WalkerEnabled;
/// let _made = WalkerEnabled { _private: () };
/// ```
#[must_use = "the walker's edge takes it"]
pub struct WalkerEnabled {
    _private: (),
}

/// The walker's edge made: its enable cleared and ordered. The MAC's stop
/// request takes it.
///
/// ```compile_fail,E0451
/// use oer_chips_esp32s31_hal::radio::ieee80211::dma::receive::WalkerEdge;
/// let _made = WalkerEdge { _private: () };
/// ```
#[must_use = "the MAC's stop request takes it"]
pub struct WalkerEdge {
    pub(crate) _private: (),
}

/// The receive ring: its descriptors and their addresses, the buffers lent
/// in them, the arena they come from and the walker's registers.
pub struct RxRing<B, const BYTES: usize, const N: usize, W>
where
    B: Brand<Window = DmaWindow>,
{
    table: RxTable<N>,
    arena: Arena<B, BYTES>,
    slots: [Lent<B>; N],
    walker: W,
    /// The ring's order: the oldest descriptor not consumed and the tail.
    list: ReceiveList<N>,
}

/// The ring's buffers' geometry, for the order's sizing.
impl<B: Brand<Window = DmaWindow>, const BYTES: usize, const N: usize, W> Geometry
    for RxRing<B, BYTES, N, W>
{
    const BYTES_ABOVE_FLOOR: usize = B::SIZE - B::FLOOR;
}

impl<B, const BYTES: usize, const N: usize, W> RxRing<B, BYTES, N, W>
where
    B: Brand<Window = DmaWindow>,
    W: Walker,
{
    /// Every descriptor's armed control word: `OWNER` set, `RX_DONE` clear,
    /// its size and length the buffer's.
    const ARMED: WifiRxDmaDescriptorControl = match rx_armed_word(B::SIZE as u32) {
        Some(word) => word,
        None => panic!("a receive buffer's size fits a descriptor's size field"),
    };

    /// The ring's floor is the unit's header.
    const HEADER: () = if B::FLOOR
        != crate::layouts::WifiRxControlPrefix::SIZE + crate::layouts::WifiRxControlTail::SIZE
    {
        panic!("a receive buffer's floor is the unit's header")
    };

    /// The cold publication, built in its place: the walker's buffer
    /// configuration; every descriptor armed with one of the parts' buffers
    /// and linked to the next, the last one's link zero; the window selected
    /// and BASE = the ring's head (`HW_RX_BASE_HEAD_20261122`). It
    /// takes the MAC core opened with its runtime stop held
    /// (`WifiMacHal::open_core`), before the one BASE. The walker is not
    /// started: the start it gives does ([`Self::enable_walker`]).
    pub fn publish_cold<const LONGEST: usize>(
        place: &mut MaybeUninit<Self>,
        parts: RxRingParts<B, BYTES, N, W>,
        core: MacCoreOpen,
    ) -> (Occupied<'_, Self>, WalkerStart) {
        let () = Self::HEADER;
        let MacCoreOpen { .. } = core;
        let RxRingParts {
            table,
            mut walker,
            arena,
            ring,
        } = parts;
        let descriptors = table.descriptors;
        walker.initialize_prefix();
        walker.configure_window();
        let mut descriptor = descriptors.ring.iter();
        let mut next = table.links.iter().skip(1);
        let slots = ring.map(|handle| {
            let (lent, buffer) = arena.lend(handle);
            if let Some(descriptor) = descriptor.next() {
                descriptor.publish_owned(Self::ARMED, buffer, next.next().copied());
            }
            lent
        });
        walker.fence();
        // SOURCE: HW_RX_BASE_HEAD_20261122: the walker begins at BASE after
        // its start and reads it at no other time.
        walker.write_base(table.head);
        walker.fence();
        let ring = Occupied::fill(
            place,
            Self {
                table,
                arena,
                slots,
                walker,
                list: ReceiveList::published::<Self, LONGEST>(),
            },
        );
        (ring, WalkerStart { _private: () })
    }

    /// Start the walker on the published ring, once a publication.
    pub fn enable_walker(&mut self, start: WalkerStart) -> WalkerEnabled {
        let WalkerStart { _private: () } = start;
        self.walker.fence();
        self.walker.enable();
        self.walker.fence();
        WalkerEnabled { _private: () }
    }

    /// The walker's edge: its enable cleared, then ordered
    /// (`HW_WIFIMAC_STOP_WALKER_FIRST_20261119`: the edge before the MAC's
    /// stop request). Nothing is read back.
    pub fn stop_walker(&mut self, enabled: WalkerEnabled) -> WalkerEdge {
        let WalkerEnabled { _private: () } = enabled;
        self.walker.disable();
        self.walker.fence();
        WalkerEdge { _private: () }
    }

    /// The ring's release after the MAC block's reset: every buffer's handle
    /// back with the table, the walker's registers and the arena, and the
    /// place, empty. The handles' spans are the whole buffer above the floor.
    pub fn release<'p>(
        ring: Occupied<'p, Self>,
        reset: MacStopReset,
    ) -> (RxRingParts<B, BYTES, N, W>, &'p mut MaybeUninit<Self>) {
        let MacStopReset { .. } = reset;
        let (ring, place) = ring.vacate();
        let RxRing {
            table,
            arena,
            slots,
            walker,
            ..
        } = ring;
        let release = |lent: Lent<B>| {
            #[allow(
                unsafe_code,
                reason = "the receive ring's release proof: the block's reset"
            )]
            // SAFETY: `reset` is made only by the radio domain's reset of the
            // MAC block after a stop (`reset_stopped_wifi_mac_block`), which
            // takes the MAC's stop request, which takes the walker's edge,
            // which takes the walker's one start of a publication: the reset
            // followed this ring's edge and stop request. The ring holds the
            // walker's registers, so no other ring was published meanwhile.
            // After such a reset no buffer or descriptor changed
            // (`HW_RST_WIFIMAC_AFTER_STOP_PORT_ORDER_20261119`,
            // `HW_RST_WIFIMAC_AFTER_STOP_REQUEST_20261119`,
            // `HW_RST_WIFIMAC_RUNNING_RX_20261119`): the walker writes none
            // of these buffers again.
            let released = unsafe { Released::assume(lent, Span::FULL) };
            arena.reclaim(released)
        };
        let parts = RxRingParts {
            table,
            walker,
            arena,
            ring: slots.map(release),
        };
        (parts, place)
    }

    /// Where the walker stands: its cursor, the accepted tail's word, then
    /// its cursor again; an observation for a probe's record of a stall,
    /// which the ring decides nothing by.
    pub fn standing(&mut self) -> Standing {
        let base = self.table.base;
        let (last, next) = self.walker.cursor();
        let tail = self.list.tail();
        let tail_done = self
            .table
            .descriptors
            .ring
            .get(tail.get())
            .is_some_and(|descriptor| descriptor.word0().rx_done());
        let again = self.walker.cursor();
        Standing {
            last: cursor_ring_index(last, base, N),
            next: match next {
                0 => NextAt::Zero,
                next => match cursor_ring_index(next, base, N) {
                    Some(index) => NextAt::Ring(index),
                    None => NextAt::Elsewhere,
                },
            },
            tail: tail.get(),
            tail_done,
            unchanged: again == (last, next),
        }
    }

    /// Each descriptor's control word as the walker left it, in the ring's
    /// order. An observation for a probe's record of the descriptors'
    /// owners, read through the layout's volatile accessor; the ring decides
    /// nothing by it.
    pub fn descriptor_controls(&self) -> [WifiRxDmaDescriptorControl; N] {
        self.table
            .descriptors
            .ring
            .each_ref()
            .map(RxDescriptor::word0)
    }

    /// The ring read raw, for the observation of a frame cut at the zero link
    /// (`tasks/497`; this branch is not merged): the cursor's two words, the
    /// doorbell's state, every descriptor's link (its word 0 is
    /// [`Self::descriptor_controls`]'), the order's start
    /// and tail, and the first 64 bytes of descriptor `floor_of`'s buffer.
    pub fn observe_raw(&mut self, floor_of: usize) -> RawObservation<N> {
        let (last, next) = self.walker.cursor();
        let reload_pending = self.walker.reload() == Reload::Pending;
        let ring = &self.table.descriptors.ring;
        RawObservation {
            last,
            next,
            reload_pending,
            start: self.list.start().get(),
            tail: self.list.tail().get(),
            links: ring.each_ref().map(RxDescriptor::next_address),
            floor: self.floor_bytes(floor_of),
        }
    }

    /// The first 96 bytes of descriptor `at`'s buffer: the 64 below its
    /// floor, then the first 32 above it.
    fn floor_bytes(&self, at: usize) -> [u8; 96] {
        let Some(lent) = self.slots.get(at) else {
            return [0; 96];
        };
        #[allow(unsafe_code, reason = "the observation branch's read of a lent buffer")]
        // SAFETY: an observation of this branch only: read while the walker
        // stands, after the frame under observation, and before any write;
        // a byte the walker writes meanwhile is seen as written or not, and
        // nothing is decided by it.
        let quiet = unsafe { Quiet::assume(lent, Span::FULL) };
        self.arena.inspect(&quiet, |handle| {
            let floor: [u8; 64] = self.arena.floor(handle).copy();
            let mut head = [0_u8; 96];
            for (to, from) in head
                .iter_mut()
                .zip(floor.iter().chain(self.arena.bytes(handle)))
            {
                *to = *from;
            }
            head
        })
    }

    /// The probe's rejoin of descriptor `at` behind `behind` (`tasks/502`,
    /// this branch only): `at` re-armed in place, its link zero, `behind`'s
    /// link to it, the doorbell within its settle.
    pub fn rejoin_by_probe<K: SettleCounter + ?Sized>(
        &mut self,
        at: usize,
        behind: usize,
        counter: &K,
    ) -> Reload {
        let ring = &self.table.descriptors.ring;
        if let Some(descriptor) = ring.get(at) {
            descriptor.publish_word0(Self::ARMED);
            descriptor.publish_next(None);
        }
        self.walker.fence();
        if let (Some(descriptor), Some(link)) = (ring.get(behind), self.table.links.get(at)) {
            descriptor.publish_next(Some(*link));
        }
        self.ring_and_settle(counter)
    }

    /// The probe's republication (`tasks/502`, this branch only): every
    /// descriptor re-armed in place with its own buffer and linked as a cold
    /// publication links them, BASE written to the ring's head, the doorbell
    /// within its settle.
    pub fn republish_by_probe<K: SettleCounter + ?Sized>(&mut self, counter: &K) -> Reload {
        let ring = &self.table.descriptors.ring;
        let mut next = self.table.links.iter().skip(1);
        for descriptor in ring {
            descriptor.publish_word0(Self::ARMED);
            descriptor.publish_next(next.next().copied());
        }
        self.walker.fence();
        self.walker.write_base(self.table.head);
        self.ring_and_settle(counter)
    }

    /// The doorbell rung and waited for within its settle.
    fn ring_and_settle<K: SettleCounter + ?Sized>(&mut self, counter: &K) -> Reload {
        self.walker.fence();
        self.walker.ring();
        self.walker.fence();
        let walker = &mut self.walker;
        match settle(Settle::new(RELOAD_SETTLE, counter), || {
            (walker.reload() == Reload::Accepted).then_some(())
        }) {
            Ok(()) => Reload::Accepted,
            Err(Unsettled) => Reload::Pending,
        }
    }

    /// The probe's closing of the ring (`tasks/500`, this branch only): the
    /// last descriptor's link set to the first; nothing else written, no
    /// doorbell.
    pub fn close_by_probe(&mut self) {
        let ring = &self.table.descriptors.ring;
        if let (Some(last), Some(first)) = (ring.last(), self.table.links.first()) {
            self.walker.fence();
            last.publish_next(Some(*first));
            self.walker.fence();
        }
    }

    /// The probe's own writes of the report's way out (`tasks/497`, this
    /// branch only): the descriptors from the order's start to the one before
    /// the cursor's `LAST` re-armed in place, the one before `LAST` its link
    /// zero, `LAST`'s link to the start, the doorbell within its settle. The
    /// order's state is left as it was. `None` when `LAST` is outside the
    /// ring.
    pub fn way_out_by_probe<K: SettleCounter + ?Sized>(
        &mut self,
        counter: &K,
    ) -> Option<(usize, usize, Reload)> {
        let (last, _) = self.walker.cursor();
        let last = cursor_ring_index(last, self.table.base, N)?;
        let start = self.list.start().get();
        let ring = &self.table.descriptors.ring;
        let before = (last + N - 1) % N;
        let mut at = start;
        while at != last {
            if let Some(descriptor) = ring.get(at) {
                descriptor.publish_word0(Self::ARMED);
            }
            at = (at + 1) % N;
        }
        self.walker.fence();
        if let Some(descriptor) = ring.get(before) {
            descriptor.publish_next(None);
        }
        if let (Some(descriptor), Some(first)) = (ring.get(last), self.table.links.get(start)) {
            descriptor.publish_next(Some(*first));
        }
        self.walker.fence();
        self.walker.ring();
        self.walker.fence();
        let walker = &mut self.walker;
        let reload = match settle(Settle::new(RELOAD_SETTLE, counter), || {
            (walker.reload() == Reload::Accepted).then_some(())
        }) {
            Ok(()) => Reload::Accepted,
            Err(Unsettled) => Reload::Pending,
        };
        Some((start, last, reload))
    }

    /// One service of the ring: its order and its atoms, lent together
    /// ([`Service::walk`]); the doorbell's settles count on `counter`.
    pub fn service<'r, K: SettleCounter + ?Sized>(
        &'r mut self,
        counter: &'r K,
    ) -> Service<'r, B, BYTES, N, W, K> {
        let RxRing {
            table,
            arena,
            slots,
            walker,
            list,
        } = self;
        Service {
            list,
            atoms: Atoms {
                descriptors: &table.descriptors.ring,
                links: &table.links,
                base: table.base,
                arena: *arena,
                slots,
                walker,
                counter,
            },
        }
    }
}

/// A service of the ring: its order's state and its atoms.
pub struct Service<'r, B, const BYTES: usize, const N: usize, W, K: ?Sized>
where
    B: Brand<Window = DmaWindow>,
{
    list: &'r mut ReceiveList<N>,
    atoms: Atoms<'r, B, BYTES, N, W, K>,
}

impl<'r, B, const BYTES: usize, const N: usize, W, K> Service<'r, B, BYTES, N, W, K>
where
    B: Brand<Window = DmaWindow>,
    W: Walker,
    K: SettleCounter + ?Sized,
{
    /// The order's walk over the atoms: the cursor read once.
    pub fn walk(&mut self) -> Walk<'_, N, Atoms<'r, B, BYTES, N, W, K>> {
        self.list.walk(&mut self.atoms)
    }
}

/// The ring's atoms, lent to its order for one service.
pub struct Atoms<'r, B, const BYTES: usize, const N: usize, W, K: ?Sized>
where
    B: Brand<Window = DmaWindow>,
{
    descriptors: &'static [RxDescriptor; N],
    links: &'r [DmaRef<WifiRxDmaDescriptor>; N],
    base: u32,
    arena: Arena<B, BYTES>,
    slots: &'r mut [Lent<B>; N],
    walker: &'r mut W,
    counter: &'r K,
}

/// The bytes a chain's last buffer holds: below the floor only, or past it
/// too.
pub enum LastBytes<B: Brand> {
    /// `n <= FLOOR` bytes, all below the floor; the empty span above it.
    Floor(usize, Span<B>),
    /// The floor's bytes and the span above it.
    Beyond(Span<B>),
}

impl<B: Brand> Clone for LastBytes<B> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<B: Brand> Copy for LastBytes<B> {}

impl<B, const BYTES: usize, const N: usize, W, K> Atoms<'_, B, BYTES, N, W, K>
where
    B: Brand<Window = DmaWindow>,
    W: Walker,
    K: SettleCounter + ?Sized,
{
    /// The unit's run: its slots from `first` to the ring's end, then from
    /// its start; `None` is not a case (an `Index<N>` is below `N` and a
    /// unit's count is at most `N`), the language cannot see that.
    fn run(&self, unit: &Completed<N>) -> Option<(&[Lent<B>], &[Lent<B>])> {
        let (b, a) = self.slots.split_at_checked(unit.first().get())?;
        let in_a = a.len().min(unit.count());
        let (run_a, _) = a.split_at_checked(in_a)?;
        let (run_b, _) = b.split_at_checked(unit.count().saturating_sub(in_a))?;
        Some((run_a, run_b))
    }

    fn doorbell(&mut self) -> Result<(), Unsettled> {
        let walker = &mut *self.walker;
        walker.fence();
        walker.ring();
        walker.fence();
        settle(Settle::new(RELOAD_SETTLE, self.counter), || {
            (walker.reload() == Reload::Accepted).then_some(())
        })
    }
}

impl<B, const BYTES: usize, const N: usize, W, K> Port<N> for Atoms<'_, B, BYTES, N, W, K>
where
    B: Brand<Window = DmaWindow>,
    W: Walker,
    K: SettleCounter + ?Sized,
{
    type Buffer = Handle<B>;
    type Control = Option<WifiRxDmaDescriptorControl>;
    type Single = Span<B>;
    type Last = LastBytes<B>;

    fn cursor(&mut self) -> Raw {
        let (last, next) = self.walker.cursor();
        Raw {
            last: cursor_ring_index(last, self.base, N),
            next: match next {
                0 => RawNext::Zero,
                next => {
                    cursor_ring_index(next, self.base, N).map_or(RawNext::Elsewhere, RawNext::At)
                }
            },
        }
    }

    fn word(&self, at: Index<N>) -> Word {
        match self.descriptors.get(at.get()).map(RxDescriptor::word0) {
            Some(word) if word.rx_done() => Word::Done {
                length: word.length(),
            },
            _ => Word::Armed,
        }
    }

    fn control(&self, at: Index<N>) -> Self::Control {
        self.descriptors.get(at.get()).map(RxDescriptor::word0)
    }

    fn single(&self, length: u16) -> Option<Span<B>> {
        usize::from(length)
            .checked_sub(B::FLOOR)
            .and_then(|bytes| Span::new(B::FLOOR, bytes))
    }

    fn single_len(&self, frame: Span<B>) -> usize {
        frame.len()
    }

    fn chain_last(&self, length: u16) -> Option<LastBytes<B>> {
        let length = usize::from(length);
        let empty = Span::new(B::FLOOR, 0)?;
        match length {
            0 => None,
            length if length <= B::FLOOR => Some(LastBytes::Floor(length, empty)),
            length => Span::new(B::FLOOR, length.saturating_sub(B::FLOOR)).map(LastBytes::Beyond),
        }
    }

    fn chain_len(&self, count: usize, last: LastBytes<B>) -> usize {
        let middle = count.saturating_sub(2).saturating_mul(B::SIZE);
        let last = match last {
            LastBytes::Floor(bytes, _) => bytes,
            LastBytes::Beyond(span) => B::FLOOR.saturating_add(span.len()),
        };
        Span::<B>::FULL
            .len()
            .saturating_add(middle)
            .saturating_add(last)
    }

    fn rebind(&mut self, unit: Exchangeable<N, Span<B>>, spare: Handle<B>) -> Handle<B> {
        let at = unit.unit().first().get();
        let (Some(slot), Some(descriptor)) = (self.slots.get_mut(at), self.descriptors.get(at))
        else {
            // Not a case: an `Index<N>` is below `N`. Nothing exchanged.
            return spare;
        };
        let (spare, buffer) = self.arena.lend(spare);
        let lent = replace(slot, spare);
        descriptor.publish_owned(RxRing::<B, BYTES, N, W>::ARMED, buffer, None);
        #[allow(
            unsafe_code,
            reason = "the receive ring's release proof: a completed unit"
        )]
        // SAFETY: `unit` is made only by the order's exchange
        // (`oer-chips-family-drivers-receive-list`), from a cursor read of this
        // service: the descriptor lies at or before the `LAST` the walker
        // reported then, and is neither the descriptor `NEXT` names nor `LAST`
        // with `NEXT` zero. So the walker completed it and moved on, and its
        // descriptor now holds the spare: the walker does not write this
        // buffer again (`HW_RX_REBIND_BEFORE_LAST_20261118`,
        // `HW_RX_REBIND_AT_LAST_20261118`). The span begins at the floor: the
        // header's late bytes 48 to 52 lie under no span
        // (`HW_RX_HEADER_LATE_WRITE_20261118`).
        let released = unsafe { Released::assume(lent, unit.frame()) };
        self.arena.reclaim(released)
    }

    fn copy_chain(&self, unit: &Completed<N>, last: LastBytes<B>, into: &mut [u8]) -> usize {
        let Some(lents) = self.run(unit) else {
            return 0;
        };
        Frame {
            arena: &self.arena,
            lents,
            first: Span::FULL,
            last: Some(last),
            count: unit.count(),
        }
        .copy_to(into)
    }

    fn rearm(&mut self, unit: Rearmable<N>) {
        let unit = unit.unit();
        // The run's links to each other are the walker's own path and stay;
        // the last one's becomes zero.
        if let Some(last) = self.descriptors.get(unit.last().get()) {
            last.publish_next(None);
        }
        for offset in 0..unit.count() {
            if let Some(descriptor) = self.descriptors.get(unit.first().advance(offset).get()) {
                descriptor.publish_word0(RxRing::<B, BYTES, N, W>::ARMED);
            }
        }
    }

    fn link(&mut self, tail: Index<N>, first: Index<N>) {
        let (Some(tail), Some(first)) = (
            self.descriptors.get(tail.get()),
            self.links.get(first.get()),
        ) else {
            return;
        };
        self.walker.fence();
        tail.publish_next(Some(*first));
        self.walker.fence();
    }

    fn ring(&mut self) -> Rung {
        match self.doorbell() {
            Ok(()) => Rung::Accepted,
            Err(Unsettled) => Rung::Pending,
        }
    }

    fn ring_until_left(&mut self) -> LeftRaw {
        let walker = &mut *self.walker;
        walker.fence();
        walker.ring();
        walker.fence();
        let left = settle(Settle::new(RELOAD_SETTLE, self.counter), || {
            (walker.reload() == Reload::Accepted && walker.cursor().1 != 0).then_some(())
        });
        match left {
            Ok(()) => LeftRaw::Moved(self.cursor()),
            Err(Unsettled) if self.walker.reload() == Reload::Pending => LeftRaw::Pending,
            Err(Unsettled) => LeftRaw::Stayed,
        }
    }
}

/// The frame of a unit being copied: its reader is the only access to its
/// bytes, which it copies out in order. The first buffer's bytes begin at
/// the floor (below it lies the header); a continuation's begin at its
/// first byte (`HW_RX_CHAIN_LAPS_20261117`: `(n - 1) × SIZE` plus the last
/// descriptor's `LENGTH` are the unit's bytes).
pub struct Frame<'f, B, const BYTES: usize>
where
    B: Brand<Window = DmaWindow>,
{
    arena: &'f Arena<B, BYTES>,
    lents: (&'f [Lent<B>], &'f [Lent<B>]),
    /// The first buffer's span: the unit's frame for a single unit, the
    /// whole buffer above the floor for a chain.
    first: Span<B>,
    /// A chain's last buffer; `None` for a single unit.
    last: Option<LastBytes<B>>,
    count: usize,
}

impl<B, const BYTES: usize> Frame<'_, B, BYTES>
where
    B: Brand<Window = DmaWindow>,
{
    /// The frame's bytes: what the walker wrote, less the first buffer's
    /// header.
    pub fn len(&self) -> usize {
        let middle = self.count.saturating_sub(2) * B::SIZE;
        let last = match self.last {
            None => 0,
            Some(LastBytes::Floor(bytes, _)) => bytes,
            Some(LastBytes::Beyond(span)) => B::FLOOR + span.len(),
        };
        self.first.len() + middle + last
    }

    /// Whether the frame has no byte.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Copy the frame's first bytes into `out`, as many as fit: the count
    /// copied.
    pub fn copy_to(&self, out: &mut [u8]) -> usize {
        let mut copied = 0;
        for (offset, lent) in self.lents.0.iter().chain(self.lents.1).enumerate() {
            let last = offset + 1 == self.count;
            let (span, below) = match (offset, last, self.last) {
                (0, _, _) => (self.first, 0),
                (_, true, Some(LastBytes::Floor(bytes, empty))) => (empty, bytes),
                (_, true, Some(LastBytes::Beyond(span))) => (span, B::FLOOR),
                _ => (Span::FULL, B::FLOOR),
            };
            #[allow(
                unsafe_code,
                reason = "the receive ring's borrowed release: a completed unit"
            )]
            // SAFETY: a `Frame` is made only by the copy atoms, over a unit
            // the order made from a cursor read of this service
            // (`Completed`): its descriptors lie at or before the `LAST` the
            // walker reported then, and the order re-arms none of them before
            // the copy returns (its re-arm is the next atom it calls): the
            // walker completed them and does not write their buffers
            // meanwhile (`HW_RX_CHAIN_LAPS_20261117`).
            let quiet = unsafe { Quiet::assume(lent, span) };
            copied = self.arena.inspect(&quiet, |handle| {
                let floor: [u8; 64] = self.arena.floor(handle).copy();
                let bytes = floor.iter().take(below).chain(self.arena.bytes(handle));
                let mut copied = copied;
                for (to, from) in out.iter_mut().skip(copied).zip(bytes) {
                    *to = *from;
                    copied += 1;
                }
                copied
            });
        }
        copied
    }
}
