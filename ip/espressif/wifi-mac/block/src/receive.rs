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
//! `oer-ip-espressif-wifi-mac-receive-order`'s: the ring holds its state
//! ([`ReceiveList`]) and lends it with its atoms, which implement the order's
//! [`Port`], for one service ([`RxRing::service`]). An atom decides nothing:
//! each does the write it names, and the exchange and the re-arm take the
//! order's proof of their limits (`Exchangeable`, `Rearmable`), made from a
//! cursor read of the service (`HW_RX_REBIND_BEFORE_LAST_20261118`,
//! `HW_RX_REBIND_AT_LAST_20261118`, `HW_RX_WITHHELD_LAST_LEAVES_ZERO_20261127`).

use core::{marker::PhantomData, mem::MaybeUninit};

use oer_portable_memory_dma::{
    arena::{Arena, Brand, BufferIndex, Handle, Quiet, Released, Span},
    placed::SharedPlaced,
};
use oer_portable_memory_placement::{Occupied, Sole};
use oer_portable_time_contracts_settle::{Settle, SettleCounter, SettleLimit, Unsettled, settle};

#[cfg(any(test, feature = "test-support"))]
use oer_portable_machine_mmio::Placement;
use oer_portable_memory_dma::{DmaRef, DmaWindow, DmaWindowAddress};

use oer_ip_espressif_wifi_mac_receive_order::{
    BufferBytes, Completed, Cursor, Exchangeable, FrameBytes, Geometry, Left, Pointer, Port,
    Rearmable, ReceiveList, Rung, Stray, UnitBytes, Walk, Word,
};
use oer_portable_values_bounded::{Index, Length};

use crate::registers::layouts::{
    WifiRxControlPrefix, WifiRxControlTail, WifiRxDmaDescriptor, WifiRxDmaDescriptorControl,
};
use crate::{AtReset, Open};

mod descriptor;
mod walker;
mod words;

use descriptor::{RxDescriptor, cursor_ring_index, descriptor_bytes, rx_armed_word};
use walker::{CursorWords, held::Operations, rest, walking};
pub use walker::{ReceiveWalker, Reload, Walker, Walking};
use words::AddressLow;
pub use words::Limits;

#[cfg(test)]
pub(crate) mod tests;

/// How long the doorbell may stay pending once rung, a named settle.
///
/// SOURCE: the W1 runs of 2026-10-19 saw the doorbell accepted at its first
/// observation every time (`max_attempts` 1, the receive path's
/// `RELOAD_SETTLE_LIMIT`); `HW_RX_STALL_UNDER_LOAD_EXIT_20261119`'s 15 817
/// exits rang it under this limit, none unsettled.
pub const RELOAD_SETTLE: SettleLimit = SettleLimit::constant::<20>();

/// Where a frame begins in a buffer, received or to be sent: behind the receive header.
pub const FRAME_AT: usize = WifiRxControlPrefix::SIZE + WifiRxControlTail::SIZE;

/// The floor of the MAC's buffers: what lies below it the MAC may write after a buffer's release,
/// and no slice reaches it. The two words from here to the frame are the receive header's last, and
/// the transmit entry's place.
///
/// SOURCE(esp32s31): the late octets are 48 to 55 (`HW_RX_HEADER_LATE_WRITE_20261118`,
/// `HW_RX_JOINED_HEADER_WHOLE_20261224`), and no octet from here on was written after the release of
/// a unit, not of HT's and HE's aggregates either (`HW_RX_NOTHING_LATE_ABOVE_THE_FLOOR_20261225`).
pub const FLOOR: usize = WifiRxControlPrefix::SIZE;

/// The descriptors of a receive ring. They lie
/// in the memory `M`, placed by the image (`dma_static!`).
pub type RxDescriptors<M, const N: usize> = [WifiRxDmaDescriptor<M>; N];

/// What [`RxRing::standing`] read.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Standing<const N: usize> {
    /// LAST and NEXT, as the ring's order is given them.
    pub cursor: Cursor<N>,
    /// The accepted tail's descriptor.
    pub tail: Index<N>,
    /// Whether it is completed.
    pub tail_done: bool,
    /// The cursor read again behind the tail's word: another than the first where the walker went on.
    pub again: Cursor<N>,
}

