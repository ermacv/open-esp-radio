//! A transmit chain over the arena: its descriptors, the frames laid out
//! in their buffers and the atoms that lend them to a queue and take them
//! back.
//!
//! A chain is `N` seats, one descriptor each, under its key `K`, which
//! [`tx_chain!`](crate::tx_chain!) declares with the chain's one table
//! ([`TxTable::claim`]). A seat is empty, holds a frame the CPU laid out in
//! its buffer ([`TxChain::hold`], which gives the frame's proof,
//! [`TxHeld`]), or has lent that buffer to the MAC. The chain's own idle
//! ([`TxChainIdle`]) is the proof that no seat is lent: the claim makes it
//! once, a start takes it and each end gives it back. Every right goes by
//! value. A start ([`TxChain::start`]) takes the chain's idle and a queue's
//! idle right ([`TxIdle`]), is lent the proof of the frame it begins with,
//! lends that frame and every frame held after it in seat order, one
//! descriptor each, linked in that order with the last one's link zero,
//! and publishes the queue. It gives the busy right of that queue and this
//! chain ([`TxBusy<Q, K>`](TxBusy)). Each of the chain's three ends takes
//! that right, makes every lent seat held again, its frame as it was laid
//! out, and gives the queue's idle right and the chain's idle back; an end
//! that releases nothing gives the busy right back:
//!
//! - the completion taken, then the queue detached
//!   (`HW_WIFIMAC_TX_DETACH_RELEASES_20261218`);
//! - the vendor's abort that found VALID set
//!   (`HW_WIFIMAC_TX_ABORT_VALID_RELEASES_20261218`); an abort that found
//!   it clear leaves the chain on the air, busy;
//! - the MAC block's reset after a stop
//!   (`HW_WIFIMAC_STOP_RESET_TX_CHAIN_UNCHANGED_20261220` and
//!   `HW_WIFIMAC_RESET_TX_CHAIN_UNCHANGED_20261118`), which ended every
//!   queue's chain.
//!
//! A held frame stays in its seat for another start until its holder takes
//! its buffer's handle back with the frame's proof and the chain's idle
//! ([`TxChain::give_back`]). No seat is read to learn whether the MAC holds
//! it: the chain's idle is that proof, and a seat lent is held again only
//! by one of the three ends.

use core::marker::PhantomData;
use core::mem::{MaybeUninit, replace};

use oer_portable_bounded::Index;
use oer_portable_memory::Occupied;
use oer_portable_memory::arena::{Arena, Brand, Handle, Lent, Released, Span};
use oer_portable_settle::SettleCounter;

use crate::layouts::{DmaRef, DmaWindow, WifiTxDmaDescriptor, WifiTxDmaDescriptorControl};
use crate::radio::ieee80211::dma::descriptor::{TxDescriptor, tx_owned_word};
use crate::radio::ieee80211::dma::space::DmaSpace;
use crate::radio::ieee80211::mac::WifiMacHal;
use crate::radio::ieee80211::registers::{
    MacHtAmpduCompletionObservation, MacPlacement, MacTxAbortCause, MacTxAbortOutcome,
    MacTxCompletionObservation, MacTxDetachStuck, MacTxProgram,
};
use crate::radio::ieee80211::tx_frame::{
    TX_ENTRY_BYTES, TxCapacity, TxEntry, TxFrame, TxFrameRefused,
};
use crate::radio::ieee80211::tx_queue::{TxBusy, TxIdle, TxQueue, TxStopReset};
use crate::system::memory::dma_address::PlacementProjection;
use crate::system::memory::dma_static::Placed;

#[cfg(test)]
mod tests;

pub mod device;

/// The descriptors of a transmit chain. Placed by [`tx_chain!`](crate::tx_chain!).
#[repr(C)]
#[derive(bytemuck::Zeroable)]
pub struct TxDescriptors<const N: usize> {
    chain: [TxDescriptor; N],
}

