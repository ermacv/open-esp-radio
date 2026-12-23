#![expect(
    unsafe_code,
    reason = "a level task's place is a static that its line's entry and its owner enter at disjoint times"
)]
//! A level task's place, in its static, and the operations on it: the
//! bind, which gives the owner's handle once with the proof of rest; a
//! start, which takes that proof; the entry's one operation, which makes,
//! polls and drops the future and sends the output; the end, which gives
//! the output with its proof; and the return to rest, which takes that
//! proof and gives the proof of rest again. The owner's handle stays in its
//! owner's place: every transition takes it by `&mut`, and the order is kept
//! by the two zero-sized proofs.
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
//! - [`LevelOwner::ended`] (safe): the end's hand-over is the owner's end of
//!   a queue the entry sends on.
//! - [`LevelOwner::rest`] (`unsafe`): the line is disabled now, by its
//!   holder's store before the call, so no entry runs while it writes.
//! - [`level_pend_at`] (`unsafe`): `data` is a bound place's
//!   [`wake_data`](LevelPlace::wake_data), the word of a level waker.

use core::cell::{Cell, UnsafeCell};
use core::marker::PhantomData;
use core::mem::MaybeUninit;
use core::pin::Pin;
use core::task::Poll;

use super::LevelHost;
use crate::Given;
use crate::task::Wakes;
use oer_portable_memory_hand_over::{WakingSpscQueue, WakingSpscReceiver, WakingSpscSender};

/// What a level task's place holds now. `Started`: the start's slot holds a
/// start. `Running`: the storage holds the future, made around the handle of
/// that start and dropped there. An ended task's output is in the end's
/// hand-over.
#[derive(Clone, Copy)]
enum Stage {
    Empty,
    Started,
    Running,
    Ended,
}

/// A level task's static place: its stage, its start's slot, its future's storage, the pend of
/// its line (a level waker's data is the slot's address) and the one-slot
/// hand-over of its end, which carries the output.
///
/// Its type is its host's, so no other host has it: what a proof or an entry
/// of one host says is about this place alone.
pub struct LevelPlace<H: LevelHost> {
    stage: Cell<Stage>,
    start: UnsafeCell<MaybeUninit<H::Start>>,
    future: UnsafeCell<MaybeUninit<H::Future<'static>>>,
    pend: UnsafeCell<MaybeUninit<PendOf<H>>>,
    end: UnsafeCell<WakingSpscQueue<H::Output, 1>>,
    sender: UnsafeCell<MaybeUninit<WakingSpscSender<'static, H::Output, 1>>>,
}

/// The pend of host `H`'s line.
type PendOf<H> = <<H as LevelHost>::Binding as Wakes>::LevelPend;

// SAFETY: the parts are entered only through the operations of this module,
// each under its contract (module docs): the stage, the start and the future by the
// entry while the line is enabled and by the owner's handle while it is
// disabled, never both; the pend's slot written by the bind once, before any
// other use, and only read after it, from any context (`P: Sync`); the end
// split once by the bind, its sender the entry's, its receiver the owner's.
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

/// The proof that level task `H`'s future returned and its output was
/// taken: made only by [`LevelLine::ended`](super::LevelLine::ended).
/// Zero-sized; neither `Copy` nor `Clone`.
#[must_use = "a task returns to rest only with the proof of its end"]
pub struct Ended<H> {
    _host: PhantomData<fn() -> H>,
}

impl<H: LevelHost> LevelPlace<H> {
    /// The empty place.
    pub const fn new() -> Self {
        const {
            if align_of::<MaybeUninit<PendOf<H>>>() < 2 {
                panic!("a pend's slot is aligned to two: a level waker's word is even")
            }
        };
        Self {
            stage: Cell::new(Stage::Empty),
            start: UnsafeCell::new(MaybeUninit::uninit()),
            future: UnsafeCell::new(MaybeUninit::uninit()),
            pend: UnsafeCell::new(MaybeUninit::uninit()),
            end: UnsafeCell::new(WakingSpscQueue::new()),
            sender: UnsafeCell::new(MaybeUninit::uninit()),
        }
    }

    /// Bind the place: the line's pend into its slot, the end's hand-over
    /// split; the owner's handle, and the proof of its rest.
    ///
    /// # Safety
    ///
    /// Called once an image, before any other operation on the place.
    pub(super) unsafe fn bind(&'static self, pend: PendOf<H>) -> Bound<H> {
        // SAFETY: the caller's contract: no other access to the place exists
        // or has existed, so this is the only reference to the pend's slot.
        let pend_slot = unsafe { &mut *self.pend.get() };
        pend_slot.write(pend);
        // SAFETY: the same, for the end's channel.
        let channel = unsafe { &mut *self.end.get() };
        let (sender, end) = channel.split();
        // SAFETY: the same, for the sender's slot.
        let sender_slot = unsafe { &mut *self.sender.get() };
        sender_slot.write(sender);
        (
            LevelOwner { place: self, end },
            Resting { _host: PhantomData },
        )
    }