/// The walker's cursor `words`, resolved against the ring of `N` descriptors at `base`. Zero is no
/// descriptor's: the table lies off an address with zero low bits.
#[optimize(speed)] fn cursor<M: DmaWindow, const N: usize>(
    words: CursorWords,
    base: DmaWindowAddress<M>,
) -> Cursor<N> {
    let pointer = |low| match (low, cursor_ring_index(low, base)) {
        (AddressLow::ZERO, _) => Pointer::Zero,
        (_, Some(at)) => Pointer::At(at),
        (_, None) => Pointer::Elsewhere(Stray::new(low.get())),
    };
    Cursor {
        last: pointer(words.last),
        next: pointer(words.next),
    }
}

/// A ring's descriptor table, placed once: its descriptors, which the walker
/// writes too, and where it reads them; a ring's views borrow it. It is
/// `Send`: the descriptors have no other holder on the CPU. The address of a
/// descriptor is made of its index.
pub struct RxTable<M: DmaWindow + 'static, const N: usize> {
    descriptors: Sole<RxDescriptors<M, N>>,
    at: DmaRef<RxDescriptors<M, N>>,
}

impl<M: DmaWindow + 'static, const N: usize> RxTable<M, N> {
    /// The placed table.
    pub fn new(table: SharedPlaced<RxDescriptors<M, N>>) -> Self {
        let (descriptors, at) = table.into_parts();
        Self { descriptors, at }
    }

    /// The ring's first address, which the walker's cursor reads against.
    const fn base(&self) -> DmaWindowAddress<M> {
        self.at.address()
    }
}

/// What a ring is made of while it is not published: its table, the
/// walker's registers, its arena and every buffer's handle. The port holds
/// it between a release and the next publication.
pub struct RxRingParts<B: Brand, const BYTES: usize, const N: usize, W> {
    pub table: RxTable<B::Window, N>,
    pub walker: W,
    pub arena: Arena<B, BYTES>,
    pub ring: [Handle<B>; N],
}

/// The one start a publication gives: [`RxRing::enable_walker`] takes it.
///
/// Only a publication makes one:
///
/// ```compile_fail,E0423
/// use oer_ip_espressif_wifi_mac_block::receive::WalkerStart;
/// let _made = WalkerStart::<()>(core::marker::PhantomData);
/// ```
///
/// and it starts the walker once:
///
/// ```compile_fail,E0382
/// use oer_ip_espressif_wifi_mac_block::receive::{RxRing, Walker, WalkerStart};
/// use oer_portable_memory_dma::arena::Brand;
/// fn twice<B: Brand, const BYTES: usize, const N: usize, W: Walker<B::Window>>(
///     ring: &mut RxRing<B, BYTES, N, W>,
///     start: WalkerStart<W::Placement>,
/// ) {
///     let _first = ring.enable_walker(start);
///     let _second = ring.enable_walker(start);
/// }
/// ```
#[must_use = "the walker of a published ring starts with it"]
pub struct WalkerStart<P>(PhantomData<fn() -> P>);

/// The walker started on a published ring: what the MAC's receive release
/// borrows and the walker's edge takes.
///
/// ```compile_fail,E0423
/// use oer_ip_espressif_wifi_mac_block::receive::WalkerEnabled;
/// let _made = WalkerEnabled::<()>(core::marker::PhantomData);
/// ```
///
/// One publication has one edge:
///
/// ```compile_fail,E0382
/// use oer_portable_memory_dma::arena::Brand;
/// use oer_ip_espressif_wifi_mac_block::receive::{RxRing, Walker, WalkerEnabled};
/// fn twice<B: Brand, const BYTES: usize, const N: usize, W: Walker<B::Window>>(
///     ring: &mut RxRing<B, BYTES, N, W>,
///     enabled: WalkerEnabled<W::Placement>,
/// ) {
///     let _first = ring.stop_walker(enabled);
///     let _second = ring.stop_walker(enabled);
/// }
/// ```
#[must_use = "the walker's edge takes it"]
pub struct WalkerEnabled<P>(PhantomData<fn() -> P>);