/// The key of one transmit chain of `N` seats: a type with one table,
/// declared with it by [`tx_chain!`](crate::tx_chain!). A proof or a
/// right of one key fits no other chain.
///
/// # Safety
///
/// [`TxChainKey::claim`] gives a placement of a static that no other key
/// names, at most once over the image's run. Only
/// [`tx_chain!`](crate::tx_chain!) implements this trait.
#[expect(unsafe_code, reason = "a transmit chain's key names its one table")]
pub unsafe trait TxChainKey<const N: usize>: Sized + 'static {
    /// The key's table, the first time; `None` once claimed.
    #[doc(hidden)]
    fn claim() -> Option<Placed<TxDescriptors<N>>>;
}

/// Declare a transmit chain's key and its one table of `seats`
/// descriptors, placed in the DMA memory of `block`:
///
/// ```ignore
/// oer_chips_esp32s31_hal::tx_chain! {
///     pub(crate) Long0: seats 8 in block "transmit_long_0";
/// }
/// ```
///
/// Its table is claimed once ([`TxTable::claim`]).
#[macro_export]
macro_rules! tx_chain {
    (
        $(#[$meta:meta])*
        $vis:vis $name:ident: seats $seats:literal in block $block:literal;
    ) => {
        $(#[$meta])*
        $vis enum $name {}

        const _: () = {
            $crate::dma_static! {
                static PLACE: $crate::radio::ieee80211::dma::transmit::TxDescriptors<$seats> =
                    zeroed in block $block;
            }

            // SAFETY: `PLACE` is a static of this anonymous constant, which
            // nothing outside it names, and its `take` gives its value at
            // most once. The impl is this macro's, audited in the HAL's
            // home.
            unsafe impl $crate::radio::ieee80211::dma::transmit::TxChainKey<$seats> for $name {
                fn claim() -> ::core::option::Option<
                    $crate::system::memory::dma_static::Placed<
                        $crate::radio::ieee80211::dma::transmit::TxDescriptors<$seats>,
                    >,
                > {
                    PLACE.take()
                }
            }
        };
    };
}

/// Why a key's table was not given.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TxTableRefused {
    /// The key's table was claimed before.
    Claimed,
    /// The table had no DMA address in the space.
    Unplaced,
}

/// The chain `K`'s descriptor table, claimed once: its descriptors, held
/// exclusively, and their DMA addresses.
pub struct TxTable<K, const N: usize> {
    descriptors: &'static mut TxDescriptors<N>,
    /// Each descriptor's own address.
    links: [DmaRef<WifiTxDmaDescriptor>; N],
    _key: PhantomData<fn() -> K>,
}

impl<K: TxChainKey<N>, const N: usize> TxTable<K, N> {
    /// The key's table, projected in the space `S`, with the chain's idle:
    /// the one of each, the first time.
    ///
    /// # Errors
    ///
    /// [`TxTableRefused`]: the table was claimed before, or it has no DMA
    /// address in `S` (nothing was written).
    pub fn claim<S: DmaSpace>() -> Result<(Self, TxChainIdle<K>), TxTableRefused> {
        let table = K::claim().ok_or(TxTableRefused::Claimed)?;
        let projected = PlacementProjection::try_with::<S, _, _>(table, |table, projection| {
            let addresses = projection.table(table.chain.iter().map(TxDescriptor::layout))?;
            let mut links = [addresses.first(); N];
            for (link, descriptor) in links.iter_mut().zip(&table.chain) {
                *link = projection.link(descriptor.layout())?;
            }
            Ok(links)
        });
        match projected {
            Ok((descriptors, links)) => Ok((
                Self {
                    descriptors,
                    links,
                    _key: PhantomData,
                },
                TxChainIdle { _key: PhantomData },
            )),
            Err(_) => Err(TxTableRefused::Unplaced),
        }
    }
}

/// Where a frame lies in its buffer: the MPDU's first byte, counted in the
/// bytes its handle gives, and its length.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TxMpdu {
    /// The MPDU's first byte in the handle's bytes; the eight-byte entry
    /// lies before it.
    pub at: usize,
    /// The MPDU's bytes, without the MIC and the FCS the MAC appends.
    pub length: usize,
    /// The MIC the MAC appends.
    pub hardware_mic_length: usize,
}