    /// The word of a level waker of this place: the pend slot's address,
    /// even by the slot's alignment.
    pub(super) const fn wake_data(&'static self) -> *const () {
        self.pend.get().cast_const().cast::<()>()
    }

    /// One entry of the task's line: a start made into the future in the
    /// place by `make`; a running future polled by `poll`; at its end the
    /// future dropped in place, the stage ended and the output sent. An
    /// entry that finds the place empty or ended does nothing.
    ///
    /// # Safety
    ///
    /// Called only by the task's line's entry, after the place's bind. The
    /// start's handle does not outlive the future `make` gives: `make` is
    /// [`LevelHost::make`], generic over its lifetime.
    pub(super) unsafe fn enter(
        &'static self,
        make: impl FnOnce(Given<'static, H::Start>) -> H::Future<'static>,
        poll: impl FnOnce(Pin<&mut H::Future<'static>>) -> Poll<H::Output>,
    ) {
        match self.stage.get() {
            Stage::Started => {
                self.stage.set(Stage::Running);
                // SAFETY: the stage was `Started`, so the slot holds a start
                // no handle took. The owner writes the slot next at a start,
                // which needs the proof of rest, after this future's drop; and
                // the handle does not outlive the future (the caller's
                // contract).
                self.make_in_place(unsafe { Given::of(&self.start) }, make);
            }
            Stage::Running => {}
            Stage::Empty | Stage::Ended => return,
        }
        // SAFETY: the entry's call alone reaches the storage while the stage
        // is `Running`, so this reference to it is the only one.
        let storage = unsafe { &mut *self.future.get() };
        // SAFETY: the stage is `Running`, so the storage holds the future.
        let future = unsafe { storage.assume_init_mut() };
        // SAFETY: the future lies in the static place and is never moved: it
        // is made there and dropped there.
        let future = unsafe { Pin::new_unchecked(future) };
        if let Poll::Ready(output) = poll(future) {
            self.drop_in_place();
            self.stage.set(Stage::Ended);
            // SAFETY: only the entry uses the sender's slot, so this
            // reference to it is the only one.
            let slot = unsafe { &mut *self.sender.get() };
            // SAFETY: the bind wrote the sender.
            let sender = unsafe { slot.assume_init_mut() };
            // The slot is free: one output a start, and the next start needs
            // the proof of rest, which the return to rest gives only for the
            // proof of the end, made only with the output received.
            if let Some(permit) = sender.try_reserve() {
                permit.send(output);
            }
        }
    }

    /// The future made in its storage around the start's handle. Never
    /// inlined: a future the compiler assembles in this frame before it is
    /// written stays out of the entry's.
    #[inline(never)]
    fn make_in_place(
        &self,
        start: Given<'static, H::Start>,
        make: impl FnOnce(Given<'static, H::Start>) -> H::Future<'static>,
    ) {
        // SAFETY: the entry's call (`enter`), which holds no reference to the
        // storage now; the write drops nothing, the last future being dropped
        // at its end.
        unsafe { &mut *self.future.get() }.write(make(start));
    }

    /// The future dropped in its storage, after its end. Never inlined: a
    /// large future's state-dependent drop stays out of the entry's frame.
    #[inline(never)]
    fn drop_in_place(&self) {
        // SAFETY: the entry's call (`enter`) after the future returned: no
        // reference to the storage exists.
        let storage = unsafe { &mut *self.future.get() };
        // SAFETY: the stage is still `Running`, so the storage holds the
        // future; it is dropped once and the storage not touched again.
        unsafe { storage.assume_init_drop() };
    }
}

impl<H: LevelHost> LevelOwner<H> {
    /// Write `start` into the place, taking the proof of its rest. The
    /// task's line is enabled by its holder after this.
    pub fn start(&mut self, _resting: Resting<H>, start: H::Start) {
        // SAFETY: the proof of rest exists only while the line is disabled
        // (the bind leaves it so, `rest`'s contract leaves it so), so no
        // entry runs while the owner writes the slot; the last future is
        // dropped, and its start's handle with it.
        unsafe { &mut *self.place.start.get() }.write(start);
        self.place.stage.set(Stage::Started);
    }

    /// The task's end: once its future returned, its output and the proof.
    ///
    /// It belongs between a start and its retirement: at rest no future runs
    /// and nothing ends it.
    pub async fn ended(&mut self) -> (Ended<H>, H::Output) {
        loop {
            if let Some(output) = self.end.try_receive() {
                return (Ended { _host: PhantomData }, output);
            }
            self.end.ready().await;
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
    // SAFETY: the caller's contract: `data` is the pend slot of a `'static`
    // bound place, never written again after its bind.
    let slot = unsafe { &*data.cast::<MaybeUninit<P>>() };
    // SAFETY: the bind wrote the pend.
    unsafe { slot.assume_init_ref() }
}
