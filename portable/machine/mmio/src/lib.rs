//! The one volatile register-access core under the generated register code.
//!
//! The register generator renders typed register blocks that hold a
//! [`Block`] (or the [`Part`]s of one) and call only its word-checked reads
//! and writes; the generated code contains no `unsafe`. Everything a
//! volatile access needs to be sound is decided here:
//!
//! - **Which words a block has.** A block's authority is the list of its
//!   declared words ([`Registers`]), not the address range they span: two
//!   blocks whose ranges interleave, or a radio view of a platform block
//!   whose other words another owner writes, each reach only their own
//!   words. Every read and write names its word as a const generic, checked
//!   against the list when it is monomorphized; a runtime array index is an
//!   [`Index`] (`oer-portable-values-bounded`), made only by a checked constructor.
//! - **Where a block lives.** A block of device registers is made only by
//!   [`assume_owned`], the one `unsafe` promise a chip's PAC root makes, for
//!   the whole set of blocks it owns at once ([`Claim`]: a block or a tuple of
//!   claims). The PAC asserts at compile time that the claimed blocks list
//!   disjoint words ([`check::disjoint_blocks`]). [`Block::host`] places a
//!   block in host memory instead, for tests of the rendered accessors.
//! - **Who may write a word.** [`Block::divide`] makes a block into the two to
//!   four [`Part`]s that its type says ([`Divided`]). Their owned word lists
//!   ([`Words`]) are disjoint, again at compile time; a part writes only its
//!   owned words and also reads the words it observes. Parts may share a
//!   write-trigger word, each storing only its own bits ([`Words::TRIGGERS`],
//!   [`Part::write_trigger`]). [`Block::join`] takes every part and gives the
//!   block back.
//! - **Who may only read.** [`Block::into_reader`] gives up every write for a
//!   `Copy` [`Reader`] of the listed words.
//! - **Who may share a block.** A block whose words list [`SharedRegisters`]
//!   (the generator's shared blocks: side-effect-free reads, write-trigger
//!   strobes and one-field registers stored whole) is written through
//!   `&self` with [`Block::write_shared`]; at an instance ([`At`]) it is
//!   `Sync`, so one owner in a `static` serves every execution context. Its
//!   generated owner may be `Copy` instead, over a [`Copies`]
//!   ([`Block::into_copies`]): each holder has its own value and needs no
//!   static.
//! - **Who may lend a block.** A block whose words list [`LentRegisters`] is
//!   written through `&self` with [`Block::change_lent`], one
//!   read-modify-write of named bits with no code of a caller between the
//!   read and the write. It is not `Sync`, so whoever borrows it is on its
//!   owner's context, and no other write falls between the two. A line so lent that
//!   holds a block in its reset is that block's instance's alone ([`ResetBy`]).
//! - **What a block stands on.** The clocks it asks for are switched by the owners of
//!   other words: such a value shows one running, and the owner says of which
//!   instance it is the proof ([`StandsOn`]). An owner of registers behind a gate has no
//!   access without it ([`Shut`]).
//! - **What orders an access.** A fence is asked of the block whose accesses
//!   it orders ([`Block::order`], [`Fence`]): at an instance it is the
//!   processor's instruction, over a test's hook an entry of its record.
//! - **Field values** are the PAC's own type (`Bits` of the generated
//!   root): a value is cut to a field only there.

#![no_std]

use oer_portable_values_bounded::Index;
#[cfg(test)]
extern crate std;

use core::{cell::Cell, marker::PhantomData, ptr::NonNull};

/// What a fence orders: every access it names before it against every one
/// after it. The instructions and their sources are
/// `oer_portable_machine_riscv`'s.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Fence {
    /// Memory and device accesses before against both after
    /// (`fence iorw, iorw`): a hardware ownership boundary.
    All,
    /// Memory writes before against device writes after (`fence w, o`): what
    /// a device write announces is in memory first.
    MemoryThenDevice,
    /// Device writes before against memory accesses after (`fence o, rw`):
    /// what a device write takes down is down before memory is read.
    DeviceThenMemory,
}

impl Fence {
    /// The processor's instruction; on a host the compiler's fence.
    #[inline(always)]
    fn run(self) {
        match self {
            Self::All => oer_portable_machine_riscv::fence(),
            Self::MemoryThenDevice => oer_portable_machine_riscv::fence_w_o(),
            Self::DeviceThenMemory => oer_portable_machine_riscv::fence_o_rw(),
        }
    }
}

mod sealed {
    use super::Fence;

    pub trait Sharing {}

    /// The address arithmetic of a placement; private to this crate.
    pub trait Sealed {
        /// The read-only handle a [`Reader`](super::Reader) keeps.
        type Reading: Reading;
        /// One read of the word at byte `offset` from the block's base.
        fn load(&self, offset: usize) -> u32;
        /// One write of the word at byte `offset`.
        fn store(&self, offset: usize, value: u32);
        /// One read of the byte register at byte `offset`, zero-extended.
        fn load_byte(&self, offset: usize) -> u32;
        /// One write of the byte register at byte `offset`: `value`'s low
        /// byte.
        fn store_byte(&self, offset: usize, value: u32);
        /// Order the accesses round it.
        #[inline(always)]
        fn order(&self, fence: Fence) {
            fence.run();
        }
        /// A second handle on the same placement, for the parts of a division.
        fn duplicate(&self) -> Self;
        /// The placement as a read-only handle, which it is copied into.
        fn reading(self) -> Self::Reading;
    }

    /// A placement's handle that is copied: a [`Reader`](super::Reader)'s,
    /// which only loads, and a [`Copies`](super::Copies)', which also stores
    /// whole words. Private to this crate.
    pub trait Reading: Copy {
        /// One read of the word at byte `offset` from the block's base.
        fn load(&self, offset: usize) -> u32;
        /// One write of the word at byte `offset`, for a [`Copies`](super::Copies).
        fn store(&self, offset: usize, value: u32);
        /// One read of the byte register at byte `offset`, zero-extended.
        fn load_byte(&self, offset: usize) -> u32;
        /// Order the accesses round it, for a [`Copies`](super::Copies).
        #[inline(always)]
        fn order(&self, fence: Fence) {
            fence.run();
        }
    }

    /// The word lists of the parts of one division; private to this crate.
    pub trait Divides {
        /// The parts, each over the placement `P` of a block of `R`.
        type Parts<P: super::Placement, R: super::Registers>;
        /// Each part's owned, observed and trigger words.
        const WORDS: &'static [super::PartWords];
        /// Each part's owned and observed byte registers.
        const BYTES: &'static [super::PartBytes];
        /// Make the parts over `place`.
        fn parts<P: super::Placement, R: super::Registers>(place: P) -> Self::Parts<P, R>;
        /// The placement the parts lie over: the first part's.
        fn place<P: super::Placement, R: super::Registers>(parts: Self::Parts<P, R>) -> P;
    }

    /// The token only this crate makes: claims are built by
    /// [`assume_owned`](super::assume_owned) alone.
    pub struct Promise(pub(super) ());

    /// A set of device-register blocks made from one promise; private to
    /// this crate.
    pub trait Claimed: Sized {
        /// The blocks, once the caller of `assume_owned` promised them.
        fn claimed(promise: &Promise) -> Self;
    }
}

/// A checked word, used only for the duration of one access. Every caller
/// proves its offset against its authority in an inline const block; array
/// indices are bounded by Index. Placements are sealed and originate in the
/// fixed-register claim or in an extent-checked borrow of host memory, which
/// every handle on that memory comes from.
struct DeviceWord(*mut u32);

#[expect(
    unsafe_code,
    reason = "the two volatile operations on checked register words"
)]
impl DeviceWord {
    #[inline(always)]
    fn load(self) -> u32 {
        // SAFETY: the private callers check this aligned word is one of the
        // register list their Block, Part or Reader is of. An instance's words
        // satisfy assume_owned's device-register promise. A host word lies in
        // the memory that a Block::host of the same list borrowed for the
        // lifetime every handle on it carries, and whose extent it checked
        // against that list: so it does for a block joined from parts of two
        // memories, whose handle is one of the two. The u32s there are
        // initialized. Every handle on that memory is !Send and !Sync, so no
        // access of another thread races this load.
        unsafe { self.0.read_volatile() }
    }

    #[inline(always)]
    fn store(self, value: u32) {
        // SAFETY: the private callers check this aligned word is one of the
        // register list their Block, Part or Copies is of. An instance's words
        // satisfy assume_owned's device-register promise: a store to them is
        // outside Rust memory. A host word is valid for a store as it is for a
        // load (`load`): it lies in the memory that a Block::host of the same
        // list borrowed mutably, and that borrow lasts as long as any handle
        // on the memory. Several handles may reach one host word, a block
        // joined from parts of two memories and a part that stayed among them.
        // That is sound: each is a raw pointer copied from the one borrow, no
        // reference to the memory is made while one lives, any u32 is a valid
        // value, and all of them are !Send and !Sync, so their stores and
        // loads follow one another on one thread.
        unsafe { self.0.write_volatile(value) }
    }
}

/// One byte register: a narrow (8-bit) register the model lays inside a
/// 32-bit word, reached by a byte access of its own, so no other byte of
/// the word is read or written.
struct DeviceByte(*mut u8);

