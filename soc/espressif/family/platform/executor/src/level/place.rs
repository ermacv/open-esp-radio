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
//! - [`LevelOwner::start`] (safe): it takes [`LevelIdle`], which exists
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

use core::cell::UnsafeCell;
use core::future::Future;
use core::marker::PhantomData;
use core::mem::MaybeUninit;
use core::pin::Pin;
use core::task::Poll;

use oer_portable_hand_over::{WakingSpscQueue, WakingSpscReceiver, WakingSpscSender};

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

/// The kind of a stage, read before the entry branches on it.
#[derive(Clone, Copy)]
enum Kind {
    Start,
    Running,
    Idle,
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

/// The owner's handle of a level task's place: its end's receiver. It stays
/// in its owner's place; neither `Copy` nor `Clone`.
pub struct LevelOwner<S: 'static, F: 'static, O: 'static, P: 'static> {
    place: &'static LevelPlace<S, F, O, P>,
    end: WakingSpscReceiver<'static, O, 1>,
}

/// What a bind gives: the owner's handle and the proof of its rest.
type Bound<S, F, O, P> = (LevelOwner<S, F, O, P>, LevelIdle<S, F, O, P>);

/// The place a proof names, by type.
type PlaceBrand<S, F, O, P> = fn() -> *const LevelPlace<S, F, O, P>;

/// The proof that a level task's place is at rest: its stage empty and its
/// line disabled. Made by the bind and by [`LevelOwner::rest`]; a start
/// takes it. Zero-sized; neither `Copy` nor `Clone`.
#[must_use = "a task is started only with the proof of its rest"]
pub struct LevelIdle<S, F, O: 'static, P> {
    _place: PhantomData<PlaceBrand<S, F, O, P>>,
}

/// The proof that a level task's future returned and its output was taken:
/// made only by [`LevelOwner::ended`]. Zero-sized; neither `Copy` nor
/// `Clone`.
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
    /// split; the owner's handle, and the proof of its rest.
    ///
    /// # Safety
    ///
    /// Called once an image, before any other operation on the place.
    pub unsafe fn bind(&'static self, pend: P) -> Bound<S, F, O, P> {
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
            LevelIdle {
                _place: PhantomData,
            },
        )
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
        let kind = match unsafe { &*self.stage.get() } {
            Stage::Start(_) => Kind::Start,
            Stage::Running => Kind::Running,
            Stage::Empty | Stage::Ended => Kind::Idle,
        };
        match kind {
            Kind::Start => self.make_in_place(make),
            Kind::Running => {}
            Kind::Idle => return,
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
            // SAFETY: as above; the future's reference ended with the poll.
            unsafe { *self.stage.get() = Stage::Ended };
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

    /// The future made in its storage from the start the stage holds: the
    /// stage `Running`. Never inlined, so that a future assembled in this
    /// frame before it is written stays out of the entry's; the start is read
    /// from the stage here, not passed by value.
    #[inline(never)]
    fn make_in_place(&self, make: impl FnOnce(S) -> F) {
        // SAFETY: the entry's call (`enter`), which holds no reference to the
        // stage now, so this reference to it is the only one.
        let stage = unsafe { &mut *self.stage.get() };
        if let Stage::Start(start) = core::mem::replace(stage, Stage::Running) {
            // SAFETY: the same call; no reference to the storage exists.
            let storage = unsafe { &mut *self.future.get() };
            // SAFETY: the stage was `Start`, so the storage holds no future:
            // the write drops nothing.
            unsafe { storage.as_mut_ptr().write(make(start)) };
        }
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

impl<S: 'static, F: 'static, O: 'static, P: 'static> LevelOwner<S, F, O, P> {
    /// Write `start` into the place, taking the proof of its rest. The
    /// task's line is enabled by its holder after this.
    pub fn start(&mut self, _idle: LevelIdle<S, F, O, P>, start: S) {
        // SAFETY: the proof of rest exists only while the line is disabled
        // (the bind leaves it so, `rest`'s contract leaves it so), so no
        // entry runs while the owner writes the stage.
        unsafe { *self.place.stage.get() = Stage::Start(start) };
    }

    /// The task's end: once its future returned, its output and the proof.
    ///
    /// It belongs between a start and its retirement: at rest no future runs
    /// and nothing ends it.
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

    /// The ended task's place empty again, taking the proof of its end: the
    /// proof of its rest.
    ///
    /// # Safety
    ///
    /// The task's line is disabled now, by its holder's store before the
    /// call.
    pub unsafe fn rest(&mut self, _ended: LevelEnded<S, F, O, P>) -> LevelIdle<S, F, O, P> {
        // SAFETY: the caller's contract: the line is disabled, so no entry
        // runs; the proof says the entry left the stage `Ended`.
        unsafe { *self.place.stage.get() = Stage::Empty };
        LevelIdle {
            _place: PhantomData,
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
    // bound place, never written again after its bind.
    let slot = unsafe { &*data.cast::<MaybeUninit<P>>() };
    // SAFETY: the bind wrote the pend.
    unsafe { slot.assume_init_ref() }
}
