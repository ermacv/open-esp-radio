//! The custody of buffers the hardware reads or writes (`CLAUDE.md`, "DMA
//! memory").
//!
//! An arena is one brand's one place: `COUNT` buffers of `SIZE` bytes in the
//! DMA window, declared once by [`arena!`](crate::arena!) in a
//! [`placed`](crate::placed) static. Custody is a value:
//!
//! - a [`Handle`] is the CPU's: it gives the buffer's CPU bytes and nothing
//!   else;
//! - [`Arena::lend`] takes the handle and answers data: the buffer's address
//!   for the hardware and its [`BufferIndex`], which gives no bytes and is no
//!   right: no receipt of the lending rests anywhere;
//! - only a [`Released`], the claim that the hardware no longer reads or
//!   writes the buffer, gives a handle back ([`Arena::reclaim`]). Its one
//!   constructor, [`Released::assume`], is `unsafe` and made from the index
//!   and the span: each kind of release is one HAL atom that observed it,
//!   cites its stand record and spends its observation by value.
//!
//! The CPU's bytes of a buffer are the [`Span`] its handle holds: the
//! release's (where the hardware's unit begins and how long it is) or, for a
//! fresh handle, the whole buffer from the brand's floor. No span
//! begins below the floor (`FLOOR`, 64 for receive: the metadata's fixed
//! prefix and tail, which the hardware shares, never lie under a slice). What
//! lies below the floor of a held buffer is copied out by volatile reads
//! ([`Arena::floor`]), and the HAL reads its fields from the copy through its
//! generated layouts.
//!
//! A dropped [`Handle`], or a lent buffer whose index nobody keeps, leaves
//! its buffer out of the arena for good: the owners keep theirs. Nothing here is a pool: which buffer goes
//! where, spares and pressure are the owners'. Handles that wait for their next owner, whoever that is,
//! rest in a [`HandleSet`], and one lent to another owner finds its way there by itself ([`Loan`]).
//!
//! A buffer that the hardware only reads is not lent: it stays its holder's, all of it above the
//! floor, as a [`Whole`], and the hardware is told where it lies ([`Arena::read_at`]).

mod at_rest;
#[cfg(any(test, feature = "test-support"))]
mod device;
mod loan;
mod whole;

pub use at_rest::HandleSet;
#[cfg(any(test, feature = "test-support"))]
pub use device::{Device, Refused};
pub use loan::{Beyond, Held, Home, Loan};
pub use whole::{Keeps, Whole};

use core::{cell::UnsafeCell, marker::PhantomData};

use oer_portable_memory_placement::{Placed, Right};
use oer_portable_values_bounded::bits::U16;

use crate::{
    dma_address::{DmaLayout, DmaRef, DmaWindow, DmaWindowAddress},
    placed::DmaStatic,
};

/// The most buffers an arena has. With a buffer's at most 65 535 bytes, the
/// place stays below 2^24 bytes ([`geometry_refusal`]) and a buffer's index
/// fits `u16`.
pub const MAX_BUFFERS: usize = 192;

/// The brand of one arena: a type with one place, declared with it by
/// [`arena!`](crate::arena!). A handle of one brand fits no other arena.
///
/// An arena is made only of a place whose type names the brand, for the one
/// right that the brand names ([`Arena::claim`]): so a brand has one arena,
/// whoever writes it.
/// Its geometry is checked against its place where the arena is made.
pub trait Brand: Sized + 'static {
    /// The window the place lies in.
    type Window: DmaWindow;
    /// The buffers.
    const COUNT: usize;
    /// Each buffer's bytes.
    const SIZE: usize;
    /// The offset below which no span of a buffer begins.
    const FLOOR: usize;
    /// The brand's place: `COUNT` buffers of `SIZE` bytes.
    type Place: DmaLayout<Window = Self::Window> + 'static;
    /// The right that opens the place.
    type Right: Placed;
    /// The static that holds the brand's one place, for its arena to claim.
    const PLACE: &'static DmaStatic<Self::Right, Self::Place>;
}