/// Why a chain did not take a frame: its handle comes back with it, the
/// buffer's bytes unwritten.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TxHoldRefused {
    /// Every seat holds a frame.
    Full,
    /// The MPDU begins less than the entry's eight bytes into the handle's
    /// bytes.
    NoEntryRoom,
    /// The layout refused the frame.
    Frame(TxFrameRefused),
    /// The descriptor's capacity is wider than its field.
    Capacity,
}

/// A frame laid out in its buffer, the CPU's.
struct Laid<B: Brand, const SIZE: usize> {
    handle: Handle<B>,
    /// The entry's first byte in the buffer: where the MAC begins to read.
    first: Index<SIZE>,
    /// The descriptor's word 0: its capacity, the transfer, owned and last.
    word: WifiTxDmaDescriptorControl,
}

/// A frame lent to the MAC: what it was before its lending.
struct OnLoan<B: Brand, const SIZE: usize> {
    lent: Lent<B>,
    /// The handle's span before the lending, which its release gives back.
    span: Span<B>,
    first: Index<SIZE>,
    word: WifiTxDmaDescriptorControl,
}

/// A chain's seat.
enum Seat<B: Brand, const SIZE: usize> {
    Empty,
    Held(Laid<B, SIZE>),
    Lent(OnLoan<B, SIZE>),
}

/// The chain `K` lends no seat: what its start takes and its ends give
/// back, and what lets a frame's handle go back.
///
/// [`TxTable::claim`] makes the one of each key, with its table, which is
/// claimed once; a start takes it by value and each end that holds every
/// seat again gives it back. It is neither `Copy` nor `Clone`:
///
/// ```compile_fail,E0451
/// use oer_chips_esp32s31_hal::radio::ieee80211::dma::transmit::TxChainIdle;
/// enum Mine {}
/// let _made = TxChainIdle::<Mine> { _key: core::marker::PhantomData };
/// ```
#[must_use = "the chain's idle is its next start's, or its frames' way back"]
pub struct TxChainIdle<K> {
    _key: PhantomData<fn() -> K>,
}

/// A taken completion of queue `Q` with the chain `K` on it, which the
/// detach takes.
///
/// ```compile_fail,E0451
/// use oer_chips_esp32s31_hal::radio::ieee80211::dma::transmit::TxCompleted;
/// use oer_chips_esp32s31_hal::radio::ieee80211::tx_queue::Queue0;
/// enum Mine {}
/// let _made = TxCompleted::<Queue0, Mine> { _on: core::marker::PhantomData };
/// ```
#[must_use = "the detach after a completion takes it"]
pub struct TxCompleted<Q: TxQueue, K> {
    _on: PhantomData<fn() -> (Q, K)>,
}

/// What the abort of the chain `K` on queue `Q` gave.
#[must_use = "a released queue's idle right takes the busy one's place"]
pub enum TxAborted<Q: TxQueue, K> {
    /// VALID was set: the queue is disabled and every seat held again; the
    /// queue's idle right takes the busy one's place, and the chain is
    /// idle.
    Released(TxIdle<Q>, TxChainIdle<K>),
    /// VALID was clear: the chain is on the air; its completion ends it.
    /// The busy right comes back.
    OnAir(TxBusy<Q, K>),
    /// A timeout-edge abort found no edge: nothing was written. The busy
    /// right comes back.
    NoEdge(TxBusy<Q, K>),
}

