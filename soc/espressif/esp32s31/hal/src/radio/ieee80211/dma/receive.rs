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
//! `oer-soc-espressif-family-radio-ieee80211-receive-list`'s: the ring holds its state
//! ([`ReceiveList`]) and lends it with its atoms, which implement the order's
//! [`Port`], for one service ([`RxRing::service`]). An atom decides nothing:
//! each does the write it names, and the exchange and the re-arm take the
//! order's proof of their limits (`Exchangeable`, `Rearmable`), made from a
//! cursor read of the service (`HW_RX_REBIND_BEFORE_LAST_20261118`,
//! `HW_RX_REBIND_AT_LAST_20261118`, `HW_RX_WITHHELD_LAST_LEAVES_ZERO_20261127`).

use core::mem::MaybeUninit;

use oer_portable_memory_dma::{
    arena::{Arena, Brand, BufferIndex, Handle, Quiet, Released, Span},
    placed::SharedPlaced,
};
use oer_portable_memory_placement::{Occupied, zeroed::Sole};
use oer_portable_time_contracts_settle::{Settle, SettleCounter, SettleLimit, Unsettled, settle};

use oer_portable_values_bounded::Index;
use oer_soc_espressif_family_radio_ieee80211_receive_list::{
    Completed, Exchangeable, Geometry, LeftRaw, Port, Raw, RawNext, Rearmable, ReceiveList, Rung,
    Walk, Word,
};

use crate::layouts::{DmaRef, DmaWindow, WifiRxDmaDescriptor, WifiRxDmaDescriptorControl};
use crate::radio::ieee80211::client::{OpenMac, ResetMac};
use crate::radio::ieee80211::dma::descriptor::{RxDescriptor, cursor_ring_index, rx_armed_word};
use crate::radio::ieee80211::registers::rx::walker::{held::Operations, of};
use crate::radio::ieee80211::registers::{Reload, Walker};

#[cfg(test)]
mod tests;

/// How long the doorbell may stay pending once rung, a named settle.
///
/// SOURCE: the W1 runs of 2026-10-19 saw the doorbell accepted at its first
/// observation every time (`max_attempts` 1, the receive path's
/// `RELOAD_SETTLE_LIMIT`); `HW_RX_STALL_UNDER_LOAD_EXIT_20261119`'s 15 817
/// exits rang it under this limit, none unsettled.
pub const RELOAD_SETTLE: SettleLimit = SettleLimit::constant::<20>();

/// The descriptors of a receive ring. Placed by the image (`dma_static!`).
pub type RxDescriptors<const N: usize> = [WifiRxDmaDescriptor; N];

/// MEASURE: a word's pattern, of its own place.
fn measure_pattern(word: *mut u32) -> u32 {
    (word as usize as u32).wrapping_mul(0x9e37_79b1) ^ 0xa5a5_5a5a
}