impl DeviceByte {
    /// The byte at byte `offset` of the block whose word at a byte offset
    /// `word` gives: its word's address, and the byte's place in it (the
    /// chip and the host are little-endian).
    #[inline(always)]
    fn at(word: impl FnOnce(usize) -> *mut u32, offset: usize) -> Self {
        Self(word(offset & !3).cast::<u8>().wrapping_add(offset & 3))
    }
}

#[expect(
    unsafe_code,
    reason = "the two volatile operations on checked register bytes"
)]
impl DeviceByte {
    #[inline(always)]
    fn load(self) -> u32 {
        // SAFETY: the private callers check this byte register is one their
        // Block, Part or Reader lists: a byte it holds or observes (`BYTES`,
        // `OWNED_BYTES`, `OBSERVED_BYTES`), or a byte another claimed block
        // holds that it only reads (`OBSERVED_SHARED_BYTES`: a shared block's
        // byte that reads without a side effect), as for a word
        // (`DeviceWord::load`); a byte has no alignment to keep. An instance's bytes
        // satisfy assume_owned's device-register promise, which a read of a
        // shared block's byte keeps: the shared block's stores are whole-byte
        // device writes outside Rust memory. Host bytes lie inside the live
        // borrow of the host words, whose extent covers all three lists.
        u32::from(unsafe { self.0.read_volatile() })
    }

    #[inline(always)]
    fn store(self, value: u32) {
        // SAFETY: the private callers check this byte register is one of the
        // register list their Block or Part is of. It is valid for a store as a
        // word is (`DeviceWord::store`), whoever else reaches it: a shared block's
        // store through `&self` writes a whole byte it lists, as a shared
        // word store does. The value's low byte is the register's whole
        // value.
        unsafe {
            self.0.write_volatile(
                oer_portable_values_bounded::bits::U8::<8>::field_u32::<0>(value).get(),
            )
        }
    }
}

/// Where a register block lives: device registers at an instance's base
/// ([`At`]) or host memory ([`Host`]). Only this crate implements it.
pub trait Placement: sealed::Sealed {}

/// One hardware block of a chip, as a type of its own: the chip declares it
/// beside its base, and what else is one instance's alone (the interrupt
/// source an output of it is wired to) is asked of this type.
///
/// It is a name and gives no access: a block at it is made only by
/// [`assume_owned`].
pub trait Instance {
    /// The address of the block's first word.
    const BASE: usize;
    /// The bytes of the block's window from there.
    const BYTES: usize;
}

/// A place for each instance: the chip's own ([`ChipPlaces`]), or a test's memories. What is generic
/// over it is written once for both.
///
/// It grants nothing: a register block at a place is made by the maker of its [`Placement`] alone,
/// and nobody outside this crate implements that.
pub trait Places {
    /// The placement of the parts of the instance `I`.
    type At<I: Instance>: Placement;
}

/// The chip's own places: each instance at its base.
pub enum ChipPlaces {}

impl Places for ChipPlaces {
    type At<I: Instance> = At<I>;
}

/// An instance whose registers take addresses: `Memory` names the memory it
/// reaches, one an instance.
pub trait Addresses: Instance {
    /// The memory, as the types of its addresses name it.
    type Memory;
}

/// A placement whose registers take addresses in the memory `M`: at an
/// instance its own ([`Addresses::Memory`]), over a test's memory any, which
/// the test names.
///
/// ```
/// use oer_portable_machine_mmio::{Addresses, At, Instance, Reaches};
/// struct Engine;
/// struct Window;
/// impl Instance for Engine { const BASE: usize = 0x2000_0000; const BYTES: usize = 0x1000; }
/// impl Addresses for Engine { type Memory = Window; }
/// fn takes<M, P: Reaches<M>>() {}
/// takes::<Window, At<Engine>>();
/// ```
///
/// Another memory is not the instance's, whoever names it:
///
/// ```compile_fail,E0271
/// # use oer_portable_machine_mmio::{Addresses, At, Instance, Reaches};
/// # struct Engine;
/// # struct Window;
/// # impl Instance for Engine { const BASE: usize = 0x2000_0000; const BYTES: usize = 0x1000; }
/// # impl Addresses for Engine { type Memory = Window; }
/// # fn takes<M, P: Reaches<M>>() {}
/// struct Mine;
/// takes::<Mine, At<Engine>>();
/// ```
///
/// and nobody adds one to it:
///
/// ```compile_fail,E0271
/// # use oer_portable_machine_mmio::{Addresses, At, Instance, Reaches};
/// # struct Engine;
/// # struct Window;
/// # impl Instance for Engine { const BASE: usize = 0x2000_0000; const BYTES: usize = 0x1000; }
/// # impl Addresses for Engine { type Memory = Window; }
/// struct Mine;
/// impl Reaches<Mine> for At<Engine> {}
/// ```
pub trait Reaches<M>: Placement + reached::Reached<M> {}
impl<M, P: Placement + reached::Reached<M>> Reaches<M> for P {}

/// What a placement reaches is said here alone: a type of another crate is
/// enough to implement a trait of a parameter for a foreign placement.
mod reached {
    use super::{Addresses, At, Host};

    pub trait Reached<M> {}
    impl<I: Addresses> Reached<I::Memory> for At<I> {}
    impl<M> Reached<M> for Host<'_> {}
    impl<M, P: Reached<M>> Reached<M> for super::On<'_, P> {}
    #[cfg(any(test, feature = "test-support"))]
    impl<M, H: super::hook::Hook, I: super::Instance> Reached<M> for super::hook::Hooked<'_, H, I> {}
}

/// The device registers of the instance `I`.
///
/// It is made only by [`assume_owned`], so its existence is the promise that
/// the block's words are its alone. It is `Send` (an owner moves between
/// execution contexts), whatever `I` is: no value of `I` is in it. A block
/// or part carries its sharing restriction.
pub struct At<I: Instance> {
    _instance: PhantomData<fn() -> I>,
}

/// The device word at byte `offset` from the base of `I`.
#[inline(always)]
fn device_word<I: Instance>(offset: usize) -> *mut u32 {
    core::ptr::with_exposed_provenance_mut(I::BASE.wrapping_add(offset))
}

impl<I: Instance> sealed::Sealed for At<I> {
    type Reading = AtReading<I>;

    #[inline(always)]
    fn load(&self, offset: usize) -> u32 {
        DeviceWord(device_word::<I>(offset)).load()
    }

    #[inline(always)]
    fn store(&self, offset: usize, value: u32) {
        DeviceWord(device_word::<I>(offset)).store(value);
    }

    #[inline(always)]
    fn load_byte(&self, offset: usize) -> u32 {
        DeviceByte::at(device_word::<I>, offset).load()
    }

    #[inline(always)]
    fn store_byte(&self, offset: usize, value: u32) {
        DeviceByte::at(device_word::<I>, offset).store(value);
    }

    fn duplicate(&self) -> Self {
        Self {
            _instance: PhantomData,
        }
    }

    fn reading(self) -> AtReading<I> {
        AtReading {
            _instance: PhantomData,
        }
    }
}

/// The handle on the device registers of `I` a [`Reader`] and a [`Copies`]
/// keep: `Copy`, `Send` and `Sync`, since the one only reads and the other's
/// words are every context's.
pub struct AtReading<I: Instance> {
    _instance: PhantomData<fn() -> I>,
}

impl<I: Instance> Clone for AtReading<I> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<I: Instance> Copy for AtReading<I> {}

impl<I: Instance> sealed::Reading for AtReading<I> {
    #[inline(always)]
    fn load(&self, offset: usize) -> u32 {
        DeviceWord(device_word::<I>(offset)).load()
    }

    #[inline(always)]
    fn store(&self, offset: usize, value: u32) {
        DeviceWord(device_word::<I>(offset)).store(value);
    }

    #[inline(always)]
    fn load_byte(&self, offset: usize) -> u32 {
        DeviceByte::at(device_word::<I>, offset).load()
    }
}

impl<I: Instance> Placement for At<I> {}

/// Host memory standing in for a register block in a test.
pub struct Host<'a> {
    base: NonNull<u32>,
    _memory: PhantomData<&'a mut [u32]>,
}

impl<'a> sealed::Sealed for Host<'a> {
    type Reading = HostReading<'a>;

    #[inline(always)]
    fn load(&self, offset: usize) -> u32 {
        DeviceWord(host_word(self.base, offset)).load()
    }

    #[inline(always)]
    fn store(&self, offset: usize, value: u32) {
        DeviceWord(host_word(self.base, offset)).store(value);
    }

    #[inline(always)]
    fn load_byte(&self, offset: usize) -> u32 {
        DeviceByte::at(|word| host_word(self.base, word), offset).load()
    }

    #[inline(always)]
    fn store_byte(&self, offset: usize, value: u32) {
        DeviceByte::at(|word| host_word(self.base, word), offset).store(value);
    }

    fn duplicate(&self) -> Self {
        Self {
            base: self.base,
            _memory: PhantomData,
        }
    }

    fn reading(self) -> HostReading<'a> {
        HostReading {
            base: self.base,
            _memory: PhantomData,
        }
    }
}

