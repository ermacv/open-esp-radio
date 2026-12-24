//! One value its holders take turns with, without waiting, until one keeps
//! it for good.
//!
//! A [`ClaimCell`] holds a value put in once: by the one right its type names
//! ([`ClaimCell::fill`]), or, where it names none, by a call that may be refused
//! ([`ClaimCell::install`]).
//! While it is free, a caller borrows it for one call ([`ClaimCell::lend`]),
//! moves it out for good ([`ClaimCell::take`]) or keeps it for good in the
//! cell and borrows it for one last call ([`ClaimCell::seal`]), or keeps it
//! for good for one key, which may borrow it again one call at a time
//! ([`ClaimCell::hold`]: a hart's fatal path). Each is one compare-and-swap
//! of the cell's state: a caller that does not find the cell free (a lend on
//! another hart, or one it interrupted) is refused at once and never waits,
//! so an interrupt handler or a fatal path may call it. A taken or sealed
//! cell never lends again; a held one lends only to its key.
#![expect(
    unsafe_code,
    reason = "the cell lends or moves its value under one winning exchange"
)]

use core::{
    cell::UnsafeCell,
    marker::PhantomData,
    mem::MaybeUninit,
    sync::atomic::{AtomicU8, Ordering},
};

use crate::Single;

#[cfg(test)]
mod tests;

/// No value yet; the zero state.
const EMPTY: u8 = 0;
/// An install is storing the value.
const INSTALLING: u8 = 1;
/// The value is installed and no one holds it.
const FREE: u8 = 2;
/// The value is lent to one [`ClaimCell::lend`] call.
const LENT: u8 = 3;
/// The value was moved out by [`ClaimCell::take`], for good.
const TAKEN: u8 = 4;
/// The value stays in the cell for the one [`ClaimCell::seal`] call, for
/// good.
const SEALED: u8 = 5;
/// The value is held for good for key `k` ([`ClaimCell::hold`]) in state
/// `HELD + 2 * k`, lent to one of its calls in the state after it.
const HELD: u8 = 8;
/// The keys a cell holds for: `0..KEYS`.
pub const KEYS: u8 = (u8::MAX - HELD) / 2;
const _: () = {
    // The last key's held state and the lent state after it, counted in a
    // type that does not overflow.
    if HELD as u16 + 2 * KEYS as u16 > u8::MAX as u16 + 1 {
        panic!("every key's two states fit the state byte")
    }
};

const fn held(key: HoldKey) -> u8 {
    HELD + 2 * key.0
}

/// A key a cell holds for ([`ClaimCell::hold`]): an index below [`KEYS`].
/// A fixed key is made in a const item, where a refused index does not
/// build.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HoldKey(u8);

/// An index not below [`KEYS`], refused as a [`HoldKey`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct KeyOutOfRange {
    /// The refused index.
    pub index: u8,
}

impl HoldKey {
    /// The key `index`, refused when it is not below [`KEYS`].
    ///
    /// # Errors
    ///
    /// [`KeyOutOfRange`] for an index not below [`KEYS`].
    pub const fn new(index: u8) -> Result<Self, KeyOutOfRange> {
        if index < KEYS {
            Ok(Self(index))
        } else {
            Err(KeyOutOfRange { index })
        }
    }

    /// The key's index.
    pub const fn get(self) -> u8 {
        self.0
    }
}

/// Why a cell refused a caller.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Claim {
    /// Nothing was installed yet.
    Empty,
    /// One lend holds the value now: it is free again when that call ends.
    Lent,
    /// The value was taken or sealed for good, or is held for another key.
    Kept,
}

/// What a [`ClaimCell::hold`] call did.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Held<R> {
    /// `f`'s result.
    pub value: R,
    /// Whether this call took the cell for its key; `false` when the key
    /// held it before.
    pub first: bool,
}

/// A cell that names no right: whoever fills it asks, and may be refused
/// ([`ClaimCell::install`]).
#[derive(Debug)]
pub enum Asked {}

/// One value, put in once, lent to one call at a time until it is taken
/// out or sealed for good. `G` is the right that fills it.
///
/// The value may reach another context than the one that installed it:
///
/// ```compile_fail,E0277
/// extern crate std;
/// use oer_portable_memory_placement::ClaimCell;
/// // `Rc` cannot leave the context that made it.
/// static CELL: ClaimCell<std::rc::Rc<()>> = ClaimCell::new();
/// ```
pub struct ClaimCell<T, G = Asked> {
    state: AtomicU8,
    value: UnsafeCell<MaybeUninit<T>>,
    right: PhantomData<fn(G)>,
}

// SAFETY: every reference to the value comes from one exchange of `state`
// that admits a single caller (INSTALLING, LENT, TAKEN or SEALED), or is the
// one right's to an empty cell, on any core, and the value moves between contexts only as `T: Send` permits.
unsafe impl<T: Send, G> Sync for ClaimCell<T, G> {}

