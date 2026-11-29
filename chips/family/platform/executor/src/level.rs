//! A level's task: one `async fn` in a static place of its own, polled by
//! its line's entry, started and retired by its owner on a level below it on
//! the same hart.
//!
//! - **The place** ([`LevelPlace`]) holds the task's stage (`Empty`,
//!   `Start`, `Running`, `Ended`, one sum), the line's two bytes for the
//!   level waker (written once by the bind) and the one-slot hand-over of
//!   the end. The future's storage is the entry's while the line is
//!   enabled, and the owner's while it is disabled. The owner is strictly
//!   below the entry on the entry's hart (the table checks both), so while
//!   the owner touches the storage no entry runs, and while the entry runs
//!   the owner does not.
//! - **The bind** ([`bind`]) takes the entry's token: the router writes the
//!   line's attributes and level, clears its pending byte and leaves it
//!   disabled; the line's bytes go to the place's wake slot, once.
//! - **A start** ([`TaskLine::start`]) writes the start into the place,
//!   enables the line and pends it: the acceptance point.
//! - **The poll** ([`enter`]) makes the future in place from the start at
//!   the first entry, polls it with the level waker, and at its end drops
//!   it, keeps its output in the place and sends the end.
//! - **The retirement** ([`Running::retire`]) takes the end's proof
//!   ([`Ended`], made only by the poll after the future returned),
//!   disables the line, clears its pending byte and takes the output out.
//!
//! The level waker's data is the address of the place's wake slot. The
//! binding's one vtable tells it from a task's word (a task's word is below
//! `0x400`) and pends the line from it: [`wake_level`].
#![allow(
    unsafe_code,
    reason = "a level task's place holds its future in static storage entered by its line's entry and its owner at disjoint times, and the one vtable's level kind dereferences the place's wake slot"
)]

use core::{
    cell::{Cell, UnsafeCell},
    future::Future,
    marker::PhantomData,
    mem::MaybeUninit,
    pin::Pin,
    task::{Context, Poll, RawWaker, Waker},
};

use oer_chips_family_platform_interrupt_table::{
    Here, Router, TaskController, TaskEntry, TaskLineBytes,
};
use oer_portable_clock::{Clock, Timer};
use oer_portable_memory::{WakingSpscQueue, WakingSpscReceiver, WakingSpscSender};
use oer_portable_riscv::OnHart;
use oer_portable_time::{Duration, Instant};

use crate::task::{PollBoundary, Wakes};

/// A level task's stage: what exists in its place now. The future of a
/// running task lies beside the stage, in the place's own storage: it is
/// written there from its start and dropped there, never moved, so that a
/// future of tens of kilobytes crosses no stack frame. `Running` is exactly
/// when that storage holds it.
enum Stage<S, O> {
    Empty,
    Start(S),
    Running,
    Ended(O),
}

/// The slot of a task line's two bytes, which the bind writes once and the
/// level waker and the line's holder read: one type for every level entry of
/// a binding, so that the one vtable's level kind is one arm.
pub struct LevelWake<W> {
    bytes: UnsafeCell<MaybeUninit<W>>,
}

// SAFETY: the slot is written once, by the bind, which consumes the entry's
// token, before the line is first enabled and before any waker of the task
// exists (a waker is made only by the level's poll, which runs only after a
// start, which takes the `TaskLine` the bind gave); it is never written
// again. Every other access reads it, from any context, and `W: Sync`.
unsafe impl<W: Sync> Sync for LevelWake<W> {}

impl<W> LevelWake<W> {
    const fn new() -> Self {
        Self {
            bytes: UnsafeCell::new(MaybeUninit::uninit()),
        }
    }

    /// The line's bytes.
    ///
    /// # Safety
    ///
    /// The bind wrote the slot.
    unsafe fn bytes(&self) -> &W {
        // SAFETY: the caller's contract; the slot is never written after it.
        unsafe { (*self.bytes.get()).assume_init_ref() }
    }
}

/// The end's one-slot hand-over: the poll sends, the owner receives.
type End = WakingSpscQueue<(), 1>;

/// A level task's static place: its stage, its line's bytes and the
/// hand-over of its end. Declared once an entry by [`level_task!`](crate::level_task).
pub struct LevelPlace<S, F, O, W> {
    stage: UnsafeCell<Stage<S, O>>,
    future: UnsafeCell<MaybeUninit<F>>,
    wake: LevelWake<W>,
    end: UnsafeCell<End>,
    sender: UnsafeCell<MaybeUninit<WakingSpscSender<'static, (), 1>>>,
}