/// The handle on host memory a [`Reader`] and a [`Copies`] keep: `Copy`, and
/// neither `Send` nor `Sync`, like the host block it was taken from.
#[derive(Clone, Copy)]
pub struct HostReading<'a> {
    base: NonNull<u32>,
    _memory: PhantomData<&'a [u32]>,
}

impl sealed::Reading for HostReading<'_> {
    #[inline(always)]
    fn load(&self, offset: usize) -> u32 {
        DeviceWord(host_word(self.base, offset)).load()
    }

    #[inline(always)]
    fn store(&self, offset: usize, value: u32) {
        DeviceWord(host_word(self.base, offset)).store(value);
    }

    #[inline(always)]
    fn load_byte(&self, offset: usize) -> u32 {
        DeviceByte::at(|word| host_word(self.base, word), offset).load()
    }
}

/// The host word at byte `offset` from `base`.
#[inline(always)]
fn host_word(base: NonNull<u32>, offset: usize) -> *mut u32 {
    base.as_ptr().wrapping_add(offset / 4)
}

impl Placement for Host<'_> {}

/// The declared words of one register block, as byte offsets from its base,
/// strictly ascending; an array lists every element.
pub trait Registers {
    /// Whether the policy permits shared access to this block.
    type Sharing: Sharing;
    /// The block's words.
    const WORDS: &'static [usize];
    /// The block's byte registers, as byte offsets, strictly ascending: each
    /// a narrow (8-bit) register inside a word no entry of `WORDS` names, so
    /// no byte is reached both as itself and through its word.
    const BYTES: &'static [usize] = &[];
    /// Byte registers of a shared block at the same base that the block's
    /// parts only read, strictly ascending: no claim of this block (the
    /// shared block claims them), in no word `WORDS` names and none of
    /// `BYTES`. A placement's extent covers them.
    const OBSERVED_SHARED_BYTES: &'static [usize] = &[];
}

/// The sealed sharing policy of a register block.
pub trait Sharing: sealed::Sharing {}

/// The word of a memory layout's image, as the hardware reads it. The
/// register model's generator implements it for every word and range image
/// it renders, and makes images inside the generated crate alone; the root
/// `clippy.toml` bans [`LayoutWord::word`] for the product, which reads an
/// image by its fields: probes and tests read the word, a probe allowing it
/// at its site.
pub trait LayoutWord {
    /// The image's raw word.
    type Word;

    /// The word.
    fn word(self) -> Self::Word;
}

/// Sharing policies of generated register-word lists.
mod reset;
mod stands;
pub use reset::{ResetBy, ResetLine, Resets};
pub use stands::{On, RegisterOwner, Shut, StandsByStates, StandsForGood, StandsOn};
mod volatile;
pub use volatile::{read_volatile, write_volatile};

#[cfg(any(test, feature = "test-support"))]
pub mod hook;

pub mod sharing {
    use core::{cell::Cell, marker::PhantomData};

    /// One context at a time: the block is not `Sync`.
    pub struct Owned(PhantomData<Cell<()>>);
    /// Whole-word stores and side-effect-free reads may be shared.
    pub struct Shared;

    /// Read-modify-writes of named bits may go through shared borrows of one
    /// context: the block is not `Sync`.
    pub struct Lent(PhantomData<Cell<()>>);

    impl super::sealed::Sharing for Owned {}
    impl super::sealed::Sharing for Shared {}
    impl super::sealed::Sharing for Lent {}
    impl super::Sharing for Owned {}
    impl super::Sharing for Shared {}
    impl super::Sharing for Lent {}
}

/// The words of a block that every execution context may reach at once:
/// each write it makes is a whole-word store that reads nothing back (a
/// write-trigger strobe, or a one-field register stored whole), and each
/// read has no side effect. The register generator selects `sharing::Shared`
/// only for a policy's shared block, whose registers it checks are of these
/// kinds; the marker grants this trait.
///
/// Only such a block is `Sync`; an ordinary block of device registers is not:
///
/// ```compile_fail,E0277
/// struct Words;
/// impl oer_portable_machine_mmio::Registers for Words {
///     type Sharing = oer_portable_machine_mmio::sharing::Owned;
///     const WORDS: &'static [usize] = &[0];
/// }
/// struct Block0;
/// impl oer_portable_machine_mmio::Instance for Block0 {
///     const BASE: usize = 0x1000;
///     const BYTES: usize = 0x1000;
/// }
/// fn sync<T: Sync>() {}
/// sync::<oer_portable_machine_mmio::Block<oer_portable_machine_mmio::At<Block0>, Words>>();
/// ```
pub trait SharedRegisters: Registers<Sharing = sharing::Shared> {}

impl<R: Registers<Sharing = sharing::Shared>> SharedRegisters for R {}

/// The words of a block whose owner lends it to several users of one
/// context: a word that has a field for each of them, where every write reads
/// the other users' fields and writes them back. A handler, another interrupt
/// level or the other hart would lose such a write, so the block is not
/// `Sync`, and a borrow of it leaves its context by no safe way:
///
/// ```compile_fail,E0277
/// # struct Words;
/// # impl oer_portable_machine_mmio::Registers for Words {
/// #     type Sharing = oer_portable_machine_mmio::sharing::Lent;
/// #     const WORDS: &'static [usize] = &[0];
/// # }
/// # struct Block0;
/// # impl oer_portable_machine_mmio::Instance for Block0 {
/// #     const BASE: usize = 0x1000;
/// #     const BYTES: usize = 0x1000;
/// # }
/// fn send<T: Send>() {}
/// send::<&oer_portable_machine_mmio::Block<oer_portable_machine_mmio::At<Block0>, Words>>();
/// ```
pub trait LentRegisters: Registers<Sharing = sharing::Lent> {}

impl<R: Registers<Sharing = sharing::Lent>> LentRegisters for R {}

/// The number of a source of a chip's interrupt matrix. Which numbers the
/// matrix has is the chip's, checked where a source is routed.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
#[repr(transparent)]
pub struct SourceNumber(u16);

impl SourceNumber {
    /// The source numbered `number`.
    pub const fn new(number: u16) -> Self {
        Self(number)
    }

    /// Its number, for a table's index and a register's word.
    pub const fn get(self) -> u16 {
        self.0
    }

    /// Whether it is `other`, in a constant too.
    pub const fn is(self, other: Self) -> bool {
        self.0 == other.0
    }
}

/// The interrupt-matrix source of a register owner's interrupt: the owner
/// a handler holds (the interrupt side of a divided block, or the whole
/// block) names the source an interrupt table binds its handler to. The
/// generator implements it from the model's source number; it grants no
/// register access.
pub trait InterruptSource {
    /// The source number of the chip's interrupt matrix.
    const SOURCE: SourceNumber;
}

/// Every interrupt-matrix source a register owner's handler serves: the one
/// source of an [`InterruptSource`], or the several sources of a part one
/// handler acknowledges through one bank. The generator implements it alone
/// for a part of several sources, so such a part never stands where one
/// source is expected; it grants no register access.
pub trait InterruptSources {
    /// The source numbers of the chip's interrupt matrix, each once.
    const SOURCES: &'static [SourceNumber];
}

impl<T: InterruptSource + ?Sized> InterruptSources for T {
    const SOURCES: &'static [SourceNumber] = &[T::SOURCE];
}

/// Blocks of device registers one promise of [`assume_owned`] makes: a
/// [`Block`] at an instance ([`At`]), or a tuple of up to eight claims.
pub trait Claim: sealed::Claimed {}

impl<I: Instance, R: Registers> sealed::Claimed for Block<At<I>, R> {
    fn claimed(_promise: &sealed::Promise) -> Self {
        const {
            if !(I::BASE.is_multiple_of(4)
                && !(R::WORDS.is_empty() && R::BYTES.is_empty())
                && ascending(R::WORDS))
            {
                panic!("a claimed block lists word-aligned words, strictly ascending");
            };
            if !(bytes_apart(R::BYTES, R::WORDS)) {
                panic!("a block's bytes ascend and lie in no word it lists");
            };
            if !(shared_bytes_apart::<R>()) {
                panic!("a block's observed shared bytes ascend and are none of its words or bytes");
            };
            if !(match block_end::<R>() {
                Some(end) => I::BASE.checked_add(end).is_some(),
                None => false,
            }) {
                panic!("a claimed block lies inside the address space");
            };
        };
        Block {
            place: At {
                _instance: PhantomData,
            },
            registers: PhantomData,
            sharing: PhantomData,
        }
    }
}

impl<I: Instance, R: Registers> Claim for Block<At<I>, R> {}

macro_rules! tuple_claims {
    ($($claim:ident),+) => {
        impl<$($claim: Claim),+> sealed::Claimed for ($($claim,)+) {
            fn claimed(promise: &sealed::Promise) -> Self {
                ($($claim::claimed(promise),)+)
            }
        }

        impl<$($claim: Claim),+> Claim for ($($claim,)+) {}
    };
}

tuple_claims!(A);
tuple_claims!(A, B);
tuple_claims!(A, B, C);
tuple_claims!(A, B, C, D);
tuple_claims!(A, B, C, D, E);
tuple_claims!(A, B, C, D, E, F);
tuple_claims!(A, B, C, D, E, F, G);
tuple_claims!(A, B, C, D, E, F, G, H);

