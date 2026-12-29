//! What a block stands on, by its role `R`, and the proof that it is there: a clock that keeps its registers, a power
//! domain.
//!
//! The switch is a field in a word of another block, whose owner alone writes it. The block switches nothing on and
//! does not say that it is on: it names the roles that it needs, and the owner says which value shows each
//! ([`StandsOn`]).
//!
//! A part whose registers stand behind a gate is given out as [`Shut`]: it has no access. [`Shut::opened`] asks the
//! proof once, as the registers are obtained, and gives the part at another placement, [`On`], which lives no longer
//! than the proof is borrowed. An operation of the block is written over a [`Placement`], and [`On`] is one, so
//! no operation asks anything and a new one cannot forget to.

use core::marker::PhantomData;

use crate::{
    Block, Copies, Fence, Part, Placement, Reader, Registers, SharedRegisters, Words, sealed,
};

/// A placement whose role `R` is there as long as a value of `C` exists. The owner of the switch makes such a value,
/// which nobody else can, and says here of which instance it is the proof.
///
/// ```
/// use oer_portable_machine_mmio::{At, Instance, Placement, StandsOn};
/// /// The role that the block names.
/// enum Bus {}
/// struct Engine;
/// impl Instance for Engine { const BASE: usize = 0x2000_0000; const BYTES: usize = 0x1000; }
/// /// What the clock's owner makes when it has switched the clock on.
/// struct Running(());
/// impl StandsOn<Bus, Running> for At<Engine> {}
/// fn reached<P: StandsOn<Bus, C>, C>(_clock: &C) {}
/// reached::<At<Engine>, _>(&Running(()));
/// ```
///
/// Another value shows nothing of it:
///
/// ```compile_fail,E0308
/// # use oer_portable_machine_mmio::{At, Instance, Placement, StandsOn};
/// # enum Bus {}
/// # struct Engine;
/// # impl Instance for Engine { const BASE: usize = 0x2000_0000; const BYTES: usize = 0x1000; }
/// # struct Running(());
/// # impl StandsOn<Bus, Running> for At<Engine> {}
/// # fn reached<P: StandsOn<Bus, C>, C>(_clock: &C) {}
/// reached::<At<Engine>, _>(&());
/// ```
pub trait StandsOn<R, C>: Placement {}

/// A test's memory has no gate: any value shows it open. The register journal judges the gates of a chip.
impl<R, C> StandsOn<R, C> for crate::Host<'_> {}
#[cfg(any(test, feature = "test-support"))]
impl<R, C, H: crate::hook::Hook, I: crate::Instance> StandsOn<R, C>
    for crate::hook::Hooked<'_, H, I>
{
}

/// A placement whose role `R` is there for good once a value of `C` exists: the switch's word has no operation left that
/// takes it away. The owner of the switch says it here, of a value whose holder can shut nothing.
///
/// It is for parts that go where no proof can be lent, into an interrupt's entry and to tasks of several levels. An
/// owner that can hold the proof beside its registers holds it, and asks [`Shut::opened`].
pub trait StandsForGood<R, C>: StandsOn<R, C> {}

impl<R, C> StandsForGood<R, C> for crate::Host<'_> {}
#[cfg(any(test, feature = "test-support"))]
impl<R, C, H: crate::hook::Hook, I: crate::Instance> StandsForGood<R, C>
    for crate::hook::Hooked<'_, H, I>
{
}

/// A placement whose block goes by value through states of its own, each of which has its clock on: the role `R` is
/// there from the value of `C` that the first of them was made by until the block is back in its [`Shut`]. The owner of
/// the switch says it here, of a block whose states cannot hold a borrow of the proof.
///
/// The proof is asked once and holds nothing behind that. What keeps the states inside the clock is said beside each
/// implementation: who has to give the block back before the switch closes, and what becomes of the states where that
/// is let go.
pub trait StandsByStates<R, C>: StandsOn<R, C> {}

impl<R, C> StandsByStates<R, C> for crate::Host<'_> {}
#[cfg(any(test, feature = "test-support"))]
impl<R, C, H: crate::hook::Hook, I: crate::Instance> StandsByStates<R, C>
    for crate::hook::Hooked<'_, H, I>
{
}

/// The place `P` for as long as a proof is borrowed. [`Shut::opened`] alone gives an owner of registers there.
pub struct On<'c, P> {
    place: P,
    proof: PhantomData<&'c ()>,
}