/// A detach that found the queue still holding its chain: the busy right
/// back with the fault.
#[must_use = "the busy right stays the caller's until the stop's reset"]
pub struct TxDetachStuck<Q: TxQueue, K> {
    /// The queue's ENABLE or VALID still read set.
    pub fault: MacTxDetachStuck,
    /// The busy right, given back: the chain stays lent.
    pub busy: TxBusy<Q, K>,
}

/// The queue's idle right and the chain's idle that an end gives.
pub type TxEnded<Q, K> = (TxIdle<Q>, TxChainIdle<K>);

/// The proof that a frame lies in seat `at` of the chain `K`: what
/// [`TxChain::hold`] gives, what a start begins with and what
/// [`TxChain::give_back`] takes.
///
/// It names its chain by its key, whose table is claimed once, so one
/// chain is built with it. A proof of another chain is another type,
/// which the chain's methods refuse at compile time. It is neither `Copy`
/// nor `Clone`, and only `hold` makes one:
///
/// ```compile_fail,E0451
/// use oer_chips_esp32s31_hal::radio::ieee80211::dma::transmit::TxHeld;
/// enum Mine {}
/// let _made = TxHeld::<Mine, 4> {
///     at: oer_portable_bounded::Index::FIRST,
///     _chain: core::marker::PhantomData,
/// };
/// ```
#[must_use = "a held frame's handle comes back by `give_back`"]
pub struct TxHeld<K, const N: usize> {
    at: Index<N>,
    _chain: PhantomData<fn() -> K>,
}

impl<K, const N: usize> TxHeld<K, N> {
    /// The frame's seat.
    pub const fn seat(&self) -> Index<N> {
        self.at
    }
}

/// The transmit chain `K`: `N` seats over the arena `B`, whose buffers are
/// `SIZE` bytes each, started on any of the four queues. The arena is lent
/// to the steps that touch a buffer; the chain owns none.
///
/// The seats' order is the chain's order on the air: `start` links the
/// held seats from its first frame on in their order, and `hold` takes the
/// seat after the last one not empty, so the order of the seats is the
/// order of the holds. A seat emptied in the middle by [`Self::give_back`]
/// is a hole the links pass over; no hold fills it while a later seat is
/// not empty.
///
/// A right of another chain's start is another type, and its ends do not
/// take it:
///
/// ```compile_fail,E0308
/// use oer_chips_esp32s31_hal::layouts::DmaWindow;
/// use oer_chips_esp32s31_hal::radio::ieee80211::dma::transmit::{TxChain, TxChainKey};
/// use oer_chips_esp32s31_hal::radio::ieee80211::mac::WifiMacHal;
/// use oer_chips_esp32s31_hal::radio::ieee80211::registers::MacPlacement;
/// use oer_chips_esp32s31_hal::radio::ieee80211::tx_queue::{Queue0, TxBusy};
/// use oer_portable_memory::arena::Brand;
/// fn end<A: TxChainKey<1>, O: TxChainKey<1>, B: Brand<Window = DmaWindow>, M: MacPlacement>(
///     chain: &mut TxChain<A, B, 64, 1>,
///     mac: &mut WifiMacHal<'_, M>,
///     other: &TxBusy<Queue0, O>,
/// ) {
///     let _ = chain.completion(mac, other);
/// }
/// ```
pub struct TxChain<K, B: Brand, const SIZE: usize, const N: usize> {
    table: TxTable<K, N>,
    seats: [Seat<B, SIZE>; N],
}