/// MEASURE: RX_CONTROL, BASE, NEXT, LAST, the window's word, the core's gates
/// and the bank's enable.
pub fn measure_words() -> [u32; 7] {
    [0x80_usize, 0x84, 0x88, 0x8c, 0xc70, 0xc00, 0xc40].map(|offset| {
        let word = (0x2010_4000 + offset) as *const u32;
        #[expect(unsafe_code, reason = "measure")]
        // SAFETY: measure: a word of the MAC's block, its clocks on.
        unsafe {
            word.read_volatile()
        }
    })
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

/// A ring's descriptor table, placed once: its descriptors, which the walker
/// writes too, and where it reads them; a ring's views borrow it. It is
/// `Send`: the descriptors have no other holder on the CPU. The address of a
/// descriptor is made of its index.
pub struct RxTable<const N: usize> {
    descriptors: Sole<RxDescriptors<N>>,
    at: DmaRef<RxDescriptors<N>>,
}

impl<const N: usize> RxTable<N> {
    /// The placed table.
    pub fn new(table: SharedPlaced<RxDescriptors<N>>) -> Self {
        let (descriptors, at) = table.into_parts();
        Self { descriptors, at }
    }

    /// The ring's first address, which the walker's cursor reads against.
    const fn base(&self) -> u32 {
        self.at.address().get()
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
/// use oer_soc_espressif_esp32s31_hal::radio::ieee80211::dma::receive::WalkerStart;
/// let _made = WalkerStart { _private: () };
/// ```
///
/// and it starts the walker once:
///
/// ```compile_fail,E0382
/// use oer_soc_espressif_esp32s31_hal::layouts::DmaWindow;
/// use oer_soc_espressif_esp32s31_hal::radio::ieee80211::dma::receive::{RxRing, WalkerStart};
/// use oer_soc_espressif_esp32s31_hal::radio::ieee80211::registers::Walker;
/// use oer_portable_memory_dma::arena::Brand;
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
/// use oer_soc_espressif_esp32s31_hal::radio::ieee80211::dma::receive::WalkerEnabled;
/// let _made = WalkerEnabled { _private: () };
/// ```
///
/// One publication has one edge:
///
/// ```compile_fail,E0382
/// use oer_portable_memory_dma::arena::Brand;
/// use oer_soc_espressif_esp32s31_hal::layouts::DmaWindow;
/// use oer_soc_espressif_esp32s31_hal::radio::ieee80211::dma::receive::{RxRing, WalkerEnabled};
/// use oer_soc_espressif_esp32s31_hal::radio::ieee80211::registers::Walker;
/// fn twice<B: Brand<Window = DmaWindow>, const BYTES: usize, const N: usize, W: Walker>(
///     ring: &mut RxRing<B, BYTES, N, W>,
///     enabled: WalkerEnabled,
/// ) {
///     let _first = ring.stop_walker(enabled);
///     let _second = ring.stop_walker(enabled);
/// }
/// ```
#[must_use = "the walker's edge takes it"]
pub struct WalkerEnabled {
    pub(in crate::radio::ieee80211) _private: (),
}

/// The walker's edge made: its enable cleared and ordered. The MAC's stop
/// request takes it.
///
/// ```compile_fail,E0451
/// use oer_soc_espressif_esp32s31_hal::radio::ieee80211::dma::receive::WalkerEdge;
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
    slots: [BufferIndex<B>; N],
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
    /// and BASE = the ring's head (`HW_RX_BASE_HEAD_20261122`). It is made
    /// over the open MAC of the walker's instance, its runtime stop held. The
    /// walker is not started: the start it gives does ([`Self::enable_walker`]).
    ///
    /// A MAC that is not open takes no ring:
    ///
    /// ```compile_fail,E0308
    /// use core::mem::MaybeUninit;
    /// use oer_portable_memory_dma::arena::Brand;
    /// use oer_soc_espressif_esp32s31_hal::layouts::DmaWindow;
    /// use oer_soc_espressif_esp32s31_hal::radio::ieee80211::client::PreparedMac;
    /// use oer_soc_espressif_esp32s31_hal::radio::ieee80211::dma::receive::{RxRing, RxRingParts};
    /// use oer_soc_espressif_esp32s31_hal::radio::ieee80211::registers::WifiRxDmaRegisters;
    /// fn early<B: Brand<Window = DmaWindow>, const BYTES: usize, const N: usize>(
    ///     place: &mut MaybeUninit<RxRing<B, BYTES, N, WifiRxDmaRegisters>>,
    ///     parts: RxRingParts<B, BYTES, N, WifiRxDmaRegisters>,
    ///     mut mac: PreparedMac,
    /// ) {
    ///     let _ = RxRing::publish_cold::<1600, _>(place, parts, &mut mac);
    /// }
    /// ```
    pub fn publish_cold<'p, const LONGEST: usize, Q>(
        place: &'p mut MaybeUninit<Self>,
        parts: RxRingParts<B, BYTES, N, W>,
        _mac: &mut OpenMac<W::Placement, Q>,
    ) -> (Occupied<'p, Self>, WalkerStart) {
        let () = Self::HEADER;
        let RxRingParts {
            table,
            walker: mut held,
            arena,
            ring,
        } = parts;
        let walker = of(&mut held);
        let descriptors = &*table.descriptors;
        walker.initialize_prefix();
        walker.configure_window();
        // Every descriptor armed; all but the last linked to the next, the one
        // before the last the tail (its link zero), the last linked by none:
        // the order holds it.
        let mut descriptor = descriptors.iter().map(RxDescriptor::of);
        let mut next = Index::<N>::every()
            .into_iter()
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
                walker: held,
                list: ReceiveList::published::<Self, LONGEST>(),
            },
        );
        (ring, WalkerStart { _private: () })
    }

    /// Start the walker on the published ring, once a publication.
    pub fn enable_walker(&mut self, start: WalkerStart) -> WalkerEnabled {
        let WalkerStart { _private: () } = start;
        let walker = of(&mut self.walker);
        walker.fence();
        walker.enable();
        walker.fence();
        WalkerEnabled { _private: () }
    }

    /// The walker's edge: its enable cleared, then ordered
    /// (`HW_WIFIMAC_STOP_WALKER_FIRST_20261119`: the edge before the MAC's
    /// stop request). Nothing is read back.
    pub fn stop_walker(&mut self, enabled: WalkerEnabled) -> WalkerEdge {
        let WalkerEnabled { _private: () } = enabled;
        let walker = of(&mut self.walker);
        walker.disable();
        walker.fence();
        WalkerEdge { _private: () }
    }

    /// MEASURE: each of the ring's memories, for `f`: whether it is a buffer,
    /// its first word and its words.
    fn measure_each(&self, mut f: impl FnMut(bool, *mut u32, usize)) {
        let table = self.table.at.address().get() as usize as *mut u32;
        f(false, table, size_of::<RxDescriptors<N>>() / 4);
        for slot in &self.slots {
            let (start, words) = self.arena.measure_place(slot);
            f(true, start, words);
        }
    }

    /// MEASURE: a pattern in every word of the ring's memories.
    pub fn measure_fill(&mut self) {
        self.measure_each(|_, start, words| {
            for at in 0..words {
                let word = start.wrapping_add(at);
                #[expect(unsafe_code, reason = "measure")]
                // SAFETY: measure: the word lies in the ring's own memory.
                unsafe {
                    word.write_volatile(measure_pattern(word));
                }
            }
        });
        of(&mut self.walker).fence();
    }

    /// MEASURE: the control: the last word of each buffer inverted.
    pub fn measure_spoil(&mut self) {
        self.measure_each(|buffer, start, words| {
            if buffer {
                let word = start.wrapping_add(words.wrapping_sub(1));
                #[expect(unsafe_code, reason = "measure")]
                // SAFETY: as in the fill.
                unsafe {
                    word.write_volatile(!word.read_volatile());
                }
            }
        });
    }

    /// MEASURE: the words that differ from the pattern: descriptors, buffers.
    pub fn measure_changed(&mut self) -> [u32; 2] {
        of(&mut self.walker).fence();
        let mut changed = [0_u32; 2];
        self.measure_each(|buffer, start, words| {
            for at in 0..words {
                let word = start.wrapping_add(at);
                #[expect(unsafe_code, reason = "measure")]
                // SAFETY: as in the fill.
                let found = unsafe { word.read_volatile() };
                if found != measure_pattern(word) {
                    let [descriptors, buffers] = &mut changed;
                    let count = if buffer { buffers } else { descriptors };
                    *count = count.saturating_add(1);
                }
            }
        });
        changed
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
    /// use oer_portable_memory_dma::arena::Brand;
    /// use oer_portable_memory_placement::Occupied;
    /// use oer_soc_espressif_esp32s31_hal::layouts::DmaWindow;
    /// use oer_soc_espressif_esp32s31_hal::radio::ieee80211::client::HaltedMac;
    /// use oer_soc_espressif_esp32s31_hal::radio::ieee80211::dma::receive::RxRing;
    /// use oer_soc_espressif_esp32s31_hal::radio::ieee80211::registers::WifiRxDmaRegisters;
    /// fn early<B: Brand<Window = DmaWindow>, const BYTES: usize, const N: usize>(
    ///     ring: Occupied<'_, RxRing<B, BYTES, N, WifiRxDmaRegisters>>,
    ///     mac: &HaltedMac,
    /// ) {
    ///     let _ = RxRing::release(ring, mac);
    /// }
    /// ```
    pub fn release<'p>(
        ring: Occupied<'p, Self>,
        _mac: &ResetMac<W::Placement>,
    ) -> (RxRingParts<B, BYTES, N, W>, &'p mut MaybeUninit<Self>) {
        let (ring, place) = ring.vacate();
        let RxRing {
            table,
            arena,
            slots,
            mut walker,
            ..
        } = ring;
        let registers = of(&mut walker);
        registers.disable();
        registers.fence();
        let release = |index: BufferIndex<B>| {
            #[expect(
                unsafe_code,
                reason = "the receive ring's release proof: the block's reset"
            )]
            // SAFETY: the MAC of the walker's instance is at its reset, and it
            // was reset after this ring's stop. There is one value of the MAC
            // of a placement; this ring was published over it open, and an
            // open MAC comes to its reset only by `HaltedMac::halt`, which
            // takes the walker's edge, which takes the walker's one start of a
            // publication, and by `WifiOn::reset_halted`. The ring holds the
            // walker's registers, so no other ring was published meanwhile and
            // the edge is this ring's. The next preparation takes the MAC by
            // value, so a borrow of it at its reset is of no earlier run.
            // After such a reset no buffer or descriptor changed
            // (`HW_RST_WIFIMAC_AFTER_STOP_PORT_ORDER_20261119`,
            // `HW_RST_WIFIMAC_AFTER_STOP_REQUEST_20261119`,
            // `HW_RST_WIFIMAC_RUNNING_RX_20261119`): the walker writes none
            // of these buffers again; the ring is taken by value, each slot once.
            let released = unsafe { Released::assume(index, Span::FULL) };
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
        let base = self.table.base();
        let (last, next) = of(&mut self.walker).cursor();
        let tail = self.list.tail();
        let tail_done = RxDescriptor::of(tail.entry(&self.table.descriptors))
            .word0()
            .rx_done();
        let again = of(&mut self.walker).cursor();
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
            .each_ref()
            .map(|layout| RxDescriptor::of(layout).word0())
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
    descriptors: &'r RxDescriptors<N>,
    at: DmaRef<RxDescriptors<N>>,
    arena: Arena<B, BYTES>,
    slots: &'r mut [BufferIndex<B>; N],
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
    fn run(&self, unit: &Completed<N>) -> Option<[&[BufferIndex<B>]; 2]> {
        let (b, a) = self.slots.split_at_checked(unit.first().get())?;
        let in_a = a.len().min(unit.count());
        let (run_a, _) = a.split_at_checked(in_a)?;
        let (run_b, _) = b.split_at_checked(unit.count().saturating_sub(in_a))?;
        Some([run_a, run_b])
    }

    /// The descriptor `at`.
    fn descriptor(&self, at: Index<N>) -> RxDescriptor<'_> {
        RxDescriptor::of(at.entry(self.descriptors))
    }

    fn doorbell(&mut self) -> Result<(), Unsettled> {
        let walker = of(self.walker);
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
    type Control = WifiRxDmaDescriptorControl;
    type Single = Span<B>;
    type Last = LastBytes<B>;

    fn cursor(&mut self) -> Raw {
        let (last, next) = of(self.walker).cursor();
        let base = self.at.address().get();
        Raw {
            last: cursor_ring_index(last, base, N),
            next: match next {
                0 => RawNext::Zero,
                next => cursor_ring_index(next, base, N).map_or(RawNext::Elsewhere, RawNext::At),
            },
        }
    }

    fn word(&self, at: Index<N>) -> Word {
        let word = self.descriptor(at).word0();
        if word.rx_done() {
            Word::Done {
                length: word.length(),
            }
        } else {
            Word::Armed
        }
    }

    fn control(&self, at: Index<N>) -> Self::Control {
        self.descriptor(at).word0()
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
        RxDescriptor::of(descriptor).publish_owned(RxRing::<B, BYTES, N, W>::ARMED, buffer, None);
        #[expect(
            unsafe_code,
            reason = "the receive ring's release proof: a completed unit"
        )]
        // SAFETY: `unit` is made only by the order's exchange
        // (`oer-soc-espressif-family-radio-ieee80211-receive-list`), from a cursor read of this
        // service: the descriptor lies at or before the `LAST` the walker
        // reported then, and is neither the descriptor `NEXT` names nor `LAST`
        // with `NEXT` zero. So the walker completed it and moved on, and its
        // descriptor and then its slot hold the spare: the walker does not
        // write this buffer again (`HW_RX_REBIND_BEFORE_LAST_20261118`,
        // `HW_RX_REBIND_AT_LAST_20261118`), released once. The span begins at
        // the floor: the late header bytes 48 to 52 lie under no span
        // (`HW_RX_HEADER_LATE_WRITE_20261118`).
        let released = unsafe { Released::assume(*slot, unit.frame()) };
        *slot = spare;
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

    fn link(&mut self, tail: Index<N>, first: Index<N>) {
        let first = self.at.element(first);
        of(self.walker).fence();
        self.descriptor(tail).publish_next(Some(first));
        of(self.walker).fence();
    }

    fn ring(&mut self) -> Rung {
        match self.doorbell() {
            Ok(()) => Rung::Accepted,
            Err(Unsettled) => Rung::Pending,
        }
    }

    fn ring_until_left(&mut self) -> LeftRaw {
        let walker = of(self.walker);
        walker.fence();
        walker.ring();
        walker.fence();
        let left = settle(Settle::new(RELOAD_SETTLE, self.counter), || {
            (walker.reload() == Reload::Accepted && walker.cursor().1 != 0).then_some(())
        });
        match left {
            Ok(()) => LeftRaw::Moved(self.cursor()),
            Err(Unsettled) if of(self.walker).reload() == Reload::Pending => LeftRaw::Pending,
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
    lents: [&'f [BufferIndex<B>]; 2],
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
        for (offset, lent) in self.lents.into_iter().flatten().enumerate() {
            let last = offset + 1 == self.count;
            let (span, below) = match (offset, last, self.last) {
                (0, _, _) => (self.first, 0),
                (_, true, Some(LastBytes::Floor(bytes, empty))) => (empty, bytes),
                (_, true, Some(LastBytes::Beyond(span))) => (span, B::FLOOR),
                _ => (Span::FULL, B::FLOOR),
            };
            #[expect(
                unsafe_code,
                reason = "the receive ring's borrowed release: a completed unit"
            )]
            // SAFETY: a `Frame` is made only by the copy atoms, over a unit
            // the order made from a cursor read of this service
            // (`Completed`): its descriptors lie at or before the `LAST` the
            // walker reported then, so it does not write their buffers
            // meanwhile (`HW_RX_CHAIN_LAPS_20261117`). They are lent, by the
            // ring's own indices, until the re-arm the order calls next, and
            // no handle of them exists.
            let quiet = unsafe { Quiet::assume(lent, span) };
            self.arena.inspect(&quiet, |handle| {
                let floor: [u8; 64] = self.arena.floor(handle).copy();
                let floor = floor.get(..below).unwrap_or(&floor);
                for bytes in [floor, self.arena.bytes(handle)] {
                    // What was copied lies in `out`, so its rest is there.
                    if let Some(room) = out.get_mut(copied..) {
                        copied += oer_portable_values_bounded::copy(room, bytes);
                    }
                }
            });
        }
        copied
    }
}