/// What is wrong with `B`'s geometry and its place of `BYTES` bytes, if
/// anything: checked when [`arena!`](crate::arena!) declares the brand and
/// again where an arena is built. At most `MAX_BUFFERS` buffers of at most
/// 65 535 bytes make a place below 2^24 bytes, which fits the DMA address
/// width.
#[doc(hidden)]
pub const fn geometry_refusal<B: Brand, const BYTES: usize>() -> Option<&'static str> {
    let Some(place) = B::COUNT.checked_mul(B::SIZE) else {
        return Some("an arena's place is COUNT buffers of SIZE bytes");
    };
    if B::COUNT == 0 || B::COUNT > MAX_BUFFERS {
        Some("an arena has 1 to MAX_BUFFERS buffers")
    } else if place != BYTES {
        Some("an arena's place is COUNT buffers of SIZE bytes")
    } else if B::SIZE > u16::MAX as usize || B::SIZE % 4 != 0 {
        Some("a buffer is at most 65 535 bytes, in words")
    } else if B::FLOOR >= B::SIZE {
        Some("a buffer has bytes above its floor")
    } else {
        None
    }
}

/// The place of a brand's buffers: `BYTES = COUNT × SIZE` bytes, all zero at
/// the start, which never move. Its address is the placement's fact.
#[derive(bytemuck::Zeroable)]
#[zeroable(bound = "")]
#[repr(C, align(4))]
pub struct ArenaPlace<B: Brand, const BYTES: usize> {
    bytes: UnsafeCell<[u8; BYTES]>,
    /// Who has each buffer, for a test's model of the hardware.
    #[cfg(any(test, feature = "test-support"))]
    holders: device::Holders,
    brand: PhantomData<fn() -> B>,
}

#[expect(unsafe_code, reason = "the place's bytes are reached only by custody")]
// SAFETY: the place gives no access of its own. Its bytes are reached only
// through an `Arena` built once from the place's one `&'static mut`, and a
// buffer's bytes only through the one `Handle` of its index (neither `Copy`
// nor `Clone`, made only by this module), shared for a `&Handle` and unique
// for a `&mut Handle`; a lent buffer has no handle, nor has one at rest, whose
// bit in a `HandleSet` is the handle that was put there and is made one again by
// whoever cleared it, with what was done before the put done for the taker.
unsafe impl<B: Brand, const BYTES: usize> Sync for ArenaPlace<B, BYTES> {}

impl<B: Brand, const BYTES: usize> DmaLayout for ArenaPlace<B, BYTES> {
    type Window = B::Window;
}

/// The slices of a place. They are this module's alone: a place says of itself neither that it is
/// the brand's one nor that a handle is of it. What pairs the two is an [`Arena`], whose place is
/// the claimed one, and a [`Loan`], which an arena alone makes. On any other place of the brand's
/// type, which safe code can make, they would give bytes that no handle holds.
impl<B: Brand, const BYTES: usize> ArenaPlace<B, BYTES> {
    /// The CPU's bytes of a held buffer: its handle's span, or all above the floor.
    #[optimize(speed)] fn bytes<'h>(&'static self, held: &'h impl Custody<B>) -> &'h [u8] {
        let (index, span) = held.custody();
        let start = self.cpu_start(index, span);
        #[expect(unsafe_code, reason = "a held buffer's CPU bytes")]
        // SAFETY: `self` is the brand's one place, which its arena claimed
        // (`Arena::claim`, `Loan::of`, `Whole::of`). `held` is the one custody of its
        // buffer (`Custody`: a `Handle`, or the `Whole` it was made). While one
        // exists the hardware writes no byte of its span: what it may
        // still write after a release lies outside (`Released::assume`,
        // `Quiet::assume`) and is read by `Floor` alone. The span lies in
        // buffer `index < COUNT` (`Span`: `FLOOR <= start <= end <= SIZE`),
        // inside the place (`claim`'s geometry), which is `'static`. The
        // slice lives while `held` is borrowed shared, so no `&mut` of the
        // same bytes exists meanwhile.
        unsafe {
            core::slice::from_raw_parts(start, span.len())
        }
    }

    /// [`Self::bytes`], to write.
    #[optimize(speed)] fn bytes_mut<'h>(&'static self, held: &'h mut impl Custody<B>) -> &'h mut [u8] {
        let (index, span) = held.custody();
        let start = self.cpu_start(index, span);
        #[expect(unsafe_code, reason = "a held buffer's CPU bytes")]
        // SAFETY: as `bytes`; the slice lives while `held` is borrowed
        // unique, so no other slice of the same bytes exists meanwhile.
        unsafe {
            core::slice::from_raw_parts_mut(start, span.len())
        }
    }

    #[optimize(speed)] fn cpu_start(&self, index: u16, span: Span<B>) -> *mut u8 {
        let offset = (buffer_offset::<B>(index) as usize).wrapping_add(usize::from(span.start));
        self.bytes.get().cast::<u8>().wrapping_add(offset)
    }
}