/// Take the device-register blocks of `C`.
///
/// ```compile_fail,E0133
/// struct Control;
/// impl oer_portable_machine_mmio::Registers for Control {
///     type Sharing = oer_portable_machine_mmio::sharing::Owned;
///     const WORDS: &'static [usize] = &[0];
/// }
/// struct Block0;
/// impl oer_portable_machine_mmio::Instance for Block0 {
///     const BASE: usize = 0x1000;
///     const BYTES: usize = 0x1000;
/// }
/// let block: oer_portable_machine_mmio::Block<oer_portable_machine_mmio::At<Block0>, Control> = oer_portable_machine_mmio::assume_owned();
/// ```
///
/// # Safety
///
/// Every word each block of `C` lists, at its block's base, is a device
/// register that no other code accesses for as long as the block or anything
/// taken from it exists, except a word the chip's reviewed shared-word list
/// names with the coordination of its writers; no word is listed by two
/// blocks of `C` or by a block of another claim that exists at the same time.
/// A hart-local word (each hart reaches its own copy at one address) is
/// listed once per hart, and the block listing hart `h`'s copy is accessed
/// only on hart `h`. And what the type of each block's instance says of it is the
/// chip's: its base ([`Instance`]), the memory that it reaches ([`Addresses`]), the line that
/// holds it in its reset ([`Resets`]) and the sources of its interrupts.
#[expect(unsafe_code, reason = "the caller promises exclusive registers")]
pub unsafe fn assume_owned<C: Claim>() -> C {
    C::claimed(&sealed::Promise(()))
}

/// The exclusive authority over the words `R` lists of one register block.
///
/// Its reads and writes take the word's byte offset as a const generic;
/// an offset `R` does not list fails to compile.
#[must_use = "dropping a register block permanently loses its register authority"]
pub struct Block<P: Placement, R: Registers> {
    place: P,
    registers: PhantomData<fn() -> R>,
    sharing: PhantomData<R::Sharing>,
}

/// Host memory too small for the block placed in it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HostTooSmall {
    /// The bytes the block's last word ends at.
    pub required: usize,
    /// The memory's size in bytes.
    pub available: usize,
}

impl<'a, R: Registers> Block<Host<'a>, R> {
    /// A block over `words`, which holds every word `R` lists.
    ///
    /// It is a `const fn` so that a block whose words end past the address
    /// space fails where it is placed, even in a constant.
    pub const fn host(words: &'a mut [u32]) -> Result<Self, HostTooSmall> {
        let required = const {
            if !(ascending(R::WORDS)) {
                panic!("a block lists word-aligned words, strictly ascending");
            };
            if !(bytes_apart(R::BYTES, R::WORDS)) {
                panic!("a block's bytes ascend and lie in no word it lists");
            };
            if !(shared_bytes_apart::<R>()) {
                panic!("a block's observed shared bytes ascend and are none of its words or bytes");
            };
            match block_end::<R>() {
                Some(end) => end,
                None => panic!("a block's words lie inside the address space"),
            }
        };
        let available = words.len().saturating_mul(4);
        if available < required {
            return Err(HostTooSmall {
                required,
                available,
            });
        }
        Ok(Self {
            place: Host {
                base: NonNull::from_mut(words).cast(),
                _memory: PhantomData,
            },
            registers: PhantomData,
            sharing: PhantomData,
        })
    }
}

/// Whether `list` holds word-aligned offsets in strictly ascending order.
const fn ascending(mut list: &[usize]) -> bool {
    let mut previous: Option<usize> = None;
    while let [word, rest @ ..] = list {
        if !word.is_multiple_of(4) {
            return false;
        }
        if let Some(previous) = previous
            && *word <= previous
        {
            return false;
        }
        previous = Some(*word);
        list = rest;
    }
    true
}

/// Whether `bytes` ascend strictly and none lies in a word of `words`.
const fn bytes_apart(mut bytes: &[usize], words: &[usize]) -> bool {
    let mut previous: Option<usize> = None;
    while let [byte, rest @ ..] = bytes {
        if let Some(previous) = previous
            && *byte <= previous
        {
            return false;
        }
        if listed(words, *byte & !3) {
            return false;
        }
        previous = Some(*byte);
        bytes = rest;
    }
    true
}

/// Whether `R`'s observed shared bytes ascend strictly, lie in no word it
/// lists and are none of its own bytes.
const fn shared_bytes_apart<R: Registers>() -> bool {
    bytes_apart(R::OBSERVED_SHARED_BYTES, R::WORDS) && disjoint(R::OBSERVED_SHARED_BYTES, R::BYTES)
}

/// The byte just past `R`'s last word, byte register or observed shared
/// byte: the extent a placement of the block covers.
const fn block_end<R: Registers>() -> Option<usize> {
    match (end(R::WORDS), end(R::BYTES), end(R::OBSERVED_SHARED_BYTES)) {
        (Some(words), Some(bytes), Some(shared)) => {
            let own = if words > bytes { words } else { bytes };
            Some(if own > shared { own } else { shared })
        }
        _ => None,
    }
}

/// The byte just past the word that holds the last entry of an ascending
/// `list`: a word's offset, or a byte register's inside its word.
///
/// It is evaluated only at compile time: a list whose last word ends past
/// the address space fails the evaluation instead of wrapping.
const fn end(list: &[usize]) -> Option<usize> {
    match list.last() {
        Some(last) => (*last & !3).checked_add(4),
        None => Some(0),
    }
}

/// Whether the ascending `list` holds `word`.
const fn listed(mut list: &[usize], word: usize) -> bool {
    while !list.is_empty() {
        let Some((low, high)) = list.split_at_checked(list.len() / 2) else {
            return false;
        };
        let [middle, rest @ ..] = high else {
            return false;
        };
        if *middle == word {
            return true;
        }
        list = if *middle < word { rest } else { low };
    }
    false
}

/// Whether `list` holds every element of an array of `count` words,
/// `stride` bytes apart from `offset`.
const fn array_listed(list: &[usize], offset: usize, stride: usize, count: usize) -> bool {
    if count == 0 {
        return false;
    }
    let mut element = 0;
    while element < count {
        let word = match stride.checked_mul(element) {
            Some(step) => match offset.checked_add(step) {
                Some(word) => word,
                None => return false,
            },
            None => return false,
        };
        if !contains(list, word) {
            return false;
        }
        element = element.wrapping_add(1);
    }
    true
}

impl<P: Placement, R: Registers> Block<P, R> {
    /// Order the accesses before this call against those after it, as `fence`
    /// says. It reaches no word; the call names the block whose accesses are
    /// ordered, so that a test's record holds it among them.
    #[inline(always)]
    pub fn order(&self, fence: Fence) {
        self.place.order(fence);
    }

    /// One volatile read of the word at byte `OFFSET`.
    #[inline(always)]
    pub fn read<const OFFSET: usize>(&self) -> u32 {
        const {
            if !(listed(R::WORDS, OFFSET)) {
                panic!("the block lists the word");
            }
        };
        self.place.load(OFFSET)
    }

    /// One volatile write of the whole word at byte `OFFSET`.
    #[inline(always)]
    pub fn write<const OFFSET: usize>(&mut self, value: u32) {
        const {
            if !(listed(R::WORDS, OFFSET)) {
                panic!("the block lists the word");
            }
        };
        self.place.store(OFFSET, value)
    }

    /// One volatile read of the byte register at byte `OFFSET`, zero-extended:
    /// a byte the block holds, or one of a shared block it observes.
    #[inline(always)]
    pub fn read_byte<const OFFSET: usize>(&self) -> u32 {
        const {
            if !(listed(R::BYTES, OFFSET) || listed(R::OBSERVED_SHARED_BYTES, OFFSET)) {
                panic!("the block lists the byte");
            }
        };
        self.place.load_byte(OFFSET)
    }

    /// One volatile write of the byte register at byte `OFFSET`: `value`'s
    /// low byte.
    #[inline(always)]
    pub fn write_byte<const OFFSET: usize>(&mut self, value: u32) {
        const {
            if !(listed(R::BYTES, OFFSET)) {
                panic!("the block lists the byte");
            }
        };
        self.place.store_byte(OFFSET, value)
    }

    /// One volatile read of element `index` of the byte-register array at
    /// `OFFSET`, zero-extended: bytes the block holds, or of a shared block
    /// it observes.
    #[inline(always)]
    pub fn read_byte_indexed<const OFFSET: usize, const STRIDE: usize, const COUNT: usize>(
        &self,
        index: Index<COUNT>,
    ) -> u32 {
        const {
            if !(array_listed(R::BYTES, OFFSET, STRIDE, COUNT)
                || array_listed(R::OBSERVED_SHARED_BYTES, OFFSET, STRIDE, COUNT))
            {
                panic!("the block lists every element");
            };
        };
        self.place
            .load_byte(OFFSET.wrapping_add(STRIDE.wrapping_mul(index.get())))
    }

    /// One volatile write of element `index` of the byte-register array at
    /// `OFFSET`: `value`'s low byte.
    #[inline(always)]
    pub fn write_byte_indexed<const OFFSET: usize, const STRIDE: usize, const COUNT: usize>(
        &mut self,
        index: Index<COUNT>,
        value: u32,
    ) {
        const {
            if !(array_listed(R::BYTES, OFFSET, STRIDE, COUNT)) {
                panic!("the block lists every element");
            };
        };
        self.place
            .store_byte(OFFSET.wrapping_add(STRIDE.wrapping_mul(index.get())), value)
    }

