#![allow(
    unsafe_code,
    reason = "a level task's place is a static that its line's entry and its owner enter at disjoint times"
)]
//! A level task's place, in its static, and the operations on it: the
//! bind, which gives the owner's resting handle once; a start, which makes
//! it running; the entry's one operation, which makes, polls and drops the
//! future and sends the output; the end, which gives the output with its
//! proof; and the return to rest.
//!
//! Who may call each operation is its contract:
//!
//! - [`LevelPlace::bind`] (`unsafe`): once an image, before any other use of
//!   the place. Its caller's token proves it.
//! - [`LevelResting::start`] (safe): a resting handle exists only while the
//!   task's line is disabled, so no entry runs while it writes.
//! - [`LevelPlace::enter`] (`unsafe`): only the line's entry, which runs only
//!   while the line is enabled, when the owner's handle is running and does
//!   not touch the stage; its one call is proved by the vector's witness.
//! - [`LevelRunning::ended`] (safe): the end's hand-over is the owner's end of a
//!   queue the entry sends on.
//! - [`LevelRunning::rest`] (`unsafe`): the line is disabled now, by its holder's
//!   store before the call, so no entry runs while it writes.
//! - [`level_pend_at`] (`unsafe`): `data` is a bound place's
//!   [`wake_data`](LevelPlace::wake_data), the word of a level waker.

use core::cell::UnsafeCell;
use core::future::Future;
use core::marker::PhantomData;
use core::mem::MaybeUninit;
use core::pin::Pin;
use core::task::Poll;

use crate::{WakingSpscQueue, WakingSpscReceiver, WakingSpscSender};

/// What a level task's place holds now. A start lies in the stage; the
/// future of a running task lies beside it, in the place's own storage,
/// written there from the start and dropped there, so that a future of tens
/// of kilobytes crosses no frame: `Running` is exactly when the storage holds
/// it. An ended task's output is in the end's hand-over.
enum Stage<S> {
    Empty,
    Start(S),
    Running,
    Ended,
}

/// A level task's static place: its stage, its future's storage, the pend of
/// its line (a level waker's data is the slot's address) and the one-slot
/// hand-over of its end, which carries the output.
pub struct LevelPlace<S, F, O: 'static, P> {
    stage: UnsafeCell<Stage<S>>,
    future: UnsafeCell<MaybeUninit<F>>,
    pend: UnsafeCell<MaybeUninit<P>>,
    end: UnsafeCell<WakingSpscQueue<O, 1>>,
    sender: UnsafeCell<MaybeUninit<WakingSpscSender<'static, O, 1>>>,
}

// SAFETY: the parts are entered only through the operations of this module,
// each under its contract (module docs): the stage and the future by the
// entry while the line is enabled and by the owner's handle while it is
// disabled, never both; the pend's slot written by the bind once, before any
// other use, and only read after it, from any context (`P: Sync`); the end
// split once by the bind, its sender the entry's, its receiver the owner's.
// `S` and `O` cross between the entry and the owner (`Send`); `F` is made,
// polled and dropped by the entry alone.
unsafe impl<S: Send, F, O: Send + 'static, P: Sync> Sync for LevelPlace<S, F, O, P> {}

impl<S, F, O: 'static, P> Default for LevelPlace<S, F, O, P> {
    fn default() -> Self {
        Self::new()
    }
}

/// The owner's handle of a level task at rest: its line disabled. Neither
/// `Copy` nor `Clone`.
#[must_use = "a task's place is started and retired only through its handle"]
pub struct LevelResting<S: 'static, F: 'static, O: 'static, P: 'static> {
    place: &'static LevelPlace<S, F, O, P>,
    end: WakingSpscReceiver<'static, O, 1>,
}

/// The owner's handle of a level task started: its line enabled until the
/// holder disables it and returns to rest.
#[must_use = "a running task is retired only through this handle"]
pub struct LevelRunning<S: 'static, F: 'static, O: 'static, P: 'static> {
    place: &'static LevelPlace<S, F, O, P>,
    end: WakingSpscReceiver<'static, O, 1>,
}

/// The place a proof names, by type.
type PlaceBrand<S, F, O, P> = fn() -> *const LevelPlace<S, F, O, P>;

/// The proof that a level task's future returned and its output was taken:
/// made only by [`LevelRunning::ended`]. Zero-sized; neither `Copy` nor `Clone`.
#[must_use = "a task returns to rest only with the proof of its end"]
pub struct LevelEnded<S, F, O: 'static, P> {
    _place: PhantomData<PlaceBrand<S, F, O, P>>,
}