impl<P: Placement> sealed::Sealed for On<'_, P> {
    type Reading = P::Reading;

    #[inline(always)]
    fn load(&self, offset: usize) -> u32 {
        self.place.load(offset)
    }

    #[inline(always)]
    fn store(&self, offset: usize, value: u32) {
        self.place.store(offset, value);
    }

    #[inline(always)]
    fn load_byte(&self, offset: usize) -> u32 {
        self.place.load_byte(offset)
    }

    #[inline(always)]
    fn store_byte(&self, offset: usize, value: u32) {
        self.place.store_byte(offset, value);
    }

    #[inline(always)]
    fn order(&self, fence: Fence) {
        self.place.order(fence);
    }

    fn duplicate(&self) -> Self {
        Self {
            place: self.place.duplicate(),
            proof: PhantomData,
        }
    }

    fn reading(self) -> P::Reading {
        self.place.reading()
    }
}

impl<P: Placement> Placement for On<'_, P> {}

/// An owner of registers that the generator renders: it is given at another placement for as long as it is
/// borrowed.
pub trait RegisterOwner {
    /// Where it lies.
    type Place: Placement;
    /// The same owner at `Q`.
    type At<Q: Placement>;

    /// The owner at its place for `'c`.
    fn lent<'c>(&'c mut self) -> Self::At<On<'c, Self::Place>>;
}

impl<P: Placement, R: Registers> Block<P, R> {
    /// The block at its place for as long as it is borrowed.
    #[inline(always)]
    pub fn lent(&mut self) -> Block<On<'_, P>, R> {
        Block {
            place: On {
                place: self.place.duplicate(),
                proof: PhantomData,
            },
            registers: PhantomData,
            sharing: PhantomData,
        }
    }
}

impl<P: Placement, R: Registers, W: Words> Part<P, R, W> {
    /// The part at its place for as long as it is borrowed.
    #[inline(always)]
    pub fn lent(&mut self) -> Part<On<'_, P>, R, W> {
        Part {
            place: On {
                place: self.place.duplicate(),
                proof: PhantomData,
            },
            words: PhantomData,
            owner: PhantomData,
        }
    }
}

impl<P: Placement, R: SharedRegisters> Copies<P, R> {
    /// The copy at its place for as long as it is borrowed.
    #[inline(always)]
    pub fn lent(&mut self) -> Copies<On<'_, P>, R> {
        Copies {
            place: self.place,
            registers: PhantomData,
        }
    }
}

impl<P: Placement, R: Registers, W: Words> Reader<P, R, W> {
    /// The reader at its place for as long as it is borrowed.
    #[inline(always)]
    pub fn lent(&mut self) -> Reader<On<'_, P>, R, W> {
        Reader {
            place: self.place,
            words: PhantomData,
        }
    }
}

/// The owner `D` of registers behind the gate of the role `R`, which may be shut: a store there is lost, or a load does
/// not end. It has no access of its own.
///
/// ```
/// use oer_portable_machine_mmio::{At, Block, Instance, On, Placement, RegisterOwner, Registers, Shut, StandsOn};
/// # struct Words;
/// # impl Registers for Words {
/// #     type Sharing = oer_portable_machine_mmio::sharing::Owned;
/// #     const WORDS: &'static [usize] = &[0];
/// # }
/// /// A block's part, as the generator renders it.
/// struct Engine<P: Placement>(Block<P, Words>);
/// impl<P: Placement> Engine<P> {
///     fn start(&mut self) { self.0.write::<0>(1); }
/// }
/// impl<P: Placement> RegisterOwner for Engine<P> {
///     type Place = P;
///     type At<Q: Placement> = Engine<Q>;
///     fn lent<'c>(&'c mut self) -> Engine<On<'c, P>> { Engine(self.0.lent()) }
/// }
/// enum Bus {}
/// struct Unit;
/// impl Instance for Unit { const BASE: usize = 0x2000_0000; const BYTES: usize = 0x1000; }
/// /// The clock on, by its guard.
/// struct Running(());
/// impl StandsOn<Bus, Running> for At<Unit> {}
/// fn work(engine: &mut Shut<Engine<At<Unit>>, Bus>, clock: &Running) {
///     engine.opened(clock).start();
/// }
/// ```
///
/// Without the proof there is no operation:
///
/// ```compile_fail,E0599
/// # use oer_portable_machine_mmio::{Block, Placement, Registers, Shut};
/// # struct Words;
/// # impl Registers for Words {
/// #     type Sharing = oer_portable_machine_mmio::sharing::Owned;
/// #     const WORDS: &'static [usize] = &[0];
/// # }
/// # struct Engine<P: Placement>(Block<P, Words>);
/// # impl<P: Placement> Engine<P> { fn start(&mut self) { self.0.write::<0>(1); } }
/// # enum Bus {}
/// fn work<P: Placement>(engine: &mut Shut<Engine<P>, Bus>) {
///     engine.start();
/// }
/// ```
///
/// and no register outlives the proof:
///
/// ```compile_fail,E0505
/// # use oer_portable_machine_mmio::{Block, On, Placement, RegisterOwner, Registers, Shut, StandsOn};
/// # struct Words;
/// # impl Registers for Words {
/// #     type Sharing = oer_portable_machine_mmio::sharing::Owned;
/// #     const WORDS: &'static [usize] = &[0];
/// # }
/// # struct Engine<P: Placement>(Block<P, Words>);
/// # impl<P: Placement> Engine<P> { fn start(&mut self) { self.0.write::<0>(1); } }
/// # impl<P: Placement> RegisterOwner for Engine<P> {
/// #     type Place = P;
/// #     type At<Q: Placement> = Engine<Q>;
/// #     fn lent<'c>(&'c mut self) -> Engine<On<'c, P>> { Engine(self.0.lent()) }
/// # }
/// # enum Bus {}
/// fn work<P: StandsOn<Bus, C>, C>(engine: &mut Shut<Engine<P>, Bus>, clock: C) {
///     let mut open = engine.opened(&clock);
///     drop(clock);
///     open.start();
/// }
/// ```
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct Shut<D, R> {
    owner: D,
    role: PhantomData<fn() -> R>,
}

