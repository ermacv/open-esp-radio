#![expect(
    unsafe_code,
    reason = "a level task's place is a static that its line's entry and its owner enter at disjoint times"
)]
//! A level task's place, in its static, and the operations on it: the
//! bind, which gives the owner's handle once; a start; the entry's one operation, which makes,
//! polls and drops the future and sends the output; the end, which gives the output; and the
//! emptying, which lets go whatever is there.
//!
//! Who may call each operation is its contract:
//!
//! - [`LevelPlace::bind`] (`unsafe`): once an image, before any other use of
//!   the place. Its caller's token proves it.
//! - [`LevelOwner::empties`] and [`LevelOwner::start`] (`unsafe`): the task's line is disabled now, by
//!   its holder's store before the call, and no entry of it is in the middle: the
//!   holder runs below the entry on its hart. So no entry runs while they write.
//! - [`LevelPlace::enter`] (`unsafe`): only the line's entry, which runs only
//!   while the line is enabled, when the owner's handle does
//!   not touch the stage; its one call is proved by the vector's witness.
//! - [`LevelOwner::poll_ended`] (safe): the end's hand-over is the owner's end of
//!   a queue the entry sends on.
//! - [`level_pend_at`] (`unsafe`): `data` is a bound place's
//!   [`wake_data`](LevelPlace::wake_data), the word of a level waker.

use core::cell::{Cell, UnsafeCell};
use core::convert::Infallible;
use core::marker::PhantomData;
use core::mem::MaybeUninit;
use core::pin::Pin;
use core::task::{Context, Poll};

use super::LevelHost;
use crate::task::Wakes;
use crate::turn::{Slot, let_go, turn};
use oer_portable_memory_hand_over::{WakingSpscQueue, WakingSpscReceiver, WakingSpscSender};

/// The most of a start or of an output that crosses a level: two machine words.
const CROSSES: usize = 2 * size_of::<usize>();

/// Whether a level task ends, and with what: [`Returns`] or [`Never`]. The place of one that ends has the hand-over of its
/// output, and that of one that never does has none.
pub trait End: 'static {
    /// What the task's future returns.
    type Output: Send + 'static;
    /// The hand-over in the task's place.
    #[doc(hidden)]
    type Lane: Lane<Self::Output>;
}

/// A level task that ends with a `T`, which crosses from the entry to the owner, as a start does.
pub struct Returns<T>(PhantomData<fn() -> T>);

/// A level task that never ends.
pub enum Never {}

impl<T: Send + 'static> End for Returns<T> {
    type Output = T;
    type Lane = WakingSpscQueue<T, 1>;
}

impl End for Never {
    type Output = Infallible;
    type Lane = NoLane;
}

/// The hand-over of a level task's output. Nobody outside has a name for this trait, so its two ends are what this file
/// says: one shares nothing with the other that a preemption between them would break.
#[doc(hidden)]
pub trait Lane<T>: Sized + 'static {
    /// The entry's end.
    type Entry;
    /// The owner's.
    type Owner;
    /// Empty.
    fn new() -> Self;
    /// Both ends.
    fn split(&'static mut self) -> (Self::Entry, Self::Owner);
    /// The output goes to the owner. The lane is empty: one output a start, and a start empties it first.
    fn sends(entry: &mut Self::Entry, output: T);
    /// An output that nobody took is let go.
    fn empties(owner: &mut Self::Owner);
}

impl<T: 'static> Lane<T> for WakingSpscQueue<T, 1> {
    type Entry = WakingSpscSender<'static, T, 1>;
    type Owner = WakingSpscReceiver<'static, T, 1>;

    fn new() -> Self {
        Self::new()
    }

    fn split(&'static mut self) -> (Self::Entry, Self::Owner) {
        self.split()
    }

    fn sends(entry: &mut Self::Entry, output: T) {
        if let Some(permit) = entry.try_reserve() {
            permit.send(output);
        }
    }

    fn empties(owner: &mut Self::Owner) {
        while owner.try_receive().is_some() {}
    }
}

/// That of a task that never ends: there is none.
#[doc(hidden)]
pub struct NoLane;

impl Lane<Infallible> for NoLane {
    type Entry = ();
    type Owner = ();

    fn new() -> Self {
        Self
    }

    fn split(&'static mut self) -> ((), ()) {
        ((), ())
    }

    fn sends((): &mut (), output: Infallible) {
        match output {}
    }

    fn empties((): &mut ()) {}
}