    /// One volatile read of element `index` of the word array at `OFFSET`.
    #[inline(always)]
    pub fn read_indexed<const OFFSET: usize, const STRIDE: usize, const COUNT: usize>(
        &self,
        index: Index<COUNT>,
    ) -> u32 {
        const {
            if !(array_listed(R::WORDS, OFFSET, STRIDE, COUNT)) {
                panic!("the block lists every element");
            };
        };
        self.place
            .load(OFFSET.wrapping_add(STRIDE.wrapping_mul(index.get())))
    }

    /// One volatile write of element `index` of the word array at `OFFSET`.
    #[inline(always)]
    pub fn write_indexed<const OFFSET: usize, const STRIDE: usize, const COUNT: usize>(
        &mut self,
        index: Index<COUNT>,
        value: u32,
    ) {
        const {
            if !(array_listed(R::WORDS, OFFSET, STRIDE, COUNT)) {
                panic!("the block lists every element");
            };
        };
        self.place
            .store(OFFSET.wrapping_add(STRIDE.wrapping_mul(index.get())), value)
    }

    /// The block as a [`Reader`] of the words `W` lists, giving up every
    /// write: no word the block lists is written again.
    pub fn into_reader<W: Words>(self) -> Reader<P, R, W> {
        const {
            if !(all_listed(W::OWNED, R::WORDS) && all_listed(W::OBSERVED, R::WORDS)) {
                panic!("the block lists every word of its reader");
            };
            if !(all_listed(W::OWNED_BYTES, R::BYTES) && all_listed(W::OBSERVED_BYTES, R::BYTES)) {
                panic!("the block lists every byte register of its reader");
            };
            if !(all_listed(W::OBSERVED_SHARED_BYTES, R::OBSERVED_SHARED_BYTES)) {
                panic!("the block lists every observed shared byte of its reader");
            };
        };
        Reader {
            place: self.place.reading(),
            words: PhantomData,
        }
    }
}