/// The walker's edge made: its enable cleared and ordered. The MAC's stop
/// request takes it.
///
/// ```compile_fail,E0423
/// use oer_ip_espressif_wifi_mac_block::receive::WalkerEdge;
/// let _made = WalkerEdge::<()>(core::marker::PhantomData);
/// ```
#[must_use = "the MAC's stop request takes it"]
pub struct WalkerEdge<P>(PhantomData<fn() -> P>);

#[cfg(any(test, feature = "test-support"))]
impl<P> WalkerEnabled<P> {
    /// The start of a ring a host test models: nothing is written for it.
    pub const fn of_modelled_ring() -> Self {
        Self(PhantomData)
    }
}

#[cfg(any(test, feature = "test-support"))]
impl<P: Placement> WalkerEdge<P> {
    /// The edge of `walker`, whose ring a host test models.
    pub fn of_modelled_ring(walker: &mut ReceiveWalker<P>) -> Self
    where
        P: oer_portable_machine_mmio::StandsOn<crate::registers::clocks::Bus, ()>,
    {
        walker.modelled().edge();
        Self(PhantomData)
    }
}

/// The receive ring: its descriptors and their addresses, the buffers lent
/// in them, the arena they come from and the walker's registers.
pub struct RxRing<B, const BYTES: usize, const N: usize, W>
where
    B: Brand,
    W: Walker<B::Window>,
{
    table: RxTable<B::Window, N>,
    arena: Arena<B, BYTES>,
    slots: [BufferIndex<B>; N],
    /// The walker's registers, the MAC's clocks on: they go to rest with the ring's release.
    walker: W::Operations,
    /// The ring's order: the oldest descriptor not consumed and the tail.
    list: ReceiveList<N>,
}

/// The ring's buffers' geometry, for the order's sizing.
impl<B: Brand, const BYTES: usize, const N: usize, W: Walker<B::Window>> Geometry
    for RxRing<B, BYTES, N, W>
{
    const BUFFER_BYTES: usize = B::SIZE;
}

