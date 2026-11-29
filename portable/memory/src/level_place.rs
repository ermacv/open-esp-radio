#![allow(
    unsafe_code,
    reason = "a level task's place is a static that its line's entry and its owner enter at disjoint times"
)]
//! A level task's place, in its static: its stage, the storage of its
//! future, the slot of its line's bytes and the one-slot hand-over of its
//! end. This module holds the storage and its sharing; the protocol that
//! makes each access exclusive (the line's entry while the line is enabled,
//! its owner, strictly below it on its hart, while it is disabled; the
//! bytes' slot written once by the bind before the first enable) is the
//! executor's level module, which reaches the parts through raw pointers.

use core::cell::UnsafeCell;
use core::mem::MaybeUninit;

use crate::{WakingSpscQueue, WakingSpscSender};

/// What exists in a level task's place now. The future of a running task
/// lies beside the stage, in the place's own storage, written there from its
/// start and dropped there: `Running` is exactly when the storage holds it.
pub enum LevelStage<S, O> {
    Empty,
    Start(S),
    Running,
    Ended(O),
}

/// The end's one-slot hand-over: the entry sends, the owner receives.
pub type LevelEnd = WakingSpscQueue<(), 1>;

/// A level task's static place.
pub struct LevelPlace<S, F, O, W> {
    stage: UnsafeCell<LevelStage<S, O>>,
    future: UnsafeCell<MaybeUninit<F>>,
    bytes: UnsafeCell<MaybeUninit<W>>,
    end: UnsafeCell<LevelEnd>,
    sender: UnsafeCell<MaybeUninit<WakingSpscSender<'static, (), 1>>>,
}

// SAFETY: every part is reached only through the raw pointers below, under
// the executor's level protocol: the stage and the future by the entry while
// the line is enabled and by the owner while it is disabled, never both (the
// owner runs strictly below the entry on its hart, enables the line last in
// a start and disables it first in a retirement); the bytes' slot written
// once before the first enable and only read after it, from any context
// (`W: Sync`); the end split once by the bind, its sender the entry's, its
// receiver the owner's. `S` and `O` cross between the entry and the owner
// (`Send`); `F` is made, polled and dropped by the entry alone.
unsafe impl<S: Send, F, O: Send, W: Sync> Sync for LevelPlace<S, F, O, W> {}

impl<S, F, O, W> Default for LevelPlace<S, F, O, W> {
    fn default() -> Self {
        Self::new()
    }
}

impl<S, F, O, W> LevelPlace<S, F, O, W> {
    /// The empty place.
    pub const fn new() -> Self {
        Self {
            stage: UnsafeCell::new(LevelStage::Empty),
            future: UnsafeCell::new(MaybeUninit::uninit()),
            bytes: UnsafeCell::new(MaybeUninit::uninit()),
            end: UnsafeCell::new(WakingSpscQueue::new()),
            sender: UnsafeCell::new(MaybeUninit::uninit()),
        }
    }

    /// The stage.
    pub const fn stage(&self) -> *mut LevelStage<S, O> {
        self.stage.get()
    }

    /// The storage of the future.
    pub const fn future(&self) -> *mut MaybeUninit<F> {
        self.future.get()
    }

    /// The slot of the line's bytes: its address is a level waker's data.
    pub const fn bytes(&self) -> *mut MaybeUninit<W> {
        self.bytes.get()
    }

    /// The end's hand-over.
    pub const fn end(&self) -> *mut LevelEnd {
        self.end.get()
    }

    /// The slot of the end's sender.
    pub const fn sender(&self) -> *mut MaybeUninit<WakingSpscSender<'static, (), 1>> {
        self.sender.get()
    }
}