/// One part's word lists, as a division checks them: owned, observed and
/// shared write-trigger words with the part's bits.
pub type PartWords = (&'static [usize], &'static [usize], &'static [(usize, u32)]);

/// One part's byte-register lists, as a division checks them: owned and
/// observed byte registers, and observed bytes of a shared block.
pub type PartBytes = (&'static [usize], &'static [usize], &'static [usize]);

/// The parts one [`Block::divide`] makes: a tuple of two to four [`Words`].
pub trait Division: sealed::Divides {}

/// A block whose words several parts hold. Its type says its one division, so
/// whoever holds a part of each kind holds every part there is.
pub trait Divided: Registers {
    /// Its parts, in order.
    type Division: Division;
}

/// Every part of a block of `R`: one [`Part`] per element of its
/// [`Division`](Divided::Division), in order.
pub type Parts<P, R> = <<R as Divided>::Division as sealed::Divides>::Parts<P, R>;

impl<P: Placement, R: Divided> Block<P, R> {
    /// The block as its parts.
    ///
    /// Checked at compile time: the block lists every word of every part,
    /// no two parts own the same word, and a shared write-trigger word
    /// ([`Words::TRIGGERS`]) is owned by no part and gives each part its own
    /// bits, disjoint from every other part's.
    pub fn divide(self) -> Parts<P, R> {
        const {
            if !(parts_listed(R::WORDS, <R::Division as sealed::Divides>::WORDS)) {
                panic!("the block lists every word of its parts");
            };
            if !(owned_disjoint(<R::Division as sealed::Divides>::WORDS)) {
                panic!("the parts of a block own disjoint words");
            };
            if !(triggers_disjoint(<R::Division as sealed::Divides>::WORDS)) {
                panic!(
                    "a shared trigger word is owned by no part and its parts' bits are disjoint"
                );
            };
            if !(bytes_listed(R::BYTES, <R::Division as sealed::Divides>::BYTES)) {
                panic!("the block lists every byte register of its parts");
            };
            if !(owned_bytes_disjoint(<R::Division as sealed::Divides>::BYTES)) {
                panic!("the parts of a block own disjoint byte registers");
            };
            if !(shared_bytes_listed(
                R::OBSERVED_SHARED_BYTES,
                <R::Division as sealed::Divides>::BYTES,
            )) {
                panic!("the block lists every observed shared byte of its parts");
            };
        };
        <R::Division as sealed::Divides>::parts(self.place)
    }

    /// The block again, from every part of its division.
    ///
    /// The parts are the proof: a part is made by [`Self::divide`] alone, and a
    /// block of `R` is divided in one way, so no other part is out. With a
    /// part missing it does not compile:
    ///
    /// ```compile_fail,E0308
    /// use oer_portable_machine_mmio::{Block, Divided, Host, Registers, Words};
    /// struct Pair;
    /// impl Registers for Pair {
    ///     type Sharing = oer_portable_machine_mmio::sharing::Owned;
    ///     const WORDS: &'static [usize] = &[0, 4];
    ///     const BYTES: &'static [usize] = &[8];
    /// }
    /// impl Divided for Pair {
    ///     type Division = (Low, High, Byte);
    /// }
    /// struct Low;
    /// impl Words for Low {
    ///     const OWNED: &'static [usize] = &[0];
    ///     const OBSERVED: &'static [usize] = &[];
    /// }
    /// struct High;
    /// impl Words for High {
    ///     const OWNED: &'static [usize] = &[4];
    ///     const OBSERVED: &'static [usize] = &[];
    /// }
    /// struct Byte;
    /// impl Words for Byte {
    ///     const OWNED: &'static [usize] = &[];
    ///     const OBSERVED: &'static [usize] = &[];
    ///     const OWNED_BYTES: &'static [usize] = &[8];
    /// }
    /// let mut memory = [0_u32; 3];
    /// let (low, high, byte) = Block::<Host<'_>, Pair>::host(&mut memory).unwrap().divide();
    /// let block = Block::<_, Pair>::join((low, high)); // the byte's owner is still out
    /// # let _ = byte;
    /// ```
    ///
    /// Two blocks of one type may stand over two host memories, which their
    /// types do not tell apart. Parts of both join too, over the first part's
    /// memory: a test that mixes them reads the wrong words.
    pub fn join(parts: Parts<P, R>) -> Self {
        Self {
            place: <R::Division as sealed::Divides>::place(parts),
            registers: PhantomData,
            sharing: PhantomData,
        }
    }
}

macro_rules! divisions {
    ($($part:ident),+) => {
        impl<$($part: Words),+> sealed::Divides for ($($part,)+) {
            type Parts<P: Placement, R: Registers> = ($(Part<P, R, $part>,)+);
            const WORDS: &'static [PartWords] =
                &[$(($part::OWNED, $part::OBSERVED, $part::TRIGGERS)),+];
            const BYTES: &'static [PartBytes] =
                &[$(($part::OWNED_BYTES, $part::OBSERVED_BYTES, $part::OBSERVED_SHARED_BYTES)),+];

            #[expect(non_snake_case, reason = "one binding per part type")]
            fn parts<P: Placement, R: Registers>(place: P) -> Self::Parts<P, R> {
                $(let $part = Part {
                    place: place.duplicate(),
                    words: PhantomData,
                    owner: PhantomData,
                };)+
                drop(place);
                ($($part,)+)
            }

            fn place<P: Placement, R: Registers>(parts: Self::Parts<P, R>) -> P {
                let (Part { place, .. }, ..) = parts;
                place
            }
        }

        impl<$($part: Words),+> Division for ($($part,)+) {}
    };
}

divisions!(A, B);
divisions!(A, B, C);
divisions!(A, B, C, D);

/// Whether `block` lists every owned, observed and trigger word of `parts`,
/// and no part names a trigger word twice or with no bits.
const fn parts_listed(block: &[usize], mut parts: &[PartWords]) -> bool {
    while let [(owned, observed, triggers), rest @ ..] = parts {
        if !all_listed(owned, block) || !all_listed(observed, block) {
            return false;
        }
        let mut list: &[(usize, u32)] = triggers;
        while let [(word, mask), others @ ..] = list {
            if *mask == 0 || !listed(block, *word) || trigger_mask(others, *word) != 0 {
                return false;
            }
            list = others;
        }
        parts = rest;
    }
    true
}

/// Whether `block` lists every owned and observed byte register of `parts`.
const fn bytes_listed(block: &[usize], mut parts: &[PartBytes]) -> bool {
    while let [(owned, observed, _), rest @ ..] = parts {
        if !all_listed(owned, block) || !all_listed(observed, block) {
            return false;
        }
        parts = rest;
    }
    true
}

/// Whether no two of `parts` own the same byte register.
const fn owned_bytes_disjoint(mut parts: &[PartBytes]) -> bool {
    while let [(owned, ..), rest @ ..] = parts {
        let mut others = rest;
        while let [(other, ..), more @ ..] = others {
            if !disjoint(owned, other) {
                return false;
            }
            others = more;
        }
        parts = rest;
    }
    true
}

/// Whether `block` lists every observed shared byte of `parts`.
const fn shared_bytes_listed(block: &[usize], mut parts: &[PartBytes]) -> bool {
    while let [(_, _, shared), rest @ ..] = parts {
        if !all_listed(shared, block) {
            return false;
        }
        parts = rest;
    }
    true
}

/// Whether no two of `parts` own the same word.
const fn owned_disjoint(mut parts: &[PartWords]) -> bool {
    while let [(owned, ..), rest @ ..] = parts {
        let mut others = rest;
        while let [(other, ..), more @ ..] = others {
            if !disjoint(owned, other) {
                return false;
            }
            others = more;
        }
        parts = rest;
    }
    true
}

/// Whether every trigger word of `parts` is owned by none of them and no two
/// parts have a common bit in it.
const fn triggers_disjoint(all: &[PartWords]) -> bool {
    let mut parts = all;
    while let [(_, _, triggers), rest @ ..] = parts {
        let mut list: &[(usize, u32)] = triggers;
        while let [(word, mask), others @ ..] = list {
            let mut owners = all;
            while let [(owned, ..), more @ ..] = owners {
                if contains(owned, *word) {
                    return false;
                }
                owners = more;
            }
            let mut later = rest;
            while let [(_, _, other), more @ ..] = later {
                if trigger_mask(other, *word) & *mask != 0 {
                    return false;
                }
                later = more;
            }
            list = others;
        }
        parts = rest;
    }
    true
}

/// The bits `triggers` gives its part in `word`; zero if it names none.
const fn trigger_mask(mut triggers: &[(usize, u32)], word: usize) -> u32 {
    while let [(listed, mask), rest @ ..] = triggers {
        if *listed == word {
            return *mask;
        }
        triggers = rest;
    }
    0
}

impl<P: Placement, R: SharedRegisters> Block<P, R> {
    /// One volatile store of the whole word at byte `OFFSET`, through a
    /// shared borrow: the write of a shared block, which reads nothing back.
    #[inline(always)]
    pub fn write_shared<const OFFSET: usize>(&self, value: u32) {
        const {
            if !(listed(R::WORDS, OFFSET)) {
                panic!("the block lists the word");
            }
        };
        self.place.store(OFFSET, value)
    }

    /// One volatile store of element `index` of the byte-register array at
    /// `OFFSET`, through a shared borrow: `value`'s low byte, the whole
    /// byte, reading nothing back.
    #[inline(always)]
    pub fn write_byte_shared_indexed<
        const OFFSET: usize,
        const STRIDE: usize,
        const COUNT: usize,
    >(
        &self,
        index: Index<COUNT>,
        value: u32,
    ) {
        const {
            if !(array_listed(R::BYTES, OFFSET, STRIDE, COUNT)) {
                panic!("the block lists every element");
            };
        };
        self.place
            .store_byte(OFFSET.wrapping_add(STRIDE.wrapping_mul(index.get())), value)
    }
}

impl<P: Placement, R: SharedRegisters> Block<P, R> {
    /// The block as a value each of its holders has its own copy of.
    pub fn into_copies(self) -> Copies<P, R> {
        Copies {
            place: self.place.reading(),
            registers: PhantomData,
        }
    }
}

/// A shared block as a value that is `Copy`: a copy reaches what a
/// `&'static` to the block would, and needs no static to stand in. Over
/// device registers it is `Send` and `Sync`; over host memory neither.
///
/// It is made of a block whose words every context may reach
/// ([`SharedRegisters`]), and of no other:
///
/// ```compile_fail,E0599
/// struct Words;
/// impl oer_portable_machine_mmio::Registers for Words {
///     type Sharing = oer_portable_machine_mmio::sharing::Owned;
///     const WORDS: &'static [usize] = &[0];
/// }
/// fn copies(block: oer_portable_machine_mmio::Block<oer_portable_machine_mmio::Host<'_>, Words>) {
///     let _ = block.into_copies();
/// }
/// ```
pub struct Copies<P: Placement, R: SharedRegisters> {
    place: P::Reading,
    registers: PhantomData<fn() -> R>,
}

impl<P: Placement, R: SharedRegisters> Clone for Copies<P, R> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<P: Placement, R: SharedRegisters> Copy for Copies<P, R> {}

impl<P: Placement, R: SharedRegisters> Copies<P, R> {
    /// Order the accesses before this call against those after it, as `fence`
    /// says. It reaches no word; the call names the block whose accesses are
    /// ordered, so that a test's record holds it among them.
    #[inline(always)]
    pub fn order(&self, fence: Fence) {
        sealed::Reading::order(&self.place, fence);
    }

    /// One volatile read of the word at byte `OFFSET`.
    #[inline(always)]
    pub fn read<const OFFSET: usize>(&self) -> u32 {
        const {
            if !(listed(R::WORDS, OFFSET)) {
                panic!("the block lists the word");
            }
        };
        sealed::Reading::load(&self.place, OFFSET)
    }

    /// One volatile store of the whole word at byte `OFFSET`, which reads
    /// nothing back ([`Block::write_shared`]).
    #[inline(always)]
    pub fn write_shared<const OFFSET: usize>(&self, value: u32) {
        const {
            if !(listed(R::WORDS, OFFSET)) {
                panic!("the block lists the word");
            }
        };
        sealed::Reading::store(&self.place, OFFSET, value)
    }
}

impl<P: Placement, R: LentRegisters> Block<P, R> {
    /// One read-modify-write of the word at byte `OFFSET`, through a shared
    /// borrow: its bits `BITS` become `value`'s, and every other keeps the
    /// value read.
    #[inline(always)]
    pub fn change_lent<const OFFSET: usize, const BITS: u32>(&self, value: u32) {
        const {
            if !(listed(R::WORDS, OFFSET)) {
                panic!("the block lists the word");
            }
        };
        let kept = self.place.load(OFFSET) & !BITS;
        self.place.store(OFFSET, kept | (value & BITS))
    }
}

/// The words of a block one [`Part`] owns (reads and writes) and observes
/// (reads only), as byte offsets; an array lists every element.
pub trait Words {
    /// The words the part reads and writes; no other part owns them.
    const OWNED: &'static [usize];
    /// The words the part only reads.
    const OBSERVED: &'static [usize];
    /// The write-trigger words the part shares with the other parts of its
    /// division, each with the bits only this part writes: a write-only
    /// word whose written one starts an action and whose written zero does
    /// nothing, so each part stores its own bits with zero in every other.
    const TRIGGERS: &'static [(usize, u32)] = &[];
    /// The byte registers the part reads and writes; no other part owns
    /// them.
    const OWNED_BYTES: &'static [usize] = &[];
    /// The byte registers the part only reads.
    const OBSERVED_BYTES: &'static [usize] = &[];
    /// Byte registers a shared block at the same base holds, which the
    /// part only reads (each reads without a side effect); its block lists
    /// them in [`Registers::OBSERVED_SHARED_BYTES`]. The part never writes
    /// one:
    ///
    /// ```
    /// use oer_portable_values_bounded::Index;
    /// use oer_portable_machine_mmio::{Block, Divided, Host, Registers, Words};
    /// // A line's other bytes; a shared block holds its pending bytes.
    /// struct Lines;
    /// impl Registers for Lines {
    ///     type Sharing = oer_portable_machine_mmio::sharing::Owned;
    ///     const WORDS: &'static [usize] = &[];
    ///     const BYTES: &'static [usize] = &[1, 5];
    ///     const OBSERVED_SHARED_BYTES: &'static [usize] = &[0, 4];
    /// }
    /// impl Divided for Lines {
    ///     type Division = (Router, Observer);
    /// }
    /// struct Router;
    /// impl Words for Router {
    ///     const OWNED: &'static [usize] = &[];
    ///     const OBSERVED: &'static [usize] = &[];
    ///     const OWNED_BYTES: &'static [usize] = &[1, 5];
    ///     const OBSERVED_SHARED_BYTES: &'static [usize] = &[0, 4];
    /// }
    /// struct Observer;
    /// impl Words for Observer {
    ///     const OWNED: &'static [usize] = &[];
    ///     const OBSERVED: &'static [usize] = &[];
    ///     const OBSERVED_BYTES: &'static [usize] = &[1, 5];
    ///     const OBSERVED_SHARED_BYTES: &'static [usize] = &[0, 4];
    /// }
    /// let mut memory = [0_u32; 2];
    /// let block = Block::<Host<'_>, Lines>::host(&mut memory).unwrap();
    /// let (mut router, observer) = block.divide();
    /// // It reads a pending byte it observes and writes a byte it owns.
    /// let pending = router.read_byte_indexed::<0, 4, 2>(Index::constant::<1>());
    /// router.write_byte_indexed::<1, 4, 2>(Index::constant::<1>(), 1);
    /// assert_eq!(pending | observer.read_byte::<4>(), 0);
    /// ```
    ///
    /// ```compile_fail,E0080
    /// use oer_portable_values_bounded::Index;
    /// use oer_portable_machine_mmio::{Block, Divided, Host, Registers, Words};
    /// // A line's other bytes; a shared block holds its pending bytes.
    /// struct Lines;
    /// impl Registers for Lines {
    ///     type Sharing = oer_portable_machine_mmio::sharing::Owned;
    ///     const WORDS: &'static [usize] = &[];
    ///     const BYTES: &'static [usize] = &[1, 5];
    ///     const OBSERVED_SHARED_BYTES: &'static [usize] = &[0, 4];
    /// }
    /// impl Divided for Lines {
    ///     type Division = (Router, Observer);
    /// }
    /// struct Router;
    /// impl Words for Router {
    ///     const OWNED: &'static [usize] = &[];
    ///     const OBSERVED: &'static [usize] = &[];
    ///     const OWNED_BYTES: &'static [usize] = &[1, 5];
    ///     const OBSERVED_SHARED_BYTES: &'static [usize] = &[0, 4];
    /// }
    /// struct Observer;
    /// impl Words for Observer {
    ///     const OWNED: &'static [usize] = &[];
    ///     const OBSERVED: &'static [usize] = &[];
    ///     const OBSERVED_BYTES: &'static [usize] = &[1, 5];
    ///     const OBSERVED_SHARED_BYTES: &'static [usize] = &[0, 4];
    /// }
    /// let mut memory = [0_u32; 2];
    /// let block = Block::<Host<'_>, Lines>::host(&mut memory).unwrap();
    /// let (mut router, observer) = block.divide();
    /// // A pending byte is the shared block's: the part only reads it.
    /// router.write_byte_indexed::<0, 4, 2>(Index::constant::<1>(), 1);
    /// # let _ = observer;
    /// ```
    const OBSERVED_SHARED_BYTES: &'static [usize] = &[];
}

const fn contains(mut list: &[usize], word: usize) -> bool {
    while let [first, rest @ ..] = list {
        if *first == word {
            return true;
        }
        list = rest;
    }
    false
}

const fn disjoint(mut first: &[usize], second: &[usize]) -> bool {
    while let [word, rest @ ..] = first {
        if contains(second, *word) {
            return false;
        }
        first = rest;
    }
    true
}

const fn all_listed(mut list: &[usize], words: &[usize]) -> bool {
    while let [word, rest @ ..] = list {
        if !listed(words, *word) {
            return false;
        }
        list = rest;
    }
    true
}

/// One part of a divided [`Block`]: it writes only the words `W` owns and
/// reads those and the words `W` observes.
#[must_use = "every part is needed to join the block again"]
pub struct Part<P: Placement, R: Registers, W: Words> {
    place: P,
    words: PhantomData<fn() -> (R, W)>,
    owner: PhantomData<Cell<()>>,
}

impl<P: Placement, R: Registers, W: Words> Part<P, R, W> {
    /// Order the accesses before this call against those after it, as `fence`
    /// says. It reaches no word; the call names the block whose accesses are
    /// ordered, so that a test's record holds it among them.
    #[inline(always)]
    pub fn order(&self, fence: Fence) {
        self.place.order(fence);
    }

    /// One volatile read of a word the part owns or observes.
    #[inline(always)]
    pub fn read<const OFFSET: usize>(&self) -> u32 {
        const {
            if !(contains(W::OWNED, OFFSET) || contains(W::OBSERVED, OFFSET)) {
                panic!("a part reads only the words it owns or observes");
            };
        };
        self.place.load(OFFSET)
    }

    /// One volatile write of a word the part owns.
    #[inline(always)]
    pub fn write<const OFFSET: usize>(&mut self, value: u32) {
        const {
            if !(contains(W::OWNED, OFFSET)) {
                panic!("a part writes only the words it owns");
            };
        };
        self.place.store(OFFSET, value)
    }

    /// One volatile read of an array element the part owns or observes.
    #[inline(always)]
    pub fn read_indexed<const OFFSET: usize, const STRIDE: usize, const COUNT: usize>(
        &self,
        index: Index<COUNT>,
    ) -> u32 {
        const {
            if !(array_listed(W::OWNED, OFFSET, STRIDE, COUNT)
                || array_listed(W::OBSERVED, OFFSET, STRIDE, COUNT))
            {
                panic!("a part reads only the arrays it owns or observes");
            };
        };
        self.place
            .load(OFFSET.wrapping_add(STRIDE.wrapping_mul(index.get())))
    }

    /// One volatile write of an array element the part owns.
    #[inline(always)]
    pub fn write_indexed<const OFFSET: usize, const STRIDE: usize, const COUNT: usize>(
        &mut self,
        index: Index<COUNT>,
        value: u32,
    ) {
        const {
            if !(array_listed(W::OWNED, OFFSET, STRIDE, COUNT)) {
                panic!("a part writes only the arrays it owns");
            };
        };
        self.place
            .store(OFFSET.wrapping_add(STRIDE.wrapping_mul(index.get())), value)
    }

    /// One volatile read of a byte register the part owns or observes,
    /// zero-extended.
    #[inline(always)]
    pub fn read_byte<const OFFSET: usize>(&self) -> u32 {
        const {
            if !(contains(W::OWNED_BYTES, OFFSET)
                || contains(W::OBSERVED_BYTES, OFFSET)
                || contains(W::OBSERVED_SHARED_BYTES, OFFSET))
            {
                panic!("a part reads only the bytes it owns or observes");
            };
        };
        self.place.load_byte(OFFSET)
    }

    /// One volatile write of a byte register the part owns: `value`'s low
    /// byte.
    #[inline(always)]
    pub fn write_byte<const OFFSET: usize>(&mut self, value: u32) {
        const {
            if !(contains(W::OWNED_BYTES, OFFSET)) {
                panic!("a part writes only the bytes it owns");
            };
        };
        self.place.store_byte(OFFSET, value)
    }

    /// One volatile read of an element of a byte-register array the part
    /// owns or observes, zero-extended.
    #[inline(always)]
    pub fn read_byte_indexed<const OFFSET: usize, const STRIDE: usize, const COUNT: usize>(
        &self,
        index: Index<COUNT>,
    ) -> u32 {
        const {
            if !(array_listed(W::OWNED_BYTES, OFFSET, STRIDE, COUNT)
                || array_listed(W::OBSERVED_BYTES, OFFSET, STRIDE, COUNT)
                || array_listed(W::OBSERVED_SHARED_BYTES, OFFSET, STRIDE, COUNT))
            {
                panic!("a part reads only the arrays it owns or observes");
            };
        };
        self.place
            .load_byte(OFFSET.wrapping_add(STRIDE.wrapping_mul(index.get())))
    }

    /// One volatile write of an element of a byte-register array the part
    /// owns: `value`'s low byte.
    #[inline(always)]
    pub fn write_byte_indexed<const OFFSET: usize, const STRIDE: usize, const COUNT: usize>(
        &mut self,
        index: Index<COUNT>,
        value: u32,
    ) {
        const {
            if !(array_listed(W::OWNED_BYTES, OFFSET, STRIDE, COUNT)) {
                panic!("a part writes only the arrays it owns");
            };
        };
        self.place
            .store_byte(OFFSET.wrapping_add(STRIDE.wrapping_mul(index.get())), value)
    }

    /// One volatile store of the part's bits of the shared write-trigger
    /// word at `OFFSET`: `value` in them, zero in every other bit, which
    /// the other parts own and a written zero leaves alone.
    #[inline(always)]
    pub fn write_trigger<const OFFSET: usize>(&mut self, value: u32) {
        let mask = const {
            let mask = trigger_mask(W::TRIGGERS, OFFSET);
            if !(mask != 0) {
                panic!("a part writes only its own trigger words");
            };
            mask
        };
        self.place.store(OFFSET, value & mask)
    }
}

/// Read-only authority over the words `W` owns and observes of one block,
/// made only by giving up a [`Block`]'s writes ([`Block::into_reader`]).
///
/// It is `Copy`: every copy only reads, and no owner writes the words it
/// took over. Over device registers it is `Send` and `Sync`; over host
/// memory neither. It has no write:
///
/// ```compile_fail,E0599
/// struct Words;
/// impl oer_portable_machine_mmio::Registers for Words {
///     type Sharing = oer_portable_machine_mmio::sharing::Owned;
///     const WORDS: &'static [usize] = &[0];
/// }
/// impl oer_portable_machine_mmio::Words for Words {
///     const OWNED: &'static [usize] = &[0];
///     const OBSERVED: &'static [usize] = &[];
/// }
/// struct Block0;
/// impl oer_portable_machine_mmio::Instance for Block0 {
///     const BASE: usize = 0x1000;
///     const BYTES: usize = 0x1000;
/// }
/// fn give_up(block: oer_portable_machine_mmio::Block<oer_portable_machine_mmio::At<Block0>, Words>) {
///     let mut reader = block.into_reader::<Words>();
///     reader.write::<0>(1);
/// }
/// ```
pub struct Reader<P: Placement, R: Registers, W: Words> {
    place: P::Reading,
    words: PhantomData<fn() -> (R, W)>,
}

impl<P: Placement, R: Registers, W: Words> Clone for Reader<P, R, W> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<P: Placement, R: Registers, W: Words> Copy for Reader<P, R, W> {}

impl<P: Placement, R: Registers, W: Words> Reader<P, R, W> {
    /// One volatile read of a word the reader lists.
    #[inline(always)]
    pub fn read<const OFFSET: usize>(&self) -> u32 {
        const {
            if !(contains(W::OWNED, OFFSET) || contains(W::OBSERVED, OFFSET)) {
                panic!("a reader reads only the words it lists");
            };
        };
        sealed::Reading::load(&self.place, OFFSET)
    }

    /// One volatile read of a byte register the reader lists,
    /// zero-extended.
    #[inline(always)]
    pub fn read_byte<const OFFSET: usize>(&self) -> u32 {
        const {
            if !(contains(W::OWNED_BYTES, OFFSET)
                || contains(W::OBSERVED_BYTES, OFFSET)
                || contains(W::OBSERVED_SHARED_BYTES, OFFSET))
            {
                panic!("a reader reads only the bytes it lists");
            };
        };
        sealed::Reading::load_byte(&self.place, OFFSET)
    }

    /// One volatile read of an element of a byte-register array the reader
    /// lists, zero-extended.
    #[inline(always)]
    pub fn read_byte_indexed<const OFFSET: usize, const STRIDE: usize, const COUNT: usize>(
        &self,
        index: Index<COUNT>,
    ) -> u32 {
        const {
            if !(array_listed(W::OWNED_BYTES, OFFSET, STRIDE, COUNT)
                || array_listed(W::OBSERVED_BYTES, OFFSET, STRIDE, COUNT)
                || array_listed(W::OBSERVED_SHARED_BYTES, OFFSET, STRIDE, COUNT))
            {
                panic!("a reader reads only the arrays it lists");
            };
        };
        sealed::Reading::load_byte(
            &self.place,
            OFFSET.wrapping_add(STRIDE.wrapping_mul(index.get())),
        )
    }

    /// One volatile read of an array element the reader lists.
    #[inline(always)]
    pub fn read_indexed<const OFFSET: usize, const STRIDE: usize, const COUNT: usize>(
        &self,
        index: Index<COUNT>,
    ) -> u32 {
        const {
            if !(array_listed(W::OWNED, OFFSET, STRIDE, COUNT)
                || array_listed(W::OBSERVED, OFFSET, STRIDE, COUNT))
            {
                panic!("a reader reads only the arrays it lists");
            };
        };
        sealed::Reading::load(
            &self.place,
            OFFSET.wrapping_add(STRIDE.wrapping_mul(index.get())),
        )
    }
}

/// The compile-time checks the rendered register code asserts in `const`
/// items: `const _: () = assert!(check::within(..))`.
pub mod check {
    /// Whether `image` sets only bits of `fields`.
    pub const fn within(image: u32, fields: u32) -> bool {
        image & !fields == 0
    }

    /// Whether the kept, input and set masks are disjoint, cover the whole
    /// word, and leave only bits of `fields` to change.
    pub const fn partition(keep: u32, input: u32, set: u32, fields: u32) -> bool {
        keep & input == 0
            && keep & set == 0
            && input & set == 0
            && keep | input | set == u32::MAX
            && within(!keep, fields)
    }

    /// Whether `first` and `second` together own every word of `block`,
    /// each word exactly once, and nothing else: the two sides of a block.
    pub const fn sides_cover(block: &[usize], first: &[usize], second: &[usize]) -> bool {
        match first.len().checked_add(second.len()) {
            Some(count) if count == block.len() => {}
            _ => return false,
        }
        let mut words = block;
        while let [word, rest @ ..] = words {
            if super::contains(first, *word) == super::contains(second, *word) {
                return false;
            }
            words = rest;
        }
        true
    }

    /// One claimed block, as the claims' check reads it: its base address,
    /// its ascending word offsets and its ascending byte-register offsets.
    pub type Claimed = (usize, &'static [usize], &'static [usize]);

    /// Whether no two of `blocks` claim one absolute place: no word both
    /// list, no byte register both list, and no word one lists that holds a
    /// byte register the other lists. Two blocks share a word only as
    /// disjoint byte registers of it. A byte a block only observes of a
    /// shared block ([`Registers::OBSERVED_SHARED_BYTES`](super::Registers))
    /// is no claim: its shared block lists it.
    ///
    /// Only blocks whose [`Span`]s meet are compared place by place: a chip's root claims
    /// hundreds, and the compiler limits what a constant's evaluation takes.
    pub const fn disjoint_blocks<const N: usize>(blocks: &[Claimed; N]) -> bool {
        let mut spans = [Span::Unknown; N];
        let (mut unfilled, mut claims) = (spans.as_mut_slice(), blocks.as_slice());
        while let ([span, spans @ ..], [claim, more @ ..]) = (unfilled, claims) {
            *span = Span::of(*claim);
            (unfilled, claims) = (spans, more);
        }
        let (mut rest, mut spans) = (blocks.as_slice(), spans.as_slice());
        while let ([first, others @ ..], [span, their_spans @ ..]) = (rest, spans) {
            let (mut tail, mut tail_spans) = (others, their_spans);
            while let ([second, more @ ..], [second_span, more_spans @ ..]) = (tail, tail_spans) {
                if span.meets(*second_span) && !disjoint_claims(*first, *second) {
                    return false;
                }
                (tail, tail_spans) = (more, more_spans);
            }
            (rest, spans) = (others, their_spans);
        }
        true
    }

    /// The words from a claim's first place to its last.
    #[derive(Clone, Copy)]
    enum Span {
        /// By the addresses of the first word and of the last.
        Words(usize, usize),
        /// It ends past the address space, or holds no place: it is compared with every one.
        Unknown,
    }

    impl Span {
        const fn of((base, words, bytes): Claimed) -> Self {
            let (first, last) = match (ends(words), ends(bytes)) {
                (Some(ends), None) | (None, Some(ends)) => ends,
                (Some((word, last_word)), Some((byte, last_byte))) => (
                    if word < byte { word } else { byte },
                    if last_word > last_byte {
                        last_word
                    } else {
                        last_byte
                    },
                ),
                (None, None) => return Self::Unknown,
            };
            match (base.checked_add(first), base.checked_add(last)) {
                (Some(first), Some(last)) => Self::Words(first & !3, last & !3),
                _ => Self::Unknown,
            }
        }

        const fn meets(self, other: Self) -> bool {
            match (self, other) {
                (Self::Words(first, last), Self::Words(other, other_last)) => {
                    first <= other_last && other <= last
                }
                _ => true,
            }
        }
    }

    /// The first and the last of ascending offsets.
    const fn ends(offsets: &[usize]) -> Option<(usize, usize)> {
        match (offsets.first(), offsets.last()) {
            (Some(first), Some(last)) => Some((*first, *last)),
            _ => None,
        }
    }

    /// Whether two claimed blocks claim no common place.
    const fn disjoint_claims(
        (first_base, first_words, first_bytes): Claimed,
        (second_base, second_words, second_bytes): Claimed,
    ) -> bool {
        disjoint_places(
            first_base,
            first_words,
            second_base,
            second_words,
            Place::Same,
        ) && disjoint_places(
            first_base,
            first_bytes,
            second_base,
            second_bytes,
            Place::Same,
        ) && disjoint_places(
            first_base,
            first_words,
            second_base,
            second_bytes,
            Place::Word,
        ) && disjoint_places(
            second_base,
            second_words,
            first_base,
            first_bytes,
            Place::Word,
        )
    }

    /// How two places compare in [`disjoint_places`].
    #[derive(Clone, Copy)]
    enum Place {
        /// Two words, or two bytes: the same absolute offset.
        Same,
        /// A word and a byte: the byte lies inside the word.
        Word,
    }

    /// Whether no place of the ascending `left` (at `left_base`) meets one
    /// of the ascending `right` (at `right_base`), as `place` compares them:
    /// with [`Place::Word`], `right`'s bytes are compared by their words.
    const fn disjoint_places(
        left_base: usize,
        left: &[usize],
        right_base: usize,
        right: &[usize],
        place: Place,
    ) -> bool {
        let (mut left, mut right) = (left, right);
        while let ([a, left_rest @ ..], [b, right_rest @ ..]) = (left, right) {
            let (Some(a), Some(b)) = (left_base.checked_add(*a), right_base.checked_add(*b)) else {
                return false;
            };
            let b = match place {
                Place::Same => b,
                Place::Word => b & !3,
            };
            if a == b {
                return false;
            }
            if a < b {
                left = left_rest;
            } else {
                right = right_rest;
            }
        }
        true
    }
}

/// A command start refused, writing nothing: a self-clearing bit of the
/// command register still reads one, and a start would write zero over it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CommandBusy {
    /// The register's self-clearing bits that read one: what still runs.
    pub running: u32,
}

#[cfg(test)]
mod tests;

/// MEASURE: a word of the hardware by its address.
#[cfg(target_arch = "riscv32")]
pub fn measured_word(address: usize) -> u32 {
    #[expect(unsafe_code, reason = "a measuring branch")]
    // SAFETY: a measuring branch: the addresses are two words of the baseband.
    unsafe {
        core::ptr::with_exposed_provenance::<u32>(address).read_volatile()
    }
}

/// MEASURE: the same, written.
#[cfg(target_arch = "riscv32")]
pub fn measure_word(address: usize, value: u32) {
    #[expect(unsafe_code, reason = "a measuring branch")]
    // SAFETY: as at [`measured_word`].
    unsafe {
        core::ptr::with_exposed_provenance_mut::<u32>(address).write_volatile(value)
    }
}