impl<K, B, const SIZE: usize, const N: usize> TxChain<K, B, SIZE, N>
where
    K: TxChainKey<N>,
    B: Brand<Window = DmaWindow>,
{
    /// The chain, built in its place from its table: every seat empty,
    /// every descriptor zero. The table is claimed once, so the chain is
    /// built once and lives as long as its place.
    pub fn build(place: &mut MaybeUninit<Self>, table: TxTable<K, N>) -> Occupied<'_, Self> {
        for descriptor in &table.descriptors.chain {
            descriptor.clear();
        }
        Occupied::fill(
            place,
            Self {
                table,
                seats: core::array::from_fn(|_| Seat::Empty),
            },
        )
    }

    /// Lay the frame `mpdu` out in `handle`'s buffer of `arena` (the entry
    /// before it, the MIC and FCS room after it zeroed) and hold it in the
    /// seat after the last one not empty: a start that begins at or before
    /// it lends it after every frame held before it. The proof it gives
    /// names the seat.
    ///
    /// # Errors
    ///
    /// [`TxHoldRefused`] with the handle, its bytes unwritten.
    pub fn hold<const BYTES: usize>(
        &mut self,
        arena: &Arena<B, BYTES>,
        handle: Handle<B>,
        mpdu: TxMpdu,
        entry: TxEntry,
        capacity: TxCapacity,
    ) -> Result<TxHeld<K, N>, (TxHoldRefused, Handle<B>)> {
        let after_last = self
            .seats
            .iter()
            .rposition(|seat| !matches!(seat, Seat::Empty))
            .map_or(Some(0), |last| last.checked_add(1));
        let Some(at) = after_last.and_then(|at| Index::<N>::new(at).ok()) else {
            return Err((TxHoldRefused::Full, handle));
        };
        *at.slot(&mut self.seats) = Seat::Held(lay(arena, handle, mpdu, entry, capacity)?);
        Ok(TxHeld {
            at,
            _chain: PhantomData,
        })
    }

    /// The handle of the frame `held` proves, its seat empty again, while
    /// the chain is idle.
    ///
    /// # Errors
    ///
    /// The proof back when its seat holds no frame the CPU's, which this
    /// module's own steps exclude: `hold` puts a frame in an empty seat
    /// only, only this function empties a seat and it takes the seat's one
    /// proof, and with the chain's idle no seat is lent (one idle a key,
    /// taken by `start` and given back only by an end that takes the one
    /// busy right `start` gave).
    pub fn give_back(
        &mut self,
        idle: &TxChainIdle<K>,
        held: TxHeld<K, N>,
    ) -> Result<Handle<B>, TxHeld<K, N>> {
        let TxChainIdle { .. } = idle;
        let seat = held.at.slot(&mut self.seats);
        match replace(seat, Seat::Empty) {
            Seat::Held(Laid { handle, .. }) => {
                let TxHeld { .. } = held;
                Ok(handle)
            }
            kept => {
                *seat = kept;
                Err(held)
            }
        }
    }

    /// Lend the frame `first` proves and every frame held after it, in seat
    /// order, and start queue `Q` on them with `program`: the descriptors
    /// written last to first, each linked to the next lent one and the last
    /// one's link zero, then the queue programmed and published. It takes
    /// the queue's idle right and the chain's idle and gives the busy right
    /// of `Q` and this chain.
    ///
    /// Frames held before `first` stay held. The seat `first` names holds
    /// its frame (the proof is made by `hold` and taken by `give_back`)
    /// and the frame is the CPU's (the chain's idle: no seat is lent), so
    /// the chain's head is that seat's descriptor.
    pub fn start<Q: TxQueue, M: MacPlacement, const BYTES: usize>(
        &mut self,
        mac: &mut WifiMacHal<'_, M>,
        arena: &Arena<B, BYTES>,
        queue: TxIdle<Q>,
        idle: TxChainIdle<K>,
        first: &TxHeld<K, N>,
        program: MacTxProgram,
    ) -> TxBusy<Q, K> {
        let TxIdle { .. } = queue;
        let TxChainIdle { .. } = idle;
        let mut next: Option<DmaRef<WifiTxDmaDescriptor>> = None;
        let lanes = self
            .seats
            .iter_mut()
            .zip(self.table.descriptors.chain.iter().zip(&self.table.links))
            .skip(first.at.get());
        for (seat, (descriptor, link)) in lanes.rev() {
            *seat = match replace(seat, Seat::Empty) {
                Seat::Held(Laid {
                    handle,
                    first,
                    word,
                }) => {
                    let span = handle.span();
                    let (lent, address) = arena.lend_at(handle, first);
                    descriptor.publish_owned(word, address, next);
                    next = Some(*link);
                    Seat::Lent(OnLoan {
                        lent,
                        span,
                        first,
                        word,
                    })
                }
                kept => kept,
            };
        }
        let head = *first.at.entry(&self.table.links);
        mac.registers().start_chain_mac_tx(Q::INDEX, head, program);
        TxBusy::new()
    }

    /// The queue's completion, acknowledged, if its edge is pending, with
    /// the proof the detach takes.
    pub fn completion<Q: TxQueue, M: MacPlacement>(
        &mut self,
        mac: &mut WifiMacHal<'_, M>,
        busy: &TxBusy<Q, K>,
    ) -> Option<(MacTxCompletionObservation, TxCompleted<Q, K>)> {
        let TxBusy { .. } = busy;
        let observation = mac.registers().take_mac_tx_completion(Q::INDEX)?;
        Some((observation, TxCompleted { _on: PhantomData }))
    }

    /// The queue's completion with the BlockAck it solicited, acknowledged,
    /// if its edge is pending, with the proof the detach takes.
    pub fn block_ack_completion<Q: TxQueue, M: MacPlacement>(
        &mut self,
        mac: &mut WifiMacHal<'_, M>,
        busy: &TxBusy<Q, K>,
    ) -> Option<(MacHtAmpduCompletionObservation, TxCompleted<Q, K>)> {
        let TxBusy { .. } = busy;
        let observation = mac.registers().take_mac_block_ack_completion(Q::INDEX)?;
        Some((observation, TxCompleted { _on: PhantomData }))
    }

    /// Detach the queue after its completion: every lent seat held again,
    /// the queue's idle right and the chain's idle.
    ///
    /// # Errors
    ///
    /// [`TxDetachStuck`]: the queue's ENABLE or VALID still read set, which
    /// the hardware must not do; the chain stays lent for the stop's reset,
    /// and the busy right comes back.
    pub fn detach<Q: TxQueue, M: MacPlacement, const BYTES: usize>(
        &mut self,
        mac: &mut WifiMacHal<'_, M>,
        arena: &Arena<B, BYTES>,
        busy: TxBusy<Q, K>,
        completed: TxCompleted<Q, K>,
    ) -> Result<TxEnded<Q, K>, TxDetachStuck<Q, K>> {
        let TxCompleted { .. } = completed;
        let detached = match detach_after_completion::<Q, M>(mac) {
            Ok(detached) => detached,
            Err(fault) => return Err(TxDetachStuck { fault, busy }),
        };
        let TxBusy { .. } = busy;
        // The seats of the chain `K` are lent only by its start, which took
        // the chain's one idle and `Q`'s one idle right of the opening, and
        // gave the busy right this detach takes by value: every lent seat
        // lies on the chain `Q` held, released once here.
        self.release(arena, |lent, span| {
            released_after_detach(&detached, lent, span)
        });
        Ok((TxIdle::new(), TxChainIdle { _key: PhantomData }))
    }

    /// The vendor's abort of the queue: when it found VALID set, every lent
    /// seat held again, the queue's idle right and the chain's idle.
    pub fn abort<Q: TxQueue, M: MacPlacement, C: SettleCounter + ?Sized, const BYTES: usize>(
        &mut self,
        mac: &mut WifiMacHal<'_, M>,
        arena: &Arena<B, BYTES>,
        busy: TxBusy<Q, K>,
        cause: MacTxAbortCause,
        counter: &C,
    ) -> TxAborted<Q, K> {
        match mac
            .registers()
            .abort_mac_tx(Q::INDEX, cause, counter, |_aborted| ())
        {
            MacTxAbortOutcome::Aborted(()) => {
                self.release(arena, |lent, span| {
                    #[expect(
                        unsafe_code,
                        reason = "the transmit chain's release proof after its abort"
                    )]
                    // SAFETY: the vendor's abort of queue `Q` found VALID set
                    // and disabled the queue, after which the MAC wrote
                    // nothing into the chain it held and read nothing of it
                    // (`HW_WIFIMAC_TX_ABORT_VALID_RELEASES_20261218`). The
                    // seats of the chain `K` are lent only by its start,
                    // which took the chain's one idle and `Q`'s one idle
                    // right and gave the busy right of `Q` and `K` this abort
                    // takes by value, so every lent seat lies on the chain
                    // `Q` held. Not held by a type: as at `detach`, the
                    // opening (step 13). The MAC only reads a transmit
                    // buffer: its bytes are the CPU's as they were lent,
                    // over the handle's own span.
                    unsafe {
                        Released::assume(lent, span)
                    }
                });
                let TxBusy { .. } = busy;
                TxAborted::Released(TxIdle::new(), TxChainIdle { _key: PhantomData })
            }
            MacTxAbortOutcome::OnAir => TxAborted::OnAir(busy),
            MacTxAbortOutcome::NoEdge => TxAborted::NoEdge(busy),
        }
    }

    /// The MAC block's reset after a stop ended every queue's chain: every
    /// lent seat held again, the idle right of the queue the busy right
    /// names, for its part of the reset, and the chain's idle.
    ///
    /// The reset is lent whole, before its split: it ends the queue the
    /// chain was lent on whichever it is, so the busy right is taken for its
    /// queue's idle and the chain's, not for the release.
    pub fn reclaim<Q: TxQueue, const BYTES: usize>(
        &mut self,
        arena: &Arena<B, BYTES>,
        reset: &TxStopReset,
        busy: TxBusy<Q, K>,
    ) -> TxEnded<Q, K> {
        let TxStopReset { .. } = reset;
        let TxBusy { .. } = busy;
        self.release(arena, |lent, span| {
            #[expect(
                unsafe_code,
                reason = "the transmit chain's release proof after the MAC's reset"
            )]
            // SAFETY: the MAC block's reset after a stop ended the chain of
            // every one of the four queues, and the MAC writes nothing into
            // a chain it held at the reset and reads nothing of it
            // (`HW_WIFIMAC_RESET_TX_CHAIN_UNCHANGED_20261118`, a chain of
            // one; `HW_WIFIMAC_STOP_RESET_TX_CHAIN_UNCHANGED_20261220`, a
            // chain of three with the stop request before the reset). A seat
            // is lent only by a start, which publishes it on one of those
            // queues, so every lent seat lies on a chain the reset ended,
            // whichever queue: no pairing of the chain with a queue's right
            // is asked for. `TxStopReset` is made only by the radio domain's
            // reset after a stop and spent by its split. Not held by a type:
            // that the reset is of the opening the seats were lent in (a
            // reset kept, unsplit, past the next opening is not refused; the
            // proof of "down" the opening takes, step 13). The MAC only
            // reads a transmit buffer: its bytes are the CPU's as they were
            // lent, over the handle's own span.
            unsafe {
                Released::assume(lent, span)
            }
        });
        (TxIdle::new(), TxChainIdle { _key: PhantomData })
    }

    /// Every lent seat held again, its handle's span as before its lending,
    /// by the release proof of the end that calls it.
    fn release<const BYTES: usize>(
        &mut self,
        arena: &Arena<B, BYTES>,
        mut proof: impl FnMut(Lent<B>, Span<B>) -> Released<B>,
    ) {
        for seat in &mut self.seats {
            *seat = match replace(seat, Seat::Empty) {
                Seat::Lent(OnLoan {
                    lent,
                    span,
                    first,
                    word,
                }) => Seat::Held(Laid {
                    handle: arena.reclaim(proof(lent, span)),
                    first,
                    word,
                }),
                kept => kept,
            };
        }
    }
}

