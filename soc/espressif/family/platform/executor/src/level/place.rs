#![expect(
    unsafe_code,
    reason = "a level task's place is a static that its line's entry and its owner enter at disjoint times"
)]
//! A level task's place, in its static, and the operations on it: the
//! bind, which gives the owner's handle once with the proof of rest; a
//! start, which takes that proof; the entry's one operation, which makes,
//! polls and drops the future and sends the output; the end, which takes the
//! proof of the start and gives the output with its own; and the return to
//! rest, which takes that proof and gives the proof of rest again. The
//! owner's handle stays in its owner's place: every transition takes it by
//! `&mut`, and the order is kept by the three zero-sized proofs.
//!
//! Who may call each operation is its contract:
//!
//! - [`LevelPlace::bind`] (`unsafe`): once an image, before any other use of
//!   the place. Its caller's token proves it.
//! - [`LevelOwner::start`] (safe): it takes [`Resting`], which exists
//!   only while the task's line is disabled, so no entry runs while it
//!   writes.
//! - [`LevelPlace::enter`] (`unsafe`): only the line's entry, which runs only
//!   while the line is enabled, when the owner's handle is running and does
//!   not touch the stage; its one call is proved by the vector's witness.
//! - [`LevelOwner::try_ended`] (safe): the end's hand-over is the owner's end of
//!   a queue the entry sends on.
//! - [`LevelOwner::rest`] (`unsafe`): the line is disabled now, by its
//!   holder's store before the call, so no entry runs while it writes.
//! - [`level_pend_at`] (`unsafe`): `data` is a bound place's
//!   [`wake_data`](LevelPlace::wake_data), the word of a level waker.

use core::cell::{Cell, UnsafeCell};
use core::marker::PhantomData;
use core::mem::MaybeUninit;
use core::pin::Pin;
use core::task::{Context, Poll};

use super::LevelHost;
use crate::task::Wakes;
use crate::turn::{Slot, turn};
use oer_portable_memory_hand_over::{WakingSpscQueue, WakingSpscReceiver, WakingSpscSender};

/// The most of a start or of an output that crosses a level: two machine words.
const CROSSES: usize = 2 * size_of::<usize>();

/// What a level task's place holds now. An ended task's output is in the end's
/// hand-over.
enum Stage<S> {
    Empty,
    /// A start, of which the next entry makes the future.
    Started(S),
    /// The storage holds the future, made there and dropped there.
    Running,
    Ended,
}

/// A level task's static place: its stage with its start, its future's storage, the pend of
/// its line (a level waker's data is the slot's address) and the one-slot
/// hand-over of its end, which carries the output to a task that the level interrupts and
/// never the other way: an ordinary waker tells it.
///
/// Its type is its host's, so no other host has it: what a proof or an entry
/// of one host says is about this place alone.
pub struct LevelPlace<H: LevelHost> {
    stage: Cell<Stage<H::Start>>,
    future: UnsafeCell<MaybeUninit<H::Future>>,
    bound: UnsafeCell<MaybeUninit<BoundLine<H>>>,
    end: UnsafeCell<WakingSpscQueue<H::Output, 1>>,
}

/// What the bind writes, once. The pend is the first: its address is a level waker's word.
#[repr(C)]
struct BoundLine<H: LevelHost> {
    pend: PendOf<H>,
    /// The entry's end of the end's hand-over.
    sender: WakingSpscSender<'static, H::Output, 1>,
}

/// The pend of host `H`'s line.
type PendOf<H> = <<H as LevelHost>::Binding as Wakes>::LevelPend;

// SAFETY: the parts are entered only through the operations of this module,
// each under its contract (module docs): the stage and the future by the
// entry while the line is enabled and by the owner's handle while it is
// disabled, never both; the bound line written by the bind once, before any
// other use: its pend is only read after that, from any context (`P: Sync`), its
// sender is the entry's alone; the end
// split once by the bind, its receiver the owner's.
// The start and the output cross between the entry and the owner (`Send`, by
// `LevelHost`), the pend is shared (`Sync`, by `TaskLinePend`); the future is
// made, polled and dropped by the entry alone.
unsafe impl<H: LevelHost> Sync for LevelPlace<H> {}

impl<H: LevelHost> Default for LevelPlace<H> {
    fn default() -> Self {
        Self::new()
    }
}

/// The owner's handle of a level task's place: its end's receiver. It stays
/// in its owner's place; neither `Copy` nor `Clone`.
pub struct LevelOwner<H: LevelHost> {
    place: &'static LevelPlace<H>,
    end: WakingSpscReceiver<'static, H::Output, 1>,
}

/// What a bind gives: the owner's handle and the proof of its rest.
type Bound<H> = (LevelOwner<H>, Resting<H>);

/// The proof that level task `H`'s place is at rest: its stage empty, its
/// line disabled and its pending byte cleared. Made by the bind and by a
/// retirement; a start takes it. Zero-sized; neither `Copy` nor `Clone`.
#[must_use = "a task is started only with the proof of its rest"]
pub struct Resting<H> {
    _host: PhantomData<fn() -> H>,
}

/// The proof that level task `H` was started and that its end was not taken: made by a start, spent by
/// the end's take. Let go, it leaves the task to run, and nobody retires it: a program whose task runs
/// for its whole life does so. Zero-sized; neither `Copy` nor `Clone`.
pub struct Running<H> {
    _host: PhantomData<fn() -> H>,
}