/// The hand-over of host `H`'s end.
type LaneOf<H> = <<H as LevelHost>::End as End>::Lane;
/// What `H`'s future returns.
type OutputOf<H> = <<H as LevelHost>::End as End>::Output;
/// The entry's and the owner's end of the hand-over.
type EntryOf<H> = <LaneOf<H> as Lane<OutputOf<H>>>::Entry;
type OwnerOf<H> = <LaneOf<H> as Lane<OutputOf<H>>>::Owner;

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
    /// Written by the bind.
    end: UnsafeCell<MaybeUninit<LaneOf<H>>>,
}

/// What the bind writes, once. The pend is the first: its address is a level waker's word.
#[repr(C)]
struct BoundLine<H: LevelHost> {
    pend: PendOf<H>,
    /// The entry's end of the end's hand-over.
    sender: EntryOf<H>,
}

/// The pend of host `H`'s line.
type PendOf<H> = <<H as LevelHost>::Binding as Wakes>::LevelPend;

// SAFETY: the parts are entered only through the operations of this module,
// each under its contract (module docs): the stage and the future by the
// entry while the line is enabled and by the owner's handle while it is
// disabled, never both; the bound line written by the bind once, before any
// other use: its pend is only read after that, from any context (`P: Sync`), its
// sender is the entry's alone; the end
// written and split once by the bind, its receiver the owner's.
// The start and the output cross between the entry and the owner (`Send`, by
// `LevelHost`), the pend is shared (`Sync`, by `TaskLinePend`). The future is
// made and polled by the entry alone, and dropped by it or, unfinished, by the owner's handle on the
// entry's hart in the context that the entry interrupts (`LevelLine` leaves neither): one thread of
// execution has it all its life.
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
    end: OwnerOf<H>,
}

impl<H: LevelHost> LevelPlace<H> {
    /// The empty place.
    pub const fn new() -> Self {
        const {
            if align_of::<BoundLine<H>>() < 2 {
                panic!("a bound line is aligned to two: a level waker's word is even")
            }
            if size_of::<H::Start>() > CROSSES || size_of::<OutputOf<H>>() > CROSSES {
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
            end: UnsafeCell::new(MaybeUninit::uninit()),
        }
    }

    /// Bind the place: the end's hand-over split, its sender and the line's pend into their
    /// slot; the owner's handle.
    ///
    /// # Safety
    ///
    /// Called once an image, before any other operation on the place.
    pub(super) unsafe fn bind(&'static self, pend: PendOf<H>) -> LevelOwner<H> {
        // SAFETY: the caller's contract: no other access to the place exists
        // or has existed, so this is the only reference to the bound line's slot.
        let bound = unsafe { &mut *self.bound.get() };
        // SAFETY: the same, for the end's channel.
        let channel = unsafe { &mut *self.end.get() };
        let (sender, end) = channel.write(<LaneOf<H>>::new()).split();
        bound.write(BoundLine { pend, sender });
        LevelOwner { place: self, end }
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
        poll: impl FnOnce(Pin<&mut H::Future>) -> Poll<OutputOf<H>>,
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
                // The end's sender is the entry's alone.
                <LaneOf<H>>::sends(sender, output);
            })
        };
    }
}

impl<H: LevelHost> LevelOwner<H> {
    /// Leave the place empty: a start that no entry took, a future that did not finish, an output that nobody took are
    /// let go where they lie.
    ///
    /// # Safety
    ///
    /// The task's line is disabled now, by its holder's store before the call, and the caller runs on the task's hart in
    /// a context that the entry interrupts: no entry runs, and none is in the middle.
    pub unsafe fn empties(&mut self) {
        match self.place.stage.replace(Stage::Empty) {
            Stage::Started(start) => drop(start),
            // SAFETY: at `Running` the storage holds the future that an entry made and left waiting, and the
            // stage says `Empty` from the line above on, so nothing polls it again. No entry runs (the caller's
            // contract), so this is the only access.
            Stage::Running => unsafe { let_go(&self.place.future) },
            Stage::Empty | Stage::Ended => {}
        }
        <LaneOf<H>>::empties(&mut self.end);
    }

    /// Write `start` into the place, which is empty. The task's line is enabled by its holder after this.
    ///
    /// # Safety
    ///
    /// As [`Self::empties`], which was called before it with no entry since.
    pub unsafe fn start(&mut self, start: H::Start) {
        self.place.stage.set(Stage::Started(start));
    }
}

impl<T: Send + 'static, H: LevelHost<End = Returns<T>>> LevelOwner<H> {
    /// The output of the task whose future returned; until then `cx` hears of it. It is given once a start.
    pub fn poll_ended(&mut self, cx: &mut Context<'_>) -> Poll<T> {
        loop {
            if let Some(output) = self.end.try_receive() {
                return Poll::Ready(output);
            }
            if self.end.poll_ready(cx).is_pending() {
                return Poll::Pending;
            }
        }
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