/// One brand's arena: its place and the place's address, two words.
pub struct Arena<B: Brand, const BYTES: usize> {
    place: &'static ArenaPlace<B, BYTES>,
    at: DmaRef<ArenaPlace<B, BYTES>>,
}

impl<B: Brand, const BYTES: usize> Clone for Arena<B, BYTES> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<B: Brand, const BYTES: usize> Copy for Arena<B, BYTES> {}

impl<B, const BYTES: usize> Arena<B, BYTES>
where
    B: Brand<Place = ArenaPlace<B, BYTES>>,
{
    /// The arena of the brand's own place and its fresh handles, for the brand's right. The
    /// arena is made from no other place.
    pub fn claim(right: Right<B::Right>) -> (Self, Fresh<B>) {
        const {
            if let Some(refusal) = geometry_refusal::<B, BYTES>() {
                panic!("{}", refusal);
            }
        }
        // Shared from the claim on: the hardware writes the place.
        let (place, at) = B::PLACE.share(right).into_parts();
        let place = place.into_ref();
        (Self { place, at }, Fresh::new())
    }

    /// [`Self::claim`], for a test that says where its hardware finds the place: apart from what
    /// else it places, so that an address of the one is none of the other.
    #[cfg(any(test, feature = "test-support"))]
    pub fn claim_at(right: Right<B::Right>, at: u32) -> (Self, Fresh<B>) {
        let (Self { place, at: _ }, fresh) = Self::claim(right);
        let at = DmaRef::within_placed(at);
        (Self { place, at }, fresh)
    }
}