/// The proof that level task `H`'s future returned and its output was
/// taken: made only by [`LevelLine::try_ended`](super::LevelLine::try_ended).
/// Zero-sized; neither `Copy` nor `Clone`.
#[must_use = "a task returns to rest only with the proof of its end"]
pub struct Ended<H> {
    _host: PhantomData<fn() -> H>,
}

impl<H: LevelHost> LevelPlace<H> {
    /// The empty place.
    pub const fn new() -> Self {
        const {
            if align_of::<BoundLine<H>>() < 2 {
                panic!("a bound line is aligned to two: a level waker's word is even")
            }
            if size_of::<H::Start>() > CROSSES || size_of::<H::Output>() > CROSSES {
                panic!(
                    "a level task's start and its output are two words at most: a larger one stays in \
                     its place and crosses as the place's handle (`placement::Occupied`)"
                )
            }
        };
        Self {
            stage: Cell::new(Stage::Empty),
            future: UnsafeCell::new(MaybeUninit::uninit()),
            bound: UnsafeCell::new(MaybeUninit::uninit()),
            end: UnsafeCell::new(WakingSpscQueue::new()),
        }
    }

    /// Bind the place: the end's hand-over split, its sender and the line's pend into their
    /// slot; the owner's handle, and the proof of its rest.
    ///
    /// # Safety
    ///
    /// Called once an image, before any other operation on the place.
    pub(super) unsafe fn bind(&'static self, pend: PendOf<H>) -> Bound<H> {
        // SAFETY: the caller's contract: no other access to the place exists
        // or has existed, so this is the only reference to the bound line's slot.
        let bound = unsafe { &mut *self.bound.get() };
        // SAFETY: the same, for the end's channel.
        let channel = unsafe { &mut *self.end.get() };
        let (sender, end) = channel.split();
        bound.write(BoundLine { pend, sender });
        (
            LevelOwner { place: self, end },
            Resting { _host: PhantomData },
        )
    }

    /// The word of a level waker of this place: the bound line's address,
    /// even by its alignment.
    pub(super) const fn wake_data(&'static self) -> *const () {
        self.bound.get().cast_const().cast::<()>()
    }

    /// One entry of the task's line: a start made into the future in the
    /// place by `make`; a running future polled by `poll`; at its end the
    /// future dropped in place, the stage ended and the output sent. An
    /// entry that finds the place empty or ended does nothing.
    ///
    /// # Safety
    ///
    /// Called only by the task's line's entry, after the place's bind.
    pub(super) unsafe fn enter(
        &'static self,
        make: impl FnOnce(H::Start) -> H::Future,
        poll: impl FnOnce(Pin<&mut H::Future>) -> Poll<H::Output>,
    ) {
        let slot = match self.stage.replace(Stage::Running) {
            Stage::Started(start) => Slot::Started(start),
            Stage::Running => Slot::Live,
            rests @ (Stage::Empty | Stage::Ended) => {
                self.stage.set(rests);
                return;
            }
        };
        let bound = self.bound.get().cast::<BoundLine<H>>();
        // SAFETY: the place is bound (the caller's contract), and the entry's call alone
        // reaches the sender; a level waker reads the pend beside it and no more.
        let sender = unsafe { &mut (*bound).sender };
        // SAFETY: the entry's call alone reaches the storage, and at `Running` it holds
        // the future that an earlier entry made.
        unsafe {
            turn(&self.future, slot, make, poll, |output| {
                self.stage.set(Stage::Ended);
                // The end's sender is the entry's alone. Its place is free: one
                // output a start, and the next start needs the proof of rest,
                // which the return to rest gives only for the proof of the
                // end, made only with the output received.
                if let Some(permit) = sender.try_reserve() {
                    permit.send(output);
                }
            })
        };
    }
}

impl<H: LevelHost> LevelOwner<H> {
    /// Write `start` into the place, taking the proof of its rest: no entry runs while the
    /// owner writes, for the line is disabled as long as the proof exists. The
    /// task's line is enabled by its holder after this.
    pub fn start(&mut self, _resting: Resting<H>, start: H::Start) -> Running<H> {
        self.place.stage.set(Stage::Started(start));
        Running { _host: PhantomData }
    }

    /// Whether the end of the running task is there; if not, `cx` hears of it. It takes nothing.
    pub fn poll_arrived(&self, _running: &Running<H>, cx: &mut Context<'_>) -> Poll<()> {
        self.end.poll_ready(cx)
    }

    /// The task's end: if its future returned, its output and the proof.
    ///
    /// # Errors
    ///
    /// It runs still.
    pub fn try_ended(&mut self, running: Running<H>) -> Result<(Ended<H>, H::Output), Running<H>> {
        match self.end.try_receive() {
            Some(output) => Ok((Ended { _host: PhantomData }, output)),
            None => Err(running),
        }
    }

    /// The ended task's place empty again, taking the proof of its end: the
    /// proof of its rest.
    ///
    /// # Safety
    ///
    /// The task's line is disabled now, by its holder's store before the
    /// call.
    pub unsafe fn rest(&mut self, _ended: Ended<H>) -> Resting<H> {
        // No entry runs (the caller's contract); the proof says the entry left
        // the stage `Ended`.
        self.place.stage.set(Stage::Empty);
        Resting { _host: PhantomData }
    }
}

/// The pend of the level task place whose waker word is `data`.
///
/// # Safety
///
/// `data` is [`LevelPlace::wake_data`] of a bound place whose pend is a `P`.
pub unsafe fn level_pend_at<P>(data: *const ()) -> &'static P {
    // SAFETY: the caller's contract: `data` is the bound line of a `'static` place, whose first
    // part the pend is; the bind wrote it, and nothing writes it again.
    unsafe { &*data.cast::<P>() }
}