/// Queue `Q` detached after its completion was taken: its ENABLE and VALID
/// read clear. Made only by [`detach_after_completion`].
struct Detached<Q: TxQueue> {
    _queue: PhantomData<fn() -> Q>,
}

/// Detach queue `Q` after its completion was taken.
fn detach_after_completion<Q: TxQueue, M: MacPlacement>(
    mac: &mut WifiMacHal<'_, M>,
) -> Result<Detached<Q>, MacTxDetachStuck> {
    mac.registers().detach_completed_mac_tx(Q::INDEX)?;
    Ok(Detached {
        _queue: PhantomData,
    })
}

/// The release of a buffer `lent` on queue `Q`'s chain, which `detached`
/// proves detached. This module's two callers pass a buffer lent on that
/// chain, once a lending: the chain's busy right, or the queue device's
/// state.
fn released_after_detach<Q: TxQueue, B: Brand>(
    detached: &Detached<Q>,
    lent: Lent<B>,
    span: Span<B>,
) -> Released<B> {
    let Detached { .. } = detached;
    #[expect(
        unsafe_code,
        reason = "the transmit chain's release proof after its detach"
    )]
    // SAFETY: the completion of queue `Q` was taken and its detach read
    // ENABLE and VALID clear (`detached`), after which the MAC wrote nothing
    // into the chain it held and read nothing of it
    // (`HW_WIFIMAC_TX_DETACH_RELEASES_20261218`). `lent` lay on that chain
    // and is released once: the two callers' own state says so (the chain's
    // busy right taken by value; the queue device's state written `Free` in
    // the same transition). Not held by a type: that the lending is of this
    // opening of the MAC (the proof of "down" the opening takes, step 13).
    // The MAC only reads a transmit buffer: its bytes are the CPU's as they
    // were lent, over the handle's own span.
    unsafe {
        Released::assume(lent, span)
    }
}