// SAFETY: the stage is entered by the entry while the line is enabled and by
// the owner while it is disabled, never both: the owner runs strictly below
// the entry on its hart and enables the line last in a start and disables it
// first in a retirement. `S` and `O` cross between the two (`Send`); `F` is
// made, polled and dropped by the entry alone. The end's queue is split once
// by the bind (the token) into a sender the entry alone uses and a receiver
// the owner alone holds; the wake slot is [`LevelWake`]'s.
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
            stage: UnsafeCell::new(Stage::Empty),
            future: UnsafeCell::new(MaybeUninit::uninit()),
            wake: LevelWake::new(),
            end: UnsafeCell::new(WakingSpscQueue::new()),
            sender: UnsafeCell::new(MaybeUninit::uninit()),
        }
    }
}

/// The place of level task `H`.
pub type PlaceOf<H> = LevelPlace<
    <H as LevelHost>::Start,
    <H as LevelHost>::Future,
    <H as LevelHost>::Output,
    <<H as LevelHost>::Binding as Wakes>::LevelBytes,
>;

/// A level task's host, declared by [`level_task!`](crate::level_task): its
/// entry, its binding, its start, future and output, and its place.
pub trait LevelHost: Sized + 'static {
    /// The task's entry.
    type Entry: TaskEntry;
    /// The chip binding whose one vtable the task's waker is.
    type Binding: Wakes;
    /// What a start hands the task: it crosses from the owner to the entry.
    type Start: Send + 'static;
    /// The task's future.
    type Future: Future<Output = Self::Output> + 'static;
    /// What the task returns: it crosses from the entry to the owner.
    type Output: Send + 'static;
    /// The task's place.
    fn place() -> &'static PlaceOf<Self>;
    /// The task's future from its start.
    fn make(start: Self::Start) -> Self::Future;
}

/// The line of level task `H`, bound and disabled, with the receiver of its
/// end: what the bind gives and a retirement gives back.
#[must_use = "the task's line is started and retired only through its line"]
pub struct TaskLine<H: LevelHost> {
    end: WakingSpscReceiver<'static, (), 1>,
    _host: PhantomData<fn() -> H>,
}

/// Level task `H` started: its line enabled until the retirement.
#[must_use = "a running task is retired only through this value"]
pub struct Running<H: LevelHost> {
    end: WakingSpscReceiver<'static, (), 1>,
    _host: PhantomData<fn() -> H>,
}

/// The proof that level task `H`'s future returned and its output lies in
/// its place: made only by the level's poll, after the future's end.
/// Zero-sized; neither `Copy` nor `Clone`.
#[must_use = "the task is retired only with the proof of its end"]
pub struct Ended<H> {
    _host: PhantomData<fn() -> H>,
}

/// Bind level task `H`'s line: the router binds it disabled and gives its
/// bytes, which go to the place's wake slot, once (the token); the end's
/// hand-over is split once. With the line, the proof of the bind, from
/// which the task's pends are made.
pub fn bind<H, C, const HART: u8, T>(
    router: &mut Router<C, HART, T>,
    token: H::Entry,
) -> (
    TaskLine<H>,
    oer_chips_family_platform_interrupt_table::TaskBound<H::Entry>,
)
where
    H: LevelHost,
    H::Entry: oer_chips_family_platform_interrupt_table::Entry<Table = T>,
    C: TaskController<HART, TaskBytes = <H::Binding as Wakes>::LevelBytes>,
    T: oer_chips_family_platform_interrupt_table::Table,
{
    let (bound, bytes) = router.bind_task_line(token);
    let place = H::place();
    // SAFETY: the bind consumed the entry's token, so this runs once an
    // image; the line is disabled and no waker of the task exists, so no
    // other access to the wake slot, the end or the sender runs now.
    let end = unsafe {
        (*place.wake.bytes.get()).write(bytes);
        let (sender, receiver) = (*place.end.get()).split();
        (*place.sender.get()).write(sender);
        receiver
    };
    (
        TaskLine {
            end,
            _host: PhantomData,
        },
        bound,
    )
}

impl<H: LevelHost> TaskLine<H> {
    /// Start the task with `start`: the start into its place, its line
    /// enabled and pended, the acceptance point. Refuses nothing.
    pub fn start(self, start: H::Start, hart: &OnHart<0>) -> Running<H>
    where
        <H::Binding as Wakes>::LevelBytes: TaskLineBytes<0>,
    {
        let place = H::place();
        // SAFETY: the line is disabled (the bind left it so, a retirement
        // leaves it so), so no entry runs or will run until the enable below;
        // the owner is the stage's one context now.
        unsafe { *place.stage.get() = Stage::Start(start) };
        // SAFETY: the bind wrote the slot (`TaskLine` exists only after it).
        let bytes = unsafe { place.wake.bytes() };
        bytes.enable(hart);
        bytes.pend(hart);
        Running {
            end: self.end,
            _host: PhantomData,
        }
    }
}