impl<B, const BYTES: usize, const N: usize, W> RxRing<B, BYTES, N, W>
where
    B: Brand,
    W: Walker<B::Window>,
{
    /// Every descriptor's armed control word: `OWNER` set, `RX_DONE` clear,
    /// its size and length the buffer's.
    const ARMED: WifiRxDmaDescriptorControl = match descriptor_bytes(B::SIZE) {
        Some(size) => rx_armed_word(size),
        None => panic!("a receive buffer's size fits a descriptor's size field"),
    };

    /// The ring's floor is the MAC's.
    const HEADER: () = if B::FLOOR != FLOOR {
        panic!("a receive buffer's floor is the MAC's: what it may write after a release")
    };

    /// The cold publication, built in its place: the walker's buffer
    /// configuration; every descriptor armed with one of the parts' buffers
    /// and linked to the next, the last one's link zero; the window selected
    /// and BASE = the ring's head (`HW_RX_BASE_HEAD_20261122`). It is made
    /// over the open MAC of the walker's instance, whose clocks open the walker's registers, its runtime stop held. The
    /// walker is not started: the start it gives does ([`Self::enable_walker`]).
    ///
    /// A MAC that is not open takes no ring:
    ///
    /// ```compile_fail,E0308
    /// use core::mem::MaybeUninit;
    /// use oer_ip_espressif_wifi_mac_block::{Prepared, receive::{RxRing, RxRingParts, Walker}};
    /// use oer_portable_memory_dma::arena::Brand;
    /// fn early<B: Brand, const BYTES: usize, const N: usize, W: Walker<B::Window>>(
    ///     place: &mut MaybeUninit<RxRing<B, BYTES, N, W>>,
    ///     parts: RxRingParts<B, BYTES, N, W>,
    ///     mut mac: Prepared<W::Placement>,
    /// ) {
    ///     let _ = RxRing::publish_cold::<1664>(place, parts, &mut mac);
    /// }
    /// ```
    pub fn publish_cold<'p, const LONGEST: usize>(
        place: &'p mut MaybeUninit<Self>,
        parts: RxRingParts<B, BYTES, N, W>,
        mac: &mut Open<W::Placement, impl Sized>,
    ) -> (Occupied<'p, Self>, WalkerStart<W::Placement>) {
        let () = Self::HEADER;
        let RxRingParts {
            table,
            walker,
            arena,
            ring,
        } = parts;
        let mut walker = walking(walker, &*mac);
        let descriptors = &*table.descriptors;
        walker.initialize_prefix();
        // Every descriptor armed; all but the last linked to the next, the one
        // before the last the tail (its link zero), the last linked by none:
        // the order holds it.
        let mut descriptor = descriptors.iter().map(RxDescriptor::of);
        let mut next = Index::<N>::every()
            .skip(1)
            .take(N.saturating_sub(2))
            .map(|at| table.at.element(at));
        let slots = ring.map(|handle| {
            let (index, buffer) = arena.lend(handle);
            if let Some(descriptor) = descriptor.next() {
                descriptor.publish_owned(Self::ARMED, buffer, next.next());
            }
            index
        });
        walker.fence();
        // SOURCE: HW_RX_BASE_HEAD_20261122: the walker begins at BASE after
        // its start and reads it at no other time.
        walker.write_base(table.at.element(Index::FIRST));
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
        (ring, WalkerStart(PhantomData))
    }

    /// Start the walker on the published ring, once a publication.
    pub fn enable_walker(
        &mut self,
        start: WalkerStart<W::Placement>,
    ) -> WalkerEnabled<W::Placement> {
        let WalkerStart(_) = start;
        let walker = &mut self.walker;
        walker.fence();
        walker.enable();
        walker.fence();
        WalkerEnabled(PhantomData)
    }

    /// The walker's edge: its enable cleared, then ordered
    /// (`HW_WIFIMAC_STOP_WALKER_FIRST_20261119`: the edge before the MAC's
    /// stop request). Nothing is read back.
    pub fn stop_walker(
        &mut self,
        enabled: WalkerEnabled<W::Placement>,
    ) -> WalkerEdge<W::Placement> {
        let WalkerEnabled(_) = enabled;
        let walker = &mut self.walker;
        walker.disable();
        walker.fence();
        WalkerEdge(PhantomData)
    }

    /// The ring's release over the MAC at its reset, `_mac`: the walker's
    /// enable cleared first, which the pulse sets
    /// (`HW_WIFIMAC_RESET_SETS_WALKER_ENABLE_20261116`), then every buffer's
    /// handle back with the table, the walker's registers and the arena, and
    /// the place, empty. The handles' spans are the whole buffer above the
    /// floor.
    ///
    /// A MAC only asked to stop releases nothing:
    ///
    /// ```compile_fail,E0308
    /// use oer_ip_espressif_wifi_mac_block::{Halted, receive::{RxRing, Walker}};
    /// use oer_portable_memory_dma::arena::Brand;
    /// use oer_portable_memory_placement::Occupied;
    /// fn early<B: Brand, const BYTES: usize, const N: usize, W: Walker<B::Window>>(
    ///     ring: Occupied<'_, RxRing<B, BYTES, N, W>>,
    ///     mac: &Halted<W::Placement>,
    /// ) {
    ///     let _ = RxRing::release(ring, mac);
    /// }
    /// ```
    pub fn release<'p>(
        ring: Occupied<'p, Self>,
        _mac: &AtReset<W::Placement>,
    ) -> (RxRingParts<B, BYTES, N, W>, &'p mut MaybeUninit<Self>) {
        let (ring, place) = ring.vacate();
        let RxRing {
            table,
            arena,
            slots,
            mut walker,
            ..
        } = ring;
        walker.disable();
        walker.fence();
        let release = |index: BufferIndex<B>| {
            #[expect(
                unsafe_code,
                reason = "the receive ring's release proof: the block's reset"
            )]
            // SAFETY: the MAC of the walker's instance is at its reset, and it
            // was reset after this ring's stop. There is one value of the MAC
            // of a placement; this ring was published over it open, and an
            // open MAC comes to its reset only by `Open::halt`, which takes the
            // walker's edge, which takes the walker's one start of a
            // publication, and by `Halted::reset`. The ring holds the
            // walker's registers, so no other ring was published meanwhile and
            // the edge is this ring's. The next preparation takes the MAC by
            // value, so a borrow of it at its reset is of no earlier run.
            // From such a reset on no word of the ring's descriptors and
            // buffers changed, the walker's enable still set
            // (`HW_WIFIMAC_RESET_RING_MEMORY_UNTOUCHED_20261223`), and the
            // enable is clear by now: the walker writes none of these buffers
            // again; the ring is taken by value, each slot once.
            let released = unsafe { Released::assume(index, Span::FULL) };
            arena.reclaim(released)
        };
        let parts = RxRingParts {
            table,
            walker: rest(walker),
            arena,
            ring: slots.map(release),
        };
        (parts, place)
    }

    /// Where the walker stands: its cursor, the accepted tail's word, then
    /// its cursor again; an observation for a probe's record of a stall,
    /// which the ring decides nothing by.
    pub fn standing(&mut self) -> Standing<N> {
        let read = self.walker.cursor();
        let tail = self.list.tail();
        let tail_done = RxDescriptor::of(tail.entry(&self.table.descriptors))
            .word0()
            .rx_done();
        let again = self.walker.cursor();
        Standing {
            cursor: cursor(read, self.table.base()),
            tail,
            tail_done,
            again: cursor(again, self.table.base()),
        }
    }

    /// Each descriptor's control word as the walker left it, in the ring's
    /// order. An observation for a probe's record of the descriptors'
    /// owners, read through the layout's volatile accessor; the ring decides
    /// nothing by it.
    pub fn descriptor_controls(&self) -> [WifiRxDmaDescriptorControl; N] {
        self.table
            .descriptors
            .each_ref()
            .map(|layout| RxDescriptor::of(layout).word0())
    }

    /// One service of the ring: its order and its atoms, lent together
    /// ([`Service::walk`]); the doorbell's settles count on `counter`.
    #[optimize(speed)] pub fn service<'r, K: SettleCounter + ?Sized>(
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
                descriptors: &table.descriptors,
                at: table.at,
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
    B: Brand,
    W: Walker<B::Window>,
{
    list: &'r mut ReceiveList<N>,
    atoms: Atoms<'r, B, BYTES, N, W, K>,
}