impl<B: Brand, const BYTES: usize> Arena<B, BYTES> {
    /// The CPU's bytes of a held buffer: its handle's span.
    #[optimize(speed)] pub fn bytes<'h>(&self, handle: &'h Handle<B>) -> &'h [u8] {
        self.place.bytes(handle)
    }

    /// The CPU's bytes of a held buffer, to write: its handle's span.
    pub fn bytes_mut<'h>(&self, handle: &'h mut Handle<B>) -> &'h mut [u8] {
        self.place.bytes_mut(handle)
    }

    /// Hold a buffer whole: all of its bytes above the floor are its holder's.
    pub const fn whole(&self, handle: Handle<B>) -> Whole<B, BYTES> {
        Whole::of(self.place, handle)
    }

    /// Where the hardware reads a buffer that is held whole: its first byte above the floor. The
    /// buffer stays its holder's, who writes nothing in it while the hardware reads.
    #[optimize(speed)] pub const fn read_at(&self, whole: &Whole<B, BYTES>) -> DmaWindowAddress<B::Window> {
        let floor = Span::<B>::FULL.start as u32;
        // Inside the buffer: the floor is below its size (`geometry_refusal`).
        self.at
            .byte_within(buffer_offset::<B>(whole.index()).wrapping_add(floor))
    }

    /// Hold a buffer by an owner that brings the handle to rest in its home, `H`, as it is let go.
    pub const fn hold<H: Home<Brand = B>>(&self, handle: Handle<B>) -> Held<H> {
        Held { handle }
    }

    /// The bytes of a buffer held so.
    #[optimize(speed)] pub fn held_bytes<'h, H: Home<Brand = B>>(&self, held: &'h Held<H>) -> &'h [u8] {
        self.place.bytes(&held.handle)
    }

    /// Lend a held buffer to whoever takes its bytes and lets them go in its own time: its drop
    /// brings the handle to rest in its home, `H`, and says so.
    #[optimize(speed)] pub const fn loan<H: Home<Brand = B>>(&self, held: Held<H>) -> Loan<H, BYTES> {
        Loan::of(self.place, held)
    }

    /// Lend a held buffer to the hardware: the handle goes, and the buffer's
    /// address (its first byte, below the floor included) is the HAL's to
    /// publish.
    #[optimize(speed)] pub fn lend(&self, handle: Handle<B>) -> (BufferIndex<B>, DmaWindowAddress<B::Window>) {
        let offset = buffer_offset::<B>(handle.index);
        #[cfg(any(test, feature = "test-support"))]
        self.place.holders.lend(handle.index);
        (
            BufferIndex {
                index: handle.index,
                brand: PhantomData,
            },
            self.at.byte_within(offset),
        )
    }

    /// The handle of a released buffer, with the release's span.
    pub fn reclaim(&self, released: Released<B>) -> Handle<B> {
        #[cfg(any(test, feature = "test-support"))]
        self.place.holders.reclaim(released.index);
        Handle {
            index: released.index,
            span: released.span,
        }
    }

    /// The bytes below the floor of a held buffer, which the hardware shares
    /// (a receive unit's header, or a chain continuation's first bytes): a
    /// view whose one operation copies them out. A lent buffer has no
    /// handle, so the floor of memory the hardware owns cannot be asked for.
    #[optimize(speed)] pub fn floor<'h>(&self, handle: &'h Handle<B>) -> Floor<'h, B, BYTES> {
        Floor {
            place: self.place,
            index: handle.index,
            handle: PhantomData,
        }
    }

    /// `f` gets the `Handle` of a lent buffer whose span the hardware does not
    /// touch while `quiet` lives, by shared reference, for the call: its bytes
    /// can be read, and its floor through [`Floor`], where the hardware may
    /// still write; nothing can be written or moved. The buffer stays lent;
    /// nothing changes owner.
    pub fn inspect<R>(&self, quiet: &Quiet<'_, B>, f: impl FnOnce(&Handle<B>) -> R) -> R {
        let handle = Handle {
            index: quiet.index.index,
            span: quiet.span,
        };
        #[cfg(any(test, feature = "test-support"))]
        self.place.holders.reads(handle.index);
        let read = f(&handle);
        #[cfg(any(test, feature = "test-support"))]
        self.place.holders.read(handle.index);
        read
    }

    /// The hardware's way to the buffers lent to it, for a test's model of the hardware.
    #[cfg(any(test, feature = "test-support"))]
    pub const fn device(&self) -> Device<B, BYTES> {
        Device::of(*self)
    }
}

/// The floor of one held buffer ([`Arena::floor`]), for as long as its
/// handle is borrowed.
pub struct Floor<'h, B: Brand, const BYTES: usize> {
    place: &'static ArenaPlace<B, BYTES>,
    index: u16,
    handle: PhantomData<&'h Handle<B>>,
}

impl<B: Brand, const BYTES: usize> Floor<'_, B, BYTES> {
    /// The buffer's first `N` bytes, all below the floor and what of them lies above it, copied out by
    /// volatile reads of whole words, as the hardware writes them: no reference to them is made, so a
    /// write of the hardware in progress (the receive header's late bytes) is no data race of a slice.
    pub fn copy<const N: usize>(&self) -> [u8; N] {
        const {
            if N < B::FLOOR || N > B::SIZE {
                panic!(
                    "a floor's copy is the brand's floor at the least, and its buffer at the most"
                )
            }
            if !N.is_multiple_of(4) {
                panic!("a floor's copy is whole words");
            }
        };
        #[expect(
            clippy::cast_ptr_alignment,
            reason = "a place is aligned to a word, and a buffer's size is whole words"
        )]
        let first = self
            .place
            .bytes
            .get()
            .cast::<u8>()
            .wrapping_add(buffer_offset::<B>(self.index) as usize)
            .cast::<u32>();
        let mut copy = [0_u8; N];
        let mut rest = copy.as_mut_slice();
        let mut from = first;
        while let Some((word, behind)) = rest.split_first_chunk_mut::<4>() {
            #[expect(unsafe_code, reason = "a held buffer's floor, copied out")]
            // SAFETY: the buffer `index < COUNT` is held by the handle this
            // view borrows (`Arena::floor`); a lent buffer has no handle. Its
            // first `N <= SIZE` bytes, whole words, lie inside it, inside the place
            // (`claim`'s geometry), which is `'static`. The place is aligned to a
            // word and a buffer's size is whole words (`Brand`'s check), so each
            // word is aligned. A volatile read makes
            // no reference to the bytes: below the floor the hardware may still write
            // them, and above it no `&mut` of them lives, for the handle is borrowed shared.
            let value = unsafe { core::ptr::read_volatile(from) };
            // The window's hardware and every hart beside it are little-endian.
            *word = value.to_le_bytes();
            rest = behind;
            from = from.wrapping_add(1);
        }
        copy
    }
}