impl<T> ClaimCell<T> {
    /// Move `value` into the cell; it is free from now on.
    ///
    /// # Errors
    ///
    /// The cell had a value (or one is being installed): `value` comes
    /// back unchanged.
    pub fn install(&self, value: T) -> Result<(), T> {
        // ORDERING: Acquire on success, stronger than it needs: nothing is
        // published before an install, and no other caller reaches the place
        // before FREE is stored with `Release`. Relaxed on failure: a refused
        // install reads nothing.
        if self
            .state
            .compare_exchange(EMPTY, INSTALLING, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            return Err(value);
        }
        // SAFETY: the exchange to INSTALLING succeeded for this call alone,
        // and no other exchange admits a caller before FREE is stored below,
        // so no reference to the slot exists.
        unsafe { (*self.value.get()).write(value) };
        // ORDERING: Release: the value written above is seen by the claim
        // that takes FREE with `Acquire`.
        self.state.store(FREE, Ordering::Release);
        Ok(())
    }
}

impl<T, G: Single> ClaimCell<T, G> {
    /// Move `value` into the cell, for the right the cell names; it is free from
    /// now on. There is one such right, so nothing refuses it:
    ///
    /// ```compile_fail,E0382
    /// use oer_portable_memory_placement::{ClaimCell, Program, Right};
    /// static CELL: ClaimCell<u32, Right<Program>> = ClaimCell::new();
    /// fn twice(right: Right<Program>) {
    ///     CELL.fill(right, 1);
    ///     CELL.fill(right, 2);
    /// }
    /// ```
    ///
    /// A cell that names a right is filled by it alone:
    ///
    /// ```compile_fail,E0599
    /// use oer_portable_memory_placement::{ClaimCell, Program, Right};
    /// static CELL: ClaimCell<u32, Right<Program>> = ClaimCell::new();
    /// CELL.install(1);
    /// ```
    ///
    /// ```
    /// use oer_portable_memory_placement::{ClaimCell, Program, Right};
    /// static CELL: ClaimCell<u32, Right<Program>> = ClaimCell::new();
    /// fn once(right: Right<Program>) {
    ///     CELL.fill(right, 1);
    /// }
    /// ```
    pub fn fill(&self, right: G, value: T) {
        drop(right);
        // SAFETY: a value of `G` comes to be once in the program's life
        // (`Single`) and is used up here, and nothing else fills a cell that names
        // one: this is the one write of the place. The state is still EMPTY, which
        // no other call leaves, so no reference to the place exists.
        unsafe { (*self.value.get()).write(value) };
        // ORDERING: Release: the value written above is seen by the claim that
        // takes FREE with `Acquire`.
        self.state.store(FREE, Ordering::Release);
    }
}

impl<T, G> ClaimCell<T, G> {
    /// The empty cell.
    pub const fn new() -> Self {
        Self {
            state: AtomicU8::new(EMPTY),
            value: UnsafeCell::new(MaybeUninit::uninit()),
            right: PhantomData,
        }
    }

    /// Run `f` on the value, which is free again when `f` returns. Never
    /// waits.
    ///
    /// When `f` unwinds, the value stays lent: later callers are refused.
    ///
    /// # Errors
    ///
    /// The cell is empty, lent now, or taken or sealed for good.
    #[inline(always)]
    pub fn lend<R>(&self, f: impl FnOnce(&mut T) -> R) -> Result<R, Claim> {
        self.claim(LENT)?;
        Ok(self.lent(f))
    }

    /// The loan of a cell whose exchange from FREE to LENT succeeded for the caller,
    /// this module's [`Self::lend`] and [`Self::visit`].
    #[inline(always)]
    fn lent<R>(&self, f: impl FnOnce(&mut T) -> R) -> R {
        // SAFETY: the exchange from FREE to LENT succeeded for this call
        // alone, and no other exchange admits a caller until LENT returns to
        // FREE below, after the borrow of `f` ended: this reference is the
        // only one to the place.
        let place = unsafe { &mut *self.value.get() };
        // SAFETY: FREE was stored (Release) only after the value was written,
        // and this call observed it (Acquire): the place holds the value.
        let result = f(unsafe { place.assume_init_mut() });
        // ORDERING: Release: what `f` wrote to the value is seen by the next
        // claim, which takes FREE with `Acquire`.
        self.state.store(FREE, Ordering::Release);
        result
    }

    /// Run `f` on the value where it is free, and nothing where the cell is empty or
    /// another holds it: what an interrupt's entry does, which may come before the
    /// value or inside its loan and has nothing to do then. Never waits.
    #[inline(always)]
    pub fn visit(&self, f: impl FnOnce(&mut T)) {
        self.visit_or(f, || ());
    }

    /// As [`Self::visit`], and `empty` where the cell has held no value yet.
    #[inline(always)]
    pub fn visit_or(&self, f: impl FnOnce(&mut T), empty: impl FnOnce()) {
        match self.claim(LENT) {
            Ok(()) => self.lent(f),
            Err(Claim::Empty) => empty(),
            Err(Claim::Lent | Claim::Kept) => {}
        }
    }