impl<'r, B, const BYTES: usize, const N: usize, W, K> Service<'r, B, BYTES, N, W, K>
where
    B: Brand,
    W: Walker<B::Window>,
    K: SettleCounter + ?Sized,
{
    /// The order's walk over the atoms: the cursor read once.
    #[optimize(speed)] pub fn walk(&mut self) -> Walk<'_, N, Atoms<'r, B, BYTES, N, W, K>> {
        self.list.walk(&mut self.atoms)
    }
}

/// The ring's atoms, lent to its order for one service.
pub struct Atoms<'r, B, const BYTES: usize, const N: usize, W, K: ?Sized>
where
    B: Brand,
    W: Walker<B::Window>,
{
    descriptors: &'r RxDescriptors<B::Window, N>,
    at: DmaRef<RxDescriptors<B::Window, N>>,
    arena: Arena<B, BYTES>,
    slots: &'r mut [BufferIndex<B>; N],
    walker: &'r mut W::Operations,
    counter: &'r K,
}

/// The bytes a chain's last buffer holds: below the floor only, or past it
/// too.
pub enum LastBytes<B: Brand> {
    /// These bytes, all below the floor; the empty span above it.
    Floor(Length<FLOOR>, Span<B>),
    /// The floor's bytes and the span above it.
    Beyond(Span<B>),
}

impl<B: Brand> Clone for LastBytes<B> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<B: Brand> Copy for LastBytes<B> {}

impl<B: Brand> LastBytes<B> {
    /// How many they are.
    const fn len(&self) -> usize {
        match self {
            Self::Floor(bytes, _) => bytes.get(),
            Self::Beyond(span) => B::FLOOR.saturating_add(span.len()),
        }
    }
}