/// Lay the frame `mpdu` out in `handle`'s buffer of `arena`: the entry
/// before it, the MIC and FCS room after it zeroed.
fn lay<B: Brand<Window = DmaWindow>, const SIZE: usize, const BYTES: usize>(
    arena: &Arena<B, BYTES>,
    mut handle: Handle<B>,
    mpdu: TxMpdu,
    entry: TxEntry,
    capacity: TxCapacity,
) -> Result<Laid<B, SIZE>, (TxHoldRefused, Handle<B>)> {
    let Some(entry_at) = mpdu.at.checked_sub(TX_ENTRY_BYTES) else {
        return Err((TxHoldRefused::NoEntryRoom, handle));
    };
    let start = handle.span().start();
    let laid = match arena.bytes_mut(&mut handle).get_mut(entry_at..) {
        Some(buffer) => TxFrame::lay_out(
            buffer,
            mpdu.length,
            mpdu.hardware_mic_length,
            entry,
            capacity,
        ),
        None => Err(TxFrameRefused::BufferTooSmall),
    };
    let frame = match laid {
        Ok(frame) => frame,
        Err(refused) => return Err((TxHoldRefused::Frame(refused), handle)),
    };
    // The frame was laid out from `entry_at`, so that byte is the
    // buffer's: an index past it would have left no room to lay out.
    let Some(first) = start
        .checked_add(entry_at)
        .and_then(|first| Index::<SIZE>::new(first).ok())
    else {
        return Err((TxHoldRefused::Frame(TxFrameRefused::BufferTooSmall), handle));
    };
    let Some(word) = tx_owned_word(frame.descriptor_capacity(), frame.transfer_length()) else {
        return Err((TxHoldRefused::Capacity, handle));
    };
    Ok(Laid {
        handle,
        first,
        word,
    })
}