impl<S, F, O: 'static, P> LevelPlace<S, F, O, P> {
    /// The empty place.
    pub const fn new() -> Self {
        const {
            if align_of::<MaybeUninit<P>>() < 2 {
                panic!("a pend's slot is aligned to two: a level waker's word is even")
            }
        };
        Self {
            stage: UnsafeCell::new(Stage::Empty),
            future: UnsafeCell::new(MaybeUninit::uninit()),
            pend: UnsafeCell::new(MaybeUninit::uninit()),
            end: UnsafeCell::new(WakingSpscQueue::new()),
            sender: UnsafeCell::new(MaybeUninit::uninit()),
        }
    }

    /// Bind the place: the line's pend into its slot, the end's hand-over
    /// split; the owner's handle at rest.
    ///
    /// # Safety
    ///
    /// Called once an image, before any other operation on the place.
    pub unsafe fn bind(&'static self, pend: P) -> LevelResting<S, F, O, P> {
        // SAFETY: the caller's contract: no other access to the place exists
        // or has existed, so these are the only references to its parts.
        let end = unsafe {
            (*self.pend.get()).write(pend);
            let (sender, receiver) = (*self.end.get()).split();
            (*self.sender.get()).write(sender);
            receiver
        };
        LevelResting { place: self, end }
    }

    /// The word of a level waker of this place: the pend slot's address,
    /// even by the slot's alignment.
    pub const fn wake_data(&'static self) -> *const () {
        self.pend.get().cast_const().cast::<()>()
    }

    /// One entry of the task's line: a start made into the future in the
    /// place by `make`; a running future polled by `poll`; at its end the
    /// future dropped in place, the stage ended and the output sent. An
    /// entry that finds the place empty or ended does nothing.
    ///
    /// # Safety
    ///
    /// Called only by the task's line's entry, after the place's bind.
    pub unsafe fn enter(
        &'static self,
        make: impl FnOnce(S) -> F,
        poll: impl FnOnce(Pin<&mut F>) -> Poll<O>,
    ) where
        F: Future<Output = O>,
    {
        // SAFETY: the caller's contract: the entry runs only while the line
        // is enabled, when the owner's handle is running and touches no part
        // the entry touches. Each reference to the stage in this call ends
        // in its own statement, before the next is made.
        match unsafe { &*self.stage.get() } {
            Stage::Start(_) => self.make_in_place(make),
            Stage::Running => {}
            Stage::Empty | Stage::Ended => return,
        }
        // SAFETY: the stage is `Running`, so the storage holds the future,
        // which lies in the static place and is never moved: it is made
        // there and dropped there.
        let future = unsafe { Pin::new_unchecked((*self.future.get()).assume_init_mut()) };
        if let Poll::Ready(output) = poll(future) {
            self.drop_in_place();
            // SAFETY: as above; the future's reference ended with the poll.
            unsafe { *self.stage.get() = Stage::Ended };
            // SAFETY: the bind wrote the sender, which only the entry uses.
            let sender = unsafe { (*self.sender.get()).assume_init_mut() };
            if let Some(permit) = sender.try_reserve() {
                permit.send(output);
            }
        }
    }

    /// The future made in its storage from the start the stage holds: the
    /// stage `Running`. Never inlined, so that a future assembled in this
    /// frame before it is written stays out of the entry's; the start is read
    /// from the stage here, not passed by value.
    #[inline(never)]
    fn make_in_place(&self, make: impl FnOnce(S) -> F) {
        // SAFETY: the entry's call (`enter`), which holds no reference to the
        // stage now; the stage was `Start`, so the storage holds no future.
        unsafe {
            if let Stage::Start(start) = core::mem::replace(&mut *self.stage.get(), Stage::Running)
            {
                (*self.future.get()).as_mut_ptr().write(make(start));
            }
        }
    }

    /// The future dropped in its storage, after its end. Never inlined: a
    /// large future's state-dependent drop stays out of the entry's frame.
    #[inline(never)]
    fn drop_in_place(&self) {
        // SAFETY: the entry's call (`enter`) after the future returned, the
        // stage still `Running`; the storage is not touched again.
        unsafe { (*self.future.get()).assume_init_drop() };
    }
}

impl<S: 'static, F: 'static, O: 'static, P: 'static> LevelResting<S, F, O, P> {
    /// Write `start` into the place: the task's handle running. Its line is
    /// enabled by its holder after this.
    pub fn start(self, start: S) -> LevelRunning<S, F, O, P> {
        // SAFETY: a resting handle exists only while the line is disabled
        // (the bind leaves it so, `LevelRunning::rest`'s contract leaves it so),
        // so no entry runs while the owner writes the stage.
        unsafe { *self.place.stage.get() = Stage::Start(start) };
        LevelRunning {
            place: self.place,
            end: self.end,
        }
    }
}

impl<S: 'static, F: 'static, O: 'static, P: 'static> LevelRunning<S, F, O, P> {
    /// The task's end: once its future returned, its output and the proof.
    pub async fn ended(&mut self) -> (LevelEnded<S, F, O, P>, O) {
        loop {
            if let Some(output) = self.end.try_receive() {
                return (
                    LevelEnded {
                        _place: PhantomData,
                    },
                    output,
                );
            }
            self.end.ready().await;
        }
    }

    /// The ended task's place empty again: the handle at rest.
    ///
    /// # Safety
    ///
    /// The task's line is disabled now, by its holder's store before the
    /// call.
    pub unsafe fn rest(self, _ended: LevelEnded<S, F, O, P>) -> LevelResting<S, F, O, P> {
        // SAFETY: the caller's contract: the line is disabled, so no entry
        // runs; the proof says the entry left the stage `Ended`.
        unsafe { *self.place.stage.get() = Stage::Empty };
        LevelResting {
            place: self.place,
            end: self.end,
        }
    }
}

/// The pend of the level task place whose waker word is `data`.
///
/// # Safety
///
/// `data` is [`LevelPlace::wake_data`] of a bound place whose pend is a `P`.
pub unsafe fn level_pend_at<P>(data: *const ()) -> &'static P {
    // SAFETY: the caller's contract: `data` is the pend slot of a `'static`
    // bound place, written by its bind and never written again.
    unsafe { (*data.cast::<MaybeUninit<P>>()).assume_init_ref() }
}
