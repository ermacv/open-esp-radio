#![forbid(unsafe_code)]
//! The right to a handler: the enable byte of its line.
//!
//! The start writes every route, trigger and level of a hart and closes every
//! line ([`Router::install`](crate::Router::install)). What is left to do is to
//! open one: that is the right to its entry ([`Line`]), one value, which
//! [`Router::bind`](crate::Router::bind) gives for the entry's one token once the
//! handler has its part. A device takes it in where it is put together and gives
//! it back where it is taken apart. Nobody else opens the line, so a block whose
//! right is not there lets nobody in, whatever its own enable word says.
//!
//! No memory rests on the byte: the handler reaches its own part alone, which
//! never leaves its cell. So nothing waits for an entry the controller took before
//! a closing store reached it. A right that is dropped leaves the line closed for
//! good; a guard that is forgotten leaves it open, and the handler serves on.

use oer_portable_machine_riscv::OnHart;

use crate::{Entry, Here};

/// The enable byte of one line on hart `H`, fixed at the bind: two stores of the
/// whole byte, which read nothing.
pub trait LineByte<const H: u8>: Clone + Send + Sync + 'static {
    /// Store the byte enabled.
    fn open(&self, hart: &OnHart<H>);
    /// Store the byte disabled; the line's pending bit follows its source.
    fn close(&self, hart: &OnHart<H>);
    /// Close the line of entry `E`, whose vector runs with nobody's part in its cell, and mark
    /// it as the platform marks a line without a row: such a line nobody has opened.
    fn close_unbound<E: Entry>(here: &Here<'_, E>);
}

/// What a handler leaves behind, which its line's entry acts on.
#[must_use = "a cause that stands enters its handler again at once"]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Leaves {
    /// What it saw is cleared.
    Over,
    /// It stands, or the handler saw nothing: the entry closes its own line, and
    /// the right's holder, whom the handler told, opens it again.
    Stands,
}

/// The right to entry `E`'s handler, which has its part: one value in a program,
/// neither `Copy` nor `Clone`. Its line is closed but for as long as an [`Open`]
/// lives.
#[must_use = "without its right a handler's line stays closed"]
pub struct Line<E: Entry> {
    byte: E::Byte,
}

impl<E: Entry> core::fmt::Debug for Line<E> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("Line")
    }
}

impl<E: Entry> Line<E> {
    pub const LEVEL: u8 = E::LEVEL;
    pub const HART: oer_portable_machine_riscv::HartId = E::HART;

    pub(crate) const fn new(byte: E::Byte) -> Self {
        Self { byte }
    }

    /// Open the line until the guard ends.
    pub fn open<'l, const H: u8>(&'l mut self, hart: &'l OnHart<H>) -> Open<'l, E, H>
    where
        E::Byte: LineByte<H>,
    {
        let open = Open(Held { line: self, hart });
        open.again();
        open
    }

    /// The line held closed, for a device that opens and closes it as it starts and stops
    /// ([`Closed::open`], [`Open::close`]).
    pub fn closed<'l, const H: u8>(&'l mut self, hart: &'l OnHart<H>) -> Closed<'l, E, H>
    where
        E::Byte: LineByte<H>,
    {
        self.byte.close(hart);
        Closed(Held { line: self, hart })
    }

    /// Close the line, whatever a guard that was forgotten left: how a device begins
    /// and ends, before it masks and clears its own causes.
    pub fn close<const H: u8>(&mut self, hart: &OnHart<H>)
    where
        E::Byte: LineByte<H>,
    {
        self.byte.close(hart);
    }

    /// Open the line for the program's life, for a handler nobody takes apart: an
    /// executor's wake.
    pub fn open_for_good<const H: u8>(self, hart: &OnHart<H>)
    where
        E::Byte: LineByte<H>,
    {
        self.byte.open(hart);
    }
}

/// The borrow of a line that its two states move between them. Its end closes the line.
struct Held<'l, E: Entry, const H: u8>
where
    E::Byte: LineByte<H>,
{
    line: &'l mut Line<E>,
    hart: &'l OnHart<H>,
}

impl<E: Entry, const H: u8> Drop for Held<'_, E, H>
where
    E::Byte: LineByte<H>,
{
    fn drop(&mut self) {
        self.line.byte.close(self.hart);
    }
}

/// Entry `E`'s line, open. Its end closes it.
#[must_use = "the line is closed when its guard ends"]
pub struct Open<'l, E: Entry, const H: u8>(Held<'l, E, H>)
where
    E::Byte: LineByte<H>;

impl<'l, E: Entry, const H: u8> Open<'l, E, H>
where
    E::Byte: LineByte<H>,
{
    /// Open the line again, which its handler's entry closed: one store of the whole
    /// byte, so a borrow is enough.
    pub fn again(&self) {
        self.0.line.byte.open(self.0.hart);
    }

    /// `body` with no entry of this one handler; every other goes on.
    pub fn held<R>(&self, body: impl FnOnce() -> R) -> R {
        self.0.line.byte.close(self.0.hart);
        let out = body();
        self.again();
        out
    }

    /// Close the line and keep it for the next opening.
    ///
    /// An entry that the controller took before the store comes at the first instruction
    /// behind it at the latest. SOURCE: HW_S31_CLIC_ENTRY_BEHIND_A_CLOSING_STORE_20261225.
    pub fn close(self) -> Closed<'l, E, H> {
        let Self(held) = self;
        held.line.byte.close(held.hart);
        Closed(held)
    }
}

/// Entry `E`'s line, closed, its right borrowed for the next opening.
#[must_use = "a closed line is opened by its holder alone"]
pub struct Closed<'l, E: Entry, const H: u8>(Held<'l, E, H>)
where
    E::Byte: LineByte<H>;

impl<'l, E: Entry, const H: u8> Closed<'l, E, H>
where
    E::Byte: LineByte<H>,
{
    /// Open the line until the guard ends.
    pub fn open(self) -> Open<'l, E, H> {
        let Self(held) = self;
        let open = Open(held);
        open.again();
        open
    }
}

/// What an entry's cell holds for the program's life: the handler's part, and the
/// byte by which the entry closes its own line.
#[doc(hidden)]
pub struct Placed<E: Entry> {
    pub(crate) part: E::Part,
    pub(crate) byte: E::Byte,
}

impl<E: Entry> Placed<E> {
    /// One entry: the handler, and its line closed under what it leaves standing.
    #[inline(always)]
    #[optimize(speed)] pub(crate) fn enter<const H: u8>(
        &mut self,
        handler: for<'call> fn(&mut E::Part, Here<'call, E>) -> Leaves,
    ) where
        E::Byte: LineByte<H>,
    {
        match handler(&mut self.part, Here::new()) {
            Leaves::Over => {}
            Leaves::Stands => self.byte.close(&Here::<E>::new().on_hart::<H>()),
        }
    }
}