/// Buffer `index`'s first byte in the place: `index < COUNT`, so below
/// `COUNT × SIZE`, which fits `u32` (`Arena::new`).
#[optimize(speed)] const fn buffer_offset<B: Brand>(index: u16) -> u32 {
    (index as u32).wrapping_mul(Span::<B>::FULL.end as u32)
}

/// `number` in 16 bits, which hold a place in a buffer and a buffer's index: no brand's size and
/// no brand's count is larger (`geometry_refusal`).
const fn halfword(number: usize) -> u16 {
    U16::<16>::field_usize::<0>(number).get()
}

/// The CPU's custody of one buffer: its index and the span of its CPU bytes,
/// two words. Neither `Copy` nor `Clone`; made only by this module.
///
/// It has no way home: let go, its buffer is out of the arena until the installation is made anew, and
/// nothing says so at run time. So whoever keeps one gives it on by value on every way out, or keeps a
/// [`Held`] of it, which goes home by itself.
///
/// ```compile_fail
/// #![deny(unused_must_use)]
/// # use oer_portable_memory_dma::arena::{Arena, Brand, Released};
/// fn forgets<B: Brand, const BYTES: usize>(arena: &Arena<B, BYTES>, released: Released<B>) {
///     arena.reclaim(released);
/// }
/// ```
#[must_use = "a buffer whose handle is let go is out of its arena for good"]
pub struct Handle<B: Brand> {
    index: u16,
    span: Span<B>,
}

impl<B: Brand> Handle<B> {
    /// The span of the buffer's CPU bytes.
    pub const fn span(&self) -> Span<B> {
        self.span
    }

    /// Hold no more than the first `octets` of the buffer's CPU bytes: a frame shorter than what
    /// the hardware wrote.
    ///
    /// # Errors
    ///
    /// [`Beyond`]: there are fewer bytes than that; nothing changed.
    #[optimize(speed)] pub fn keep(&mut self, octets: usize) -> Result<(), Beyond> {
        let within = Span::new(self.span.start(), octets).filter(|kept| kept.end <= self.span.end);
        self.span = within.ok_or(Beyond)?;
        Ok(())
    }

    fn full(index: u16) -> Self {
        Self {
            index,
            span: Span::FULL,
        }
    }

    /// The handle, out of an owner that is being dropped and uses it no more: a destructor cannot
    /// give it by value.
    #[optimize(speed)] fn passed_on(&mut self) -> Self {
        Self {
            index: self.index,
            span: self.span,
        }
    }
}

/// What gives a buffer's bytes: its one custody, of which buffer and which bytes. It is this
/// module's alone, so nothing else says that it is one.
trait Custody<B: Brand> {
    fn custody(&self) -> (u16, Span<B>);
}

impl<B: Brand> Custody<B> for Handle<B> {
    #[optimize(speed)] fn custody(&self) -> (u16, Span<B>) {
        (self.index, self.span)
    }
}

/// Which buffer of `B` a lending lent: data, no right. It gives no bytes;
/// the HAL keeps it beside what it published, and the one release of the
/// lending ([`Released::assume`]) is made from it by the atom that observed
/// the hardware let the buffer go.
pub struct BufferIndex<B: Brand> {
    index: u16,
    brand: PhantomData<fn() -> B>,
}