impl<H: LevelHost> Running<H> {
    /// The end of the task: once its future returned, the proof of it.
    pub async fn ended(&mut self) -> Ended<H> {
        loop {
            if self.end.try_receive().is_some() {
                return Ended { _host: PhantomData };
            }
            self.end.ready().await;
        }
    }

    /// Retire the ended task: its line disabled and its pending byte
    /// cleared, then its output taken out of the place.
    pub fn retire(self, _ended: Ended<H>, hart: &OnHart<0>) -> (TaskLine<H>, H::Output)
    where
        <H::Binding as Wakes>::LevelBytes: TaskLineBytes<0>,
    {
        let place = H::place();
        // SAFETY: the bind wrote the slot.
        let bytes = unsafe { place.wake.bytes() };
        bytes.disable(hart);
        bytes.clear(hart);
        // SAFETY: the line is disabled from the store above and the owner
        // runs below the entry on its hart, so no entry runs; `Ended` proves
        // the poll left the stage `Ended`.
        let stage = unsafe { core::mem::replace(&mut *place.stage.get(), Stage::Empty) };
        let output = match stage {
            Stage::Ended(output) => output,
            // Only the poll makes `Ended`, after it wrote this stage.
            Stage::Empty | Stage::Start(_) | Stage::Running => {
                // SAFETY: unreachable by `Ended`'s one constructor; written
                // as the language's limit of a proof by value.
                unsafe { core::hint::unreachable_unchecked() }
            }
        };
        (
            TaskLine {
                end: self.end,
                _host: PhantomData,
            },
            output,
        )
    }
}

/// One entry of level task `H`'s line: its poll. At the first entry after a
/// start the future is made in place; at its end it is dropped, its output
/// kept in the place and the end sent. An entry that finds the place empty
/// or ended (a stale wake, a late alarm) does nothing.
pub fn enter<H: LevelHost>(_here: Here<'_, H::Entry>) {
    let place = H::place();
    // SAFETY: the entry runs only while the line is enabled, when the owner
    // does not touch the stage (module docs); the witness proves this is the
    // entry's call.
    let stage = unsafe { &mut *place.stage.get() };
    if let Stage::Start(_) = stage {
        start_in_place::<H>(place);
    }
    if !matches!(stage, Stage::Running) {
        return;
    }
    let waker = level_waker::<H::Binding>(&place.wake);
    let mut context = Context::from_waker(&waker);
    // SAFETY: the stage is `Running`, so the storage holds the future, which
    // lies in the static place and is never moved: it is made there and
    // dropped there.
    let future = unsafe { Pin::new_unchecked((*place.future.get()).assume_init_mut()) };
    if let Poll::Ready(output) = poll_level(PollBoundary, future, &mut context) {
        drop_in_place::<H>(place);
        *stage = Stage::Ended(output);
        // SAFETY: the bind wrote the sender, which only the entry uses.
        let sender = unsafe { (*place.sender.get()).assume_init_mut() };
        // One end a start, and a retirement receives it before the next
        // start: a slot found taken already says that the task ended.
        if let Some(permit) = sender.try_reserve() {
            permit.send(());
        }
    }
}

/// The task's future made in its place from its start: the stage `Running`.
/// Never inlined, so that the future's making, which may assemble it in this
/// frame before it is written, is the task's code, as `poll_task`'s is.
#[inline(never)]
fn start_in_place<H: LevelHost>(place: &'static PlaceOf<H>) {
    // SAFETY: the entry's call (`enter`), the stage the entry's.
    let stage = unsafe { &mut *place.stage.get() };
    if let Stage::Start(start) = core::mem::replace(stage, Stage::Running) {
        // SAFETY: the storage holds no future: the stage was `Start`.
        unsafe { (*place.future.get()).as_mut_ptr().write(H::make(start)) };
    }
}

/// The task's future dropped in its place, after its end. Never inlined: a
/// large future's state-dependent drop stays out of the entry's frame.
#[inline(never)]
fn drop_in_place<H: LevelHost>(place: &'static PlaceOf<H>) {
    // SAFETY: the entry's call after the future returned; the stage is still
    // `Running`, so the storage holds it, and it is not touched again.
    unsafe { (*place.future.get()).assume_init_drop() };
}