impl<B, const BYTES: usize, const N: usize, W, K> Atoms<'_, B, BYTES, N, W, K>
where
    B: Brand,
    W: Walker<B::Window>,
    K: SettleCounter + ?Sized,
{
    /// The descriptor `at`.
    #[optimize(speed)] fn descriptor(&self, at: Index<N>) -> RxDescriptor<'_, B::Window> {
        RxDescriptor::of(at.entry(self.descriptors))
    }

    #[optimize(speed)] fn doorbell(&mut self) -> Result<(), Unsettled> {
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
    B: Brand,
    W: Walker<B::Window>,
    K: SettleCounter + ?Sized,
{
    type Buffer = Handle<B>;
    type Control = WifiRxDmaDescriptorControl;
    type Single = Span<B>;
    type Last = LastBytes<B>;

    #[optimize(speed)] fn cursor(&mut self) -> Cursor<N> {
        cursor(self.walker.cursor(), self.at.address())
    }

    #[optimize(speed)] fn word(&self, at: Index<N>) -> Word {
        let word = self.descriptor(at).word0();
        if word.rx_done() {
            Word::Done {
                length: BufferBytes::new(word.length()),
            }
        } else {
            Word::Armed
        }
    }

    fn control(&self, at: Index<N>) -> Self::Control {
        self.descriptor(at).word0()
    }

    #[optimize(speed)] fn single(&self, length: BufferBytes) -> Option<Span<B>> {
        length
            .get()
            .checked_sub(FRAME_AT)
            .and_then(|bytes| Span::new(FRAME_AT, bytes))
    }

    fn single_len(&self, frame: Span<B>) -> FrameBytes {
        FrameBytes::new(frame.len())
    }

    fn chain_last(&self, length: BufferBytes) -> Option<LastBytes<B>> {
        // The brand's floor is the MAC's ([`RxRing::HEADER`]).
        match Length::<FLOOR>::new(length.get()) {
            Ok(Length::ZERO) => None,
            Ok(bytes) => Some(LastBytes::Floor(bytes, Span::new(B::FLOOR, 0)?)),
            Err(beyond) => {
                Span::new(B::FLOOR, beyond.length.saturating_sub(B::FLOOR)).map(LastBytes::Beyond)
            }
        }
    }

    fn chain_len(&self, count: usize, last: LastBytes<B>) -> UnitBytes {
        UnitBytes::new(
            count
                .saturating_sub(1)
                .saturating_mul(B::SIZE)
                .saturating_add(last.len()),
        )
    }

    #[optimize(speed)] fn rebind(&mut self, unit: Exchangeable<N, Span<B>>, spare: Handle<B>) -> Handle<B> {
        let at = unit.unit().first();
        let (spare, buffer) = self.arena.lend(spare);
        self.descriptor(at)
            .publish_owned(RxRing::<B, BYTES, N, W>::ARMED, buffer, None);
        #[expect(
            unsafe_code,
            reason = "the receive ring's release proof: a completed unit"
        )]
        // SAFETY: `unit` is made only by the order's exchange
        // (`oer-ip-espressif-wifi-mac-receive-order`), from a cursor read of this
        // service: the descriptor lies at or before the `LAST` the walker
        // reported then, and is neither the descriptor `NEXT` names nor `LAST`
        // with `NEXT` zero. So the walker completed it and moved on, and its
        // descriptor and then its slot hold the spare: the walker does not
        // write this buffer again (`HW_RX_REBIND_BEFORE_LAST_20261118`,
        // `HW_RX_REBIND_AT_LAST_20261118`), released once. The span begins at
        // the frame. The late header bytes, 48 to 55, lie below the floor and so
        // under no span (`super::FLOOR`).
        let released = unsafe { Released::assume(at.read(self.slots), unit.frame()) };
        *at.slot(self.slots) = spare;
        self.arena.reclaim(released)
    }

    fn copy_chain(&self, unit: &Completed<N>, last: LastBytes<B>, into: &mut [u8]) -> UnitBytes {
        Chain {
            arena: &self.arena,
            lents: self.slots,
            first: unit.first(),
            count: unit.count(),
            last,
        }
        .copy_to(into)
    }

    fn rearm(&mut self, unit: Rearmable<N>) {
        let unit = unit.unit();
        // The run's links to each other are the walker's own path and stay;
        // the last one's becomes zero (it is then held), and for a chain the
        // one before it too (it becomes the tail).
        self.descriptor(unit.last()).publish_next(None);
        if unit.count() > 1 {
            self.descriptor(unit.last().retreat()).publish_next(None);
        }
        for offset in 0..unit.count() {
            self.descriptor(unit.first().advance(offset))
                .publish_word0(RxRing::<B, BYTES, N, W>::ARMED);
        }
    }

    #[optimize(speed)] fn link(&mut self, tail: Index<N>, first: Index<N>) {
        let first = self.at.element(first);
        self.walker.fence();
        self.descriptor(tail).publish_next(Some(first));
        self.walker.fence();
    }

    #[optimize(speed)] fn ring(&mut self) -> Rung {
        match self.doorbell() {
            Ok(()) => Rung::Accepted,
            Err(Unsettled) => Rung::Pending,
        }
    }

    fn ring_until_left(&mut self) -> Left<N> {
        let walker = &mut *self.walker;
        walker.fence();
        walker.ring();
        walker.fence();
        let left = settle(Settle::new(RELOAD_SETTLE, self.counter), || {
            (walker.reload() == Reload::Accepted && walker.cursor().next != AddressLow::ZERO)
                .then_some(())
        });
        match left {
            Ok(()) => Left::Moved(self.cursor()),
            Err(Unsettled) if self.walker.reload() == Reload::Pending => Left::Pending,
            Err(Unsettled) => Left::Stayed,
        }
    }
}