impl<B: Brand> Clone for BufferIndex<B> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<B: Brand> Copy for BufferIndex<B> {}

impl<B: Brand> PartialEq for BufferIndex<B> {
    fn eq(&self, other: &Self) -> bool {
        self.index == other.index
    }
}

impl<B: Brand> Eq for BufferIndex<B> {}

/// The bytes `[start, end)` of a buffer of `B`, with `FLOOR <= start <= end
/// <= SIZE`.
pub struct Span<B: Brand> {
    start: u16,
    end: u16,
    brand: PhantomData<fn() -> B>,
}

impl<B: Brand> Clone for Span<B> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<B: Brand> Copy for Span<B> {}

impl<B: Brand> PartialEq for Span<B> {
    fn eq(&self, other: &Self) -> bool {
        (self.start, self.end) == (other.start, other.end)
    }
}

impl<B: Brand> Eq for Span<B> {}

impl<B: Brand> core::fmt::Debug for Span<B> {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter
            .debug_tuple("Span")
            .field(&self.start)
            .field(&self.end)
            .finish()
    }
}

impl<B: Brand> Span<B> {
    /// The whole buffer from the floor.
    pub const FULL: Self = Self {
        start: halfword(B::FLOOR),
        end: halfword(B::SIZE),
        brand: PhantomData,
    };

    /// The `len` bytes from `start`, if they lie between the floor and the
    /// buffer's end: where the hardware reported its unit is checked here.
    #[optimize(speed)] pub const fn new(start: usize, len: usize) -> Option<Self> {
        let Some(end) = start.checked_add(len) else {
            return None;
        };
        if start >= B::FLOOR && end <= B::SIZE {
            Some(Self {
                start: halfword(start),
                end: halfword(end),
                brand: PhantomData,
            })
        } else {
            None
        }
    }

    /// The `LEN` bytes from `START`, a span of constants: refused at build
    /// time where [`Span::new`] would refuse it at run time.
    pub const fn fixed<const START: usize, const LEN: usize>() -> Self {
        const {
            match Self::new(START, LEN) {
                Some(span) => span,
                None => panic!("a span lies between the brand's floor and its buffer's end"),
            }
        }
    }

    /// The span without its first `by` bytes, if it has as many.
    fn after(self, by: usize) -> Option<Self> {
        let left = self.len().checked_sub(by)?;
        Self::new(self.start().checked_add(by)?, left)
    }

    /// The offset of the span's first byte in its buffer.
    pub const fn start(self) -> usize {
        self.start as usize
    }

    /// The span's bytes.
    #[optimize(speed)] pub const fn len(self) -> usize {
        self.end.wrapping_sub(self.start) as usize
    }

    /// Whether the span has no bytes.
    pub const fn is_empty(self) -> bool {
        self.start == self.end
    }
}

/// The claim that the hardware no longer reads or writes a lent buffer, with
/// the span of the unit it wrote there.
pub struct Released<B: Brand> {
    index: u16,
    span: Span<B>,
}

impl<B: Brand> Released<B> {
    /// The release of the buffer `index`, its CPU bytes `span`.
    ///
    /// # Safety
    ///
    /// The buffer `index` names is lent, and the hardware no longer reads or
    /// writes it and will not until it is lent again: an observation of the
    /// one HAL atom that made it, citing its stand record. The bytes the
    /// hardware may still write after that observation lie outside `span`.
    /// No other release of this lending was made: the index is data, so the
    /// caller's own state says the lending is released once.
    #[expect(unsafe_code, reason = "a release proof is a claim about the hardware")]
    pub unsafe fn assume(index: BufferIndex<B>, span: Span<B>) -> Self {
        Self {
            index: index.index,
            span,
        }
    }
}

/// A borrowed release: the claim that the hardware does not touch the span of
/// what it wrote in one lent buffer while this lives.
/// Read through [`Arena::inspect`]; the buffer stays lent.
pub struct Quiet<'q, B: Brand> {
    index: &'q BufferIndex<B>,
    span: Span<B>,
}