impl<D, R> Shut<D, R> {
    /// `owner`, whose gate may be shut from now on.
    pub const fn new(owner: D) -> Self {
        Self {
            owner,
            role: PhantomData,
        }
    }
}

impl<D: RegisterOwner, R> Shut<D, R> {
    /// The part to be read alone, for as long as `proof` is borrowed: a store asks for the part by `&mut`.
    #[inline(always)]
    pub const fn read<'c, C>(&'c self, _proof: &'c C) -> &'c D
    where
        D::Place: StandsOn<R, C>,
    {
        &self.owner
    }

    /// The registers, as long as `proof` stands. Nothing is written.
    #[inline(always)]
    pub fn opened<'c, C>(&'c mut self, _proof: &'c C) -> D::At<On<'c, D::Place>>
    where
        D::Place: StandsOn<R, C>,
    {
        self.owner.lent()
    }

    /// The owner itself, lent for as long as `proof` is borrowed: for what it lends in turn, a line of its word whose one
    /// type the line's block knows by the owner's own place. Nothing is written.
    ///
    /// ```compile_fail,E0505
    /// use oer_portable_machine_mmio::{RegisterOwner, Shut, StandsOn};
    /// fn work<D: RegisterOwner, C>(owner: &mut Shut<D, ()>, clock: C)
    /// where
    ///     D::Place: StandsOn<(), C>,
    /// {
    ///     let lent = owner.lent(&clock);
    ///     drop(clock);
    ///     let _used = lent;
    /// }
    /// ```
    #[inline(always)]
    pub const fn lent<'c, C>(&'c mut self, _proof: &'c C) -> &'c mut D
    where
        D::Place: StandsOn<R, C>,
    {
        &mut self.owner
    }

    /// The owner itself, for the states of its block. Nothing is written. The way back is [`Shut::new`], where the block
    /// comes to rest.
    ///
    /// A block that no owner of a switch says it of does not go so:
    ///
    /// ```compile_fail,E0277
    /// use oer_portable_machine_mmio::{RegisterOwner, Shut, StandsOn};
    /// fn work<D: RegisterOwner, C>(owner: Shut<D, ()>, clock: &C) -> D
    /// where
    ///     D::Place: StandsOn<(), C>,
    /// {
    ///     owner.by_states(clock)
    /// }
    /// ```
    #[inline(always)]
    pub fn by_states<C>(self, _proof: &C) -> D
    where
        D::Place: StandsByStates<R, C>,
    {
        self.owner
    }

    /// The owner itself, whose gate nobody shuts any more. Nothing is written.
    ///
    /// A proof that ends does not give it:
    ///
    /// ```compile_fail,E0277
    /// use oer_portable_machine_mmio::{RegisterOwner, Shut, StandsOn};
    /// fn work<D: RegisterOwner, C>(owner: Shut<D, ()>, clock: &C) -> D
    /// where
    ///     D::Place: StandsOn<(), C>,
    /// {
    ///     owner.for_good(clock)
    /// }
    /// ```
    #[inline(always)]
    pub fn for_good<C>(self, _proof: &C) -> D
    where
        D::Place: StandsForGood<R, C>,
    {
        self.owner
    }
}