/// A chain being copied: its reader is the only access to its bytes, which
/// it copies out in order from the unit's first octet: what lies below the
/// first buffer's floor, then the header's rest and the frame
/// (`HW_RX_CHAIN_LAPS_20261117`: `(n - 1) × SIZE` plus the last descriptor's
/// `LENGTH` are the unit's bytes). The header's octets 48 to 55, which the MAC
/// may write after the completion, are copied as they stand then; they hold no
/// field of `WifiRxControlPrefix` (`HW_RX_HEADER_LATE_WRITE_20261118`).
pub struct Chain<'f, B, const BYTES: usize, const N: usize>
where
    B: Brand,
{
    arena: &'f Arena<B, BYTES>,
    /// The ring's buffers, by their descriptors.
    lents: &'f [BufferIndex<B>; N],
    /// The unit's descriptors: `count` from `first`, across the ring's end.
    first: Index<N>,
    count: usize,
    /// The last buffer's bytes; every buffer before it is whole.
    last: LastBytes<B>,
}

impl<B, const BYTES: usize, const N: usize> Chain<'_, B, BYTES, N>
where
    B: Brand,
{
    /// Copy the unit's first bytes into `out`, as many as fit: the count
    /// copied.
    pub fn copy_to(&self, out: &mut [u8]) -> UnitBytes {
        let mut copied = 0;
        for offset in 0..self.count {
            let lent = self.first.advance(offset).entry(self.lents);
            let (span, below) = match self.last {
                _ if offset.saturating_add(1) != self.count => (Span::FULL, B::FLOOR),
                LastBytes::Floor(bytes, empty) => (empty, bytes.get()),
                LastBytes::Beyond(span) => (span, B::FLOOR),
            };
            #[expect(
                unsafe_code,
                reason = "the receive ring's borrowed release: a completed unit"
            )]
            // SAFETY: a `Chain` is made only by the copy atoms, over a unit
            // the order made from a cursor read of this service
            // (`Completed`): its descriptors lie at or before the `LAST` the
            // walker reported then, so it does not write their buffers
            // meanwhile (`HW_RX_CHAIN_LAPS_20261117`) but for the late octets
            // of the unit's header (`HW_RX_HEADER_LATE_WRITE_20261118`), which
            // lie below the floor: the span is not over them, and a floor is
            // copied by volatile reads. The buffers are lent, by the ring's own
            // indices, until the re-arm the order calls next, and no handle of
            // them exists.
            let quiet = unsafe { Quiet::assume(lent, span) };
            self.arena.inspect(&quiet, |handle| {
                let floor: [u8; FLOOR] = self.arena.floor(handle).copy();
                let floor = floor.get(..below).unwrap_or(&floor);
                for bytes in [floor, self.arena.bytes(handle)] {
                    // What was copied lies in `out`, so its rest is there.
                    if let Some(room) = out.get_mut(copied..) {
                        copied =
                            copied.saturating_add(oer_portable_values_bounded::copy(room, bytes));
                    }
                }
            });
        }
        UnitBytes::new(copied)
    }
}