impl<'q, B: Brand> Quiet<'q, B> {
    /// The borrowed release of the lent buffer `index`, for as long as the
    /// borrow lives.
    ///
    /// # Safety
    ///
    /// The buffer `index` names is lent, and no [`Handle`] and no
    /// [`Released`] of it exists until the returned value is dropped: what
    /// [`Arena::inspect`] lends is then its one handle. Until then the
    /// hardware neither reads nor writes the bytes of `span`, which lie inside
    /// what it wrote; the bytes it may still write lie outside `span`, and only
    /// [`Floor`] reads them. The HAL atom that observed this calls it, citing its stand
    /// record, as for [`Released::assume`].
    #[expect(unsafe_code, reason = "the borrowed release proof's one constructor")]
    pub const unsafe fn assume(index: &'q BufferIndex<B>, span: Span<B>) -> Self {
        Self { index, span }
    }
}

/// The fresh handles of a new arena, none given yet: every one of the brand's buffers.
#[must_use = "a buffer without its handle is nobody's"]
pub struct Fresh<B: Brand> {
    brand: PhantomData<fn() -> B>,
}

impl<B: Brand> Fresh<B> {
    const fn new() -> Self {
        Self { brand: PhantomData }
    }

    /// The first `N` handles, and the others.
    ///
    /// ```no_run
    /// # use oer_portable_memory_dma::{DmaWindow, arena::*, placed::DmaStatic};
    /// # use oer_portable_memory_placement::{Program, Right};
    /// # pub struct Window;
    /// # impl DmaWindow for Window {
    /// #     const RANGE: core::ops::Range<u32> = 0x4000_0000..0x4010_0000;
    /// # }
    /// # macro_rules! place {
    /// #     (static $name:ident: $ty:ty = zeroed in $section:literal, for $right:ty;) => {
    /// #         // SAFETY: the example publishes no address to any hardware.
    /// #         static $name: DmaStatic<$right, $ty> = unsafe { DmaStatic::placed() };
    /// #     };
    /// # }
    /// oer_portable_memory_dma::arena! {
    ///     pub Rx: window Window, count 4, size 64, floor 8,
    ///         placed by place in ".dma.bss.rx", for Program;
    /// }
    /// fn ring(fresh: Fresh<Rx>) -> [Handle<Rx>; 4] {
    ///     fresh.first().0
    /// }
    /// # let _ = ring as fn(_) -> _;
    /// ```
    ///
    /// An arena of fewer does not build:
    ///
    /// ```compile_fail,E0080
    /// # use oer_portable_memory_dma::{DmaWindow, arena::*, placed::DmaStatic};
    /// # use oer_portable_memory_placement::{Program, Right};
    /// # pub struct Window;
    /// # impl DmaWindow for Window {
    /// #     const RANGE: core::ops::Range<u32> = 0x4000_0000..0x4010_0000;
    /// # }
    /// # macro_rules! place {
    /// #     (static $name:ident: $ty:ty = zeroed in $section:literal, for $right:ty;) => {
    /// #         // SAFETY: the example publishes no address to any hardware.
    /// #         static $name: DmaStatic<$right, $ty> = unsafe { DmaStatic::placed() };
    /// #     };
    /// # }
    /// oer_portable_memory_dma::arena! {
    ///     pub Rx: window Window, count 4, size 64, floor 8,
    ///         placed by place in ".dma.bss.rx", for Program;
    /// }
    /// fn ring(fresh: Fresh<Rx>) -> [Handle<Rx>; 5] {
    ///     fresh.first().0
    /// }
    /// # let _ = ring as fn(_) -> _;
    /// ```
    pub fn first<const N: usize>(self) -> ([Handle<B>; N], FreshLeft<B>) {
        const {
            if N > B::COUNT {
                panic!("the arena has fewer buffers");
            }
        }
        // `N` is no more than the brand's count, whose every index is a `u16`.
        let first = core::array::from_fn(|at| Handle::full(halfword(at)));
        let left = FreshLeft {
            next: halfword(N),
            brand: PhantomData,
        };
        (first, left)
    }