    /// Move the value out for good; the cell never lends again. Never
    /// waits.
    ///
    /// # Errors
    ///
    /// The cell is empty, lent now, or taken or sealed before.
    pub fn take(&self) -> Result<T, Claim> {
        self.claim(TAKEN)?;
        // SAFETY: the exchange from FREE to TAKEN succeeded for this call
        // alone and no exchange leaves TAKEN: no other reference to the
        // place exists, now or later.
        let place = unsafe { &*self.value.get() };
        // SAFETY: FREE followed the value's write, so the place holds it; it
        // is read out once here and never reached again, dropped or not.
        Ok(unsafe { place.assume_init_read() })
    }

    /// Keep the value in the cell for good and run `f` on it, once; the
    /// cell never lends again. Never waits.
    ///
    /// # Errors
    ///
    /// The cell is empty, lent now, or taken or sealed before.
    #[inline(always)]
    pub fn seal<R>(&self, f: impl FnOnce(&mut T) -> R) -> Result<R, Claim> {
        self.claim(SEALED)?;
        // SAFETY: the exchange from FREE to SEALED succeeded for this call
        // alone and no exchange leaves SEALED, so this is the last and only
        // reference to the place.
        let place = unsafe { &mut *self.value.get() };
        // SAFETY: FREE followed the value's write, so the place holds it.
        Ok(f(unsafe { place.assume_init_mut() }))
    }

    /// Keep the value in the cell for good for `key` and run `f` on it; a
    /// later call with the same key reaches it again, one call at a time,
    /// and no other key or claim ever does. Never waits.
    ///
    /// # Errors
    ///
    /// The cell is empty, lent now (to a lend or to an enclosing call of
    /// this key), taken, sealed, or held for another key.
    #[inline(always)]
    pub fn hold<R>(&self, key: HoldKey, f: impl FnOnce(&mut T) -> R) -> Result<Held<R>, Claim> {
        let ours = held(key);
        // ORDERING: Acquire on success: pairs with the `Release` store of FREE
        // (the install's write, a lend's end) or of `ours` (this key's last
        // call), so the value is the one written. Acquire on failure, stronger
        // than it needs: the state found decides only the refusal or the
        // second exchange, which takes its own `Acquire`.
        let first =
            match self
                .state
                .compare_exchange(FREE, ours + 1, Ordering::Acquire, Ordering::Acquire)
            {
                Ok(_) => true,
                Err(found) if found == ours => {
                    // ORDERING: Acquire on success: pairs with the `Release`
                    // store of `ours` at this key's last call. Acquire on
                    // failure, stronger than it needs: a failure is a refusal
                    // and reads nothing.
                    match self.state.compare_exchange(
                        ours,
                        ours + 1,
                        Ordering::Acquire,
                        Ordering::Acquire,
                    ) {
                        Ok(_) => false,
                        Err(_) => return Err(Claim::Kept),
                    }
                }
                Err(EMPTY | INSTALLING) => return Err(Claim::Empty),
                Err(found) if found == LENT || found == ours + 1 => return Err(Claim::Lent),
                Err(_) => return Err(Claim::Kept),
            };
        // SAFETY: the exchange to `ours + 1` succeeded for this call alone;
        // no other exchange admits a caller until `ours` is stored below, so
        // this reference is the only one to the place.
        let place = unsafe { &mut *self.value.get() };
        // SAFETY: the exchange came from FREE, stored after the value was
        // written, or from `ours`, stored by this method after a borrow of
        // the written value ended: the place holds the value.
        let value = f(unsafe { place.assume_init_mut() });
        // ORDERING: Release: what `f` wrote is seen by this key's next call,
        // whose exchange from `ours` takes `Acquire`.
        self.state.store(ours, Ordering::Release);
        Ok(Held { value, first })
    }

    /// Move the cell from FREE to `next`, or say why not.
    #[inline(always)]
    fn claim(&self, next: u8) -> Result<(), Claim> {
        // ORDERING: Acquire on success: pairs with the `Release` store of FREE,
        // so the value written before it is seen. Acquire on failure, stronger
        // than it needs: the state found names the refusal and nothing is read.
        match self
            .state
            .compare_exchange(FREE, next, Ordering::Acquire, Ordering::Acquire)
        {
            Ok(_) => Ok(()),
            Err(EMPTY | INSTALLING) => Err(Claim::Empty),
            Err(LENT) => Err(Claim::Lent),
            Err(_) => Err(Claim::Kept),
        }
    }
}

impl<T, G> Default for ClaimCell<T, G> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T, G> Drop for ClaimCell<T, G> {
    fn drop(&mut self) {
        let state = *self.state.get_mut();
        if matches!(state, FREE | SEALED) || state >= HELD {
            // SAFETY: FREE, SEALED and the held states hold the initialized
            // value, which no reference reaches once the cell itself is
            // dropped.
            unsafe { self.value.get_mut().assume_init_drop() };
        }
    }
}