/// The boundary between a level's entry and its task: one poll of the
/// task's future. Never inlined, so each entry's poll is one direct call,
/// which its [`PollBoundary`] parameter marks for the image checks.
#[inline(never)]
fn poll_level<F: Future>(
    _: PollBoundary,
    future: Pin<&mut F>,
    cx: &mut Context<'_>,
) -> Poll<F::Output> {
    future.poll(cx)
}

/// The level waker of the task whose wake slot is `wake`: its data the
/// slot's address, its vtable the binding's one.
fn level_waker<W: Wakes>(wake: &'static LevelWake<W::LevelBytes>) -> Waker {
    let data = core::ptr::from_ref(wake).cast::<()>();
    // SAFETY: the binding's one vtable keeps the `RawWaker` contract for
    // this data: clone copies the address, drop does nothing, and wake
    // reads the `'static` slot ([`wake_level`]).
    unsafe { Waker::from_raw(RawWaker::new(data, W::vtable())) }
}

/// The level kind of the one vtable's wake: pend the line whose wake slot
/// `data` is, on its hart. A wake on another hart takes the crossed-wake
/// fault (step 17's inbox removes it).
pub(crate) fn wake_level<W: Wakes>(data: *const ()) {
    // SAFETY: `data` is the address of a `'static` wake slot: only
    // `level_waker` makes a waker of this kind. The slot is written by the
    // bind once, before the line is first enabled; a waker of this kind is
    // made only by the level's poll, which runs only after a start, which
    // takes the `TaskLine` the bind gave; nothing writes the slot again
    // (`retire` gives back the `TaskLine`, not the token). So the slot is
    // written and no write runs beside this read.
    let bytes = unsafe { (*data.cast::<LevelWake<W::LevelBytes>>()).bytes() };
    match W::level_hart() {
        Ok(hart) => bytes.pend(&hart),
        Err(current) => W::refuse_crossed_level_wake(current),
    }
}

/// Pend level task `H`'s line from the handler of entry `R`, strictly above
/// it on its hart (checked at build): the raise its witness proves. A timer
/// of the task is such a handler: its alarm is armed only by the task's
/// driver, which runs only after a start, so the line's bytes are written.
pub fn pend_from_handler<H: LevelHost, R: oer_chips_family_platform_interrupt_table::Entry>(
    here: &Here<'_, R>,
) {
    const {
        if R::HART != 0 || <H::Entry as oer_chips_family_platform_interrupt_table::Entry>::HART != 0
        {
            panic!("a level task and its raising handler share hart 0")
        }
        if R::LEVEL <= <H::Entry as oer_chips_family_platform_interrupt_table::Entry>::LEVEL {
            panic!("a pending handler sits above its level task")
        }
    };
    let hart = here.on_hart::<0>();
    // SAFETY: as `wake_level`'s: the handler pends only after the task's
    // driver armed its alarm, which runs only after a start, which takes the
    // `TaskLine` the bind gave; the slot is never written again.
    let bytes = unsafe { H::place().wake.bytes() };
    bytes.pend(&hart);
}

/// The notify of a hand-over's end that level task `T` waits on: a pend of
/// its line through its [`Pend`](oer_chips_family_platform_interrupt_table::Pend),
/// whose type names the raisers; it stores no waker, so a task's
/// registration does nothing. A notify on another hart than 0 takes the
/// crossed-wake fault.
pub struct LevelNotify<B, T, R, X, L> {
    pend: oer_chips_family_platform_interrupt_table::Pend<T, R, X, L, 0>,
    _binding: PhantomData<fn() -> B>,
}

impl<B, T, R, X, L> LevelNotify<B, T, R, X, L> {
    /// The notify through `pend`.
    pub const fn new(pend: oer_chips_family_platform_interrupt_table::Pend<T, R, X, L, 0>) -> Self {
        Self {
            pend,
            _binding: PhantomData,
        }
    }
}