    /// The first `N` handles, the `M` behind them, and the others.
    pub fn first_two<const N: usize, const M: usize>(
        self,
    ) -> ([Handle<B>; N], [Handle<B>; M], FreshLeft<B>) {
        const {
            match N.checked_add(M) {
                Some(both) if both <= B::COUNT => {}
                Some(_) | None => panic!("the arena has fewer buffers"),
            }
        }
        // `N` and `M` together are no more than the brand's count, whose every index is a `u16`.
        let first = core::array::from_fn(|at| Handle::full(halfword(at)));
        let second = core::array::from_fn(|at| Handle::full(halfword(N.wrapping_add(at))));
        let left = FreshLeft {
            next: halfword(N.wrapping_add(M)),
            brand: PhantomData,
        };
        (first, second, left)
    }
}

impl<B: Brand> IntoIterator for Fresh<B> {
    type Item = Handle<B>;
    type IntoIter = FreshLeft<B>;

    fn into_iter(self) -> FreshLeft<B> {
        let ([], all) = self.first::<0>();
        all
    }
}

/// The fresh handles that are not given yet, each once, in index order.
#[must_use = "a buffer without its handle is nobody's"]
pub struct FreshLeft<B: Brand> {
    next: u16,
    brand: PhantomData<fn() -> B>,
}

impl<B: Brand> Iterator for FreshLeft<B> {
    type Item = Handle<B>;

    fn next(&mut self) -> Option<Handle<B>> {
        if usize::from(self.next) >= B::COUNT {
            return None;
        }
        let handle = Handle::full(self.next);
        self.next = self.next.wrapping_add(1);
        Some(handle)
    }
}

/// Declares an arena's brand together with its one place, placed by the
/// macro that names the section, the right that opens it, and the one way to
/// take that place.
///
/// ```ignore
/// oer_portable_memory_dma::arena! {
///     /// The receive buffers.
///     pub RxBuffers: window Esp32s31DmaWindow, count 48, size 1664,
///         floor 64, placed by oer_soc_espressif_esp32s31_hal::dma_static
///         in block "wifi_rx", for OfRxBuffers;
/// }
/// ```
///
/// The place's static lies in an anonymous constant: nothing names it but
/// [`Brand::PLACE`], and an arena is made only by [`Arena::claim`] from it. A
/// second static of the place's type is inert.
#[macro_export]
macro_rules! arena {
    (
        $(#[$meta:meta])*
        $vis:vis $name:ident: window $window:ty, count $count:expr, size $size:literal,
            floor $floor:literal,
            placed by $($place:ident)::+ in $section:literal, for $right:ty;
    ) => {
        $crate::arena! {
            @at ($section)
            $(#[$meta])*
            $vis $name: window $window, count $count, size $size, floor $floor,
                placed by $($place)::+, for $right;
        }
    };
    (
        $(#[$meta:meta])*
        $vis:vis $name:ident: window $window:ty, count $count:expr, size $size:literal,
            floor $floor:literal,
            placed by $($place:ident)::+ in block $block:literal, for $right:ty;
    ) => {
        $crate::arena! {
            @at (block $block)
            $(#[$meta])*
            $vis $name: window $window, count $count, size $size, floor $floor,
                placed by $($place)::+, for $right;
        }
    };
    (
        @at ($($at:tt)+)
        $(#[$meta:meta])*
        $vis:vis $name:ident: window $window:ty, count $count:expr, size $size:literal,
            floor $floor:literal,
            placed by $($place:ident)::+, for $right:ty;
    ) => {
        $(#[$meta])*
        $vis enum $name {}

        const _: () = {
            $($place)::+! {
                static PLACE: $crate::arena::ArenaPlace<$name, { $count * $size }> =
                    zeroed in $($at)+, for $right;
            }

            impl $crate::arena::Brand for $name {
                type Window = $window;
                const COUNT: usize = $count;
                const SIZE: usize = $size;
                const FLOOR: usize = $floor;

                type Place = $crate::arena::ArenaPlace<$name, { $count * $size }>;
                type Right = $right;
                const PLACE: &'static $crate::placed::DmaStatic<Self::Right, Self::Place> = &PLACE;
            }

            const _: () = if let Some(refusal) =
                $crate::arena::geometry_refusal::<$name, { $count * $size }>()
            {
                panic!("{}", refusal)
            };
        };
    };
}

#[cfg(test)]
mod tests;