impl<B, T, R, X, L> oer_portable_memory::QueueNotify for LevelNotify<B, T, R, X, L>
where
    B: Wakes,
    T: oer_chips_family_platform_interrupt_table::Entry,
    R: oer_chips_family_platform_interrupt_table::Entry,
    X: oer_chips_family_platform_interrupt_table::Entry,
    L: oer_chips_family_platform_interrupt_table::PendLine<0>,
    oer_chips_family_platform_interrupt_table::Pend<T, R, X, L, 0>: Sync,
{
    fn register(&self, _cx: &mut Context<'_>) {}
    fn notify(&self) {
        match B::level_hart() {
            Ok(hart) => self.pend.from_task(&hart),
            Err(current) => B::refuse_crossed_level_wake(current),
        }
    }
}

/// What a level task's waits need of its timer: the alarm armed for a delay,
/// or disarmed.
pub trait LevelAlarm {
    /// Arm the alarm for `delay` from now, the longest it holds at most.
    fn arm_after(&mut self, delay: Duration);
    /// Disarm the alarm.
    fn disarm(&mut self);
}

/// A level task's one timer over `clock`: a wait writes nothing to the
/// hardware; it records the earliest deadline asked, and the task's driver
/// ([`drive`]), which holds the alarm, arms it after each poll that ends
/// pending.
///
/// A wait needs to be polled again on every entry of the task: the whole
/// future is, and a combinator that keeps wakers of its own for its branches
/// would not do it. A level's task has none.
pub struct LevelTimer<C> {
    clock: C,
    asked: Cell<Option<Instant>>,
}

impl<C> LevelTimer<C> {
    /// The timer over `clock`, nothing asked.
    pub const fn new(clock: C) -> Self {
        Self {
            clock,
            asked: Cell::new(None),
        }
    }
}

impl<C: Clock> Clock for LevelTimer<C> {
    fn now(&self) -> Instant {
        self.clock.now()
    }
}

impl<C: Clock> Timer for LevelTimer<C> {
    fn wait_until(&self, deadline: Instant) -> impl Future<Output = ()> {
        core::future::poll_fn(move |_| {
            if self.clock.now() >= deadline {
                return Poll::Ready(());
            }
            let earliest = self
                .asked
                .get()
                .map_or(deadline, |asked| asked.min(deadline));
            self.asked.set(Some(earliest));
            Poll::Pending
        })
    }
}

impl<C: Clock> oer_portable_cooperate::CooperativeTimer for LevelTimer<C> {
    /// A level's task has no peer on its level: it gives the CPU up only by
    /// waiting.
    fn should_yield(&self) -> bool {
        false
    }
}

/// Run `body` under its timer's driver: after each poll that ends pending,
/// the alarm armed for the earliest deadline asked, or disarmed when none
/// is; a deadline already due wakes the task at once. At the body's end the
/// alarm is disarmed: the timer's take-down is the task's.
pub async fn drive<C: Clock, A: LevelAlarm, F: Future>(
    timer: &LevelTimer<C>,
    alarm: &mut A,
    body: F,
) -> F::Output {
    let mut body = core::pin::pin!(body);
    core::future::poll_fn(|cx| {
        timer.asked.set(None);
        match body.as_mut().poll(cx) {
            Poll::Ready(output) => {
                alarm.disarm();
                Poll::Ready(output)
            }
            Poll::Pending => {
                match timer.asked.get() {
                    None => alarm.disarm(),
                    Some(deadline) => {
                        let delay = deadline.saturating_duration_since(timer.clock.now());
                        if delay.as_micros() == 0 {
                            cx.waker().wake_by_ref();
                        } else {
                            alarm.arm_after(delay);
                        }
                    }
                }
                Poll::Pending
            }
        }
    })
    .await
}

/// Declare a level task's host: its type, its place and how its future is
/// made from its start.
///
/// ```ignore
/// oer_chips_family_platform_executor::level_task! {
///     pub RadioLevel: RadioTask, Esp32s31 {
///         start: RadioStart, future: RadioRun, output: RadioEnd,
///     } = radio_run;
/// }
/// ```
#[macro_export]
macro_rules! level_task {
    (
        $vis:vis $host:ident: $entry:ty, $binding:ty {
            start: $start:ty, future: $future:ty, output: $output:ty $(,)?
        } = $make:path;
    ) => {
        /// A level task's host.
        $vis struct $host;

        impl $crate::level::LevelHost for $host {
            type Entry = $entry;
            type Binding = $binding;
            type Start = $start;
            type Future = $future;
            type Output = $output;
            fn place() -> &'static $crate::level::PlaceOf<Self> {
                static PLACE: $crate::level::LevelPlace<
                    $start,
                    $future,
                    $output,
                    <$binding as $crate::task::Wakes>::LevelBytes,
                > = $crate::level::LevelPlace::new();
                &PLACE
            }
            fn make(start: $start) -> $future {
                $make(start)
            }
        }

        impl $crate::__level::TaskHost<$entry> for $host {
            #[inline(always)]
            fn enter(here: $crate::__level::Here<'_, $entry>) {
                $crate::level::enter::<$host>(here);
            }
        }
    };
}

#[cfg(test)]
pub(crate) mod tests;
