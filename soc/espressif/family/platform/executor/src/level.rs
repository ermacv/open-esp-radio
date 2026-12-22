//! A level's task: one `async fn` in a static place of its own, polled by
//! its line's entry, started and retired by its owner on a level below it on
//! the same hart.
//!
//! - **The place** ([`LevelPlace`], `level/place.rs`) holds the task's
//!   stage, its future's storage, the line's pend for the level waker and
//!   the one-slot hand-over of the end, which carries the output. Its
//!   operations, each with who may call it, are its home's; this module
//!   makes one call of each.
//! - **The bind** ([`bind`]) takes the entry's token: the router binds the
//!   line disabled and gives its pend and its control, once; the pend goes
//!   to the place's slot. The owner's handle ([`LevelLine`]) holds the
//!   place's owner side, the control and a pend, and stays in its owner's
//!   place: every transition takes it by `&mut`, and the order is kept by
//!   two zero-sized proofs, [`Resting`] and [`Ended`].
//! - **A start** ([`LevelLine::start`]) takes [`Resting`], writes the start
//!   into the place, enables the line and pends it: the acceptance point.
//! - **The poll** ([`enter`]) is the place's one entry operation, under the
//!   vector's witness: the future made in place around the start's handle
//!   ([`Given`](crate::Given)) at the first entry, polled with the level waker, and at its end dropped and its
//!   output sent.
//! - **The end** ([`LevelLine::ended`]) gives the output with [`Ended`];
//!   **the retirement** ([`LevelLine::retire`]) takes it, disables the line,
//!   clears its pending byte, empties the place and gives [`Resting`].
//!
//! The level waker's data is the address of the place's pend slot: even by
//! the slot's alignment, which the place checks at build, where a task's
//! word is odd ([`wake_level`]).
//!
//! **Hart 0.** A level's task, its owner and its raisers are on hart 0, and
//! the module names it: `OnHart<0>`, the binding's `LevelPend:
//! TaskLinePend<0>`, and `Wakes::level_hart` where no proof is held (the
//! level waker's wake, `LevelNotify`). A task's raise of the task below
//! takes the proof its own level holds (`OwnLevel`, made in its future from
//! its entry's). It is a choice, not the
//! language's limit: the entry's hart is a constant of its type
//! (`Entry::HART`), and a const parameter cannot be set from an associated
//! const of a type parameter in stable Rust, but a level host could carry
//! its hart as its own const parameter, checked against the entry's in a
//! const block, as `Pend` is. A level's task on hart 1 needs that
//! parameter on the host, the hart's controller giving its task lines
//! (`TaskController<1>`), and a binding's pend of hart 1 for the waker,
//! whose `level_hart` then proves hart 1.
#![expect(
    unsafe_code,
    reason = "the level waker is made from the place's pend slot and reads it back from its word, and the place's bind, entry and return to rest are called under their contracts"
)]

use core::{
    cell::Cell,
    future::Future,
    marker::PhantomData,
    pin::Pin,
    task::{Context, Poll, RawWaker, Waker},
};

use oer_portable_ports_clock::{Clock, Timer};
use oer_soc_espressif_family_platform_interrupt_table::{
    Here, Router, TaskController, TaskEntry, TaskLineControl, TaskLinePend,
};
mod place;
use oer_portable_machine_riscv::OnHart;
use oer_portable_values_time::{Duration, Instant};
use place::{LevelEnded, LevelIdle, LevelOwner};

use crate::Given;
use crate::task::{PollBoundary, Wakes};

mod next_entry;
pub use next_entry::NextEntry;

pub use place::LevelPlace;

/// The place of level task `H`.
pub type PlaceOf<H> = LevelPlace<
    <H as LevelHost>::Start,
    <H as LevelHost>::Future<'static>,
    <H as LevelHost>::Output,
    <<H as LevelHost>::Binding as Wakes>::LevelPend,
>;
type OwnerOf<H> = LevelOwner<
    <H as LevelHost>::Start,
    <H as LevelHost>::Future<'static>,
    <H as LevelHost>::Output,
    <<H as LevelHost>::Binding as Wakes>::LevelPend,
>;

/// The proof that level task `H`'s place is at rest, its line disabled and
/// its pending byte cleared: made by the bind and by a retirement, taken by
/// a start. Zero-sized; neither `Copy` nor `Clone`.
pub type Resting<H> = LevelIdle<
    <H as LevelHost>::Start,
    <H as LevelHost>::Future<'static>,
    <H as LevelHost>::Output,
    <<H as LevelHost>::Binding as Wakes>::LevelPend,
>;

/// The proof that level task `H`'s future returned and its output was
/// taken: made only by [`LevelLine::ended`]. Zero-sized; neither `Copy` nor
/// `Clone`.
pub type Ended<H> = LevelEnded<
    <H as LevelHost>::Start,
    <H as LevelHost>::Future<'static>,
    <H as LevelHost>::Output,
    <<H as LevelHost>::Binding as Wakes>::LevelPend,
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
    /// The task's future, around the handle of its start.
    type Future<'a>: Future<Output = Self::Output>;
    /// What the task returns: it crosses from the entry to the owner.
    type Output: Send + 'static;
    /// The task's place.
    fn place() -> &'static PlaceOf<Self>;
    /// The task's future around its start's handle, and from its own level, which the entry
    /// makes from its proof of the hart when it makes the future: the future
    /// keeps it.
    fn make<'a>(start: Given<'a, Self::Start>, own: OwnLevel) -> Self::Future<'a>;
}

/// The line of level task `H`: the place's owner side, the line's control
/// `K` and its pend. Made once by the bind; it stays in its owner's place,
/// and every transition takes it by `&mut`.
pub struct LevelLine<H: LevelHost, K> {
    place: OwnerOf<H>,
    control: K,
    pend: <H::Binding as Wakes>::LevelPend,
}

/// What a bind gives: the line, the proof of its rest and the proof of the
/// bind, from which the task's pends are made.
type Bound<H, K> = (
    LevelLine<H, K>,
    Resting<H>,
    oer_soc_espressif_family_platform_interrupt_table::TaskBound<<H as LevelHost>::Entry>,
);

/// Bind level task `H`'s line: the router binds it disabled and gives its
/// pend and control, once (the token); the pend goes to the place's slot.
pub fn bind<H, C, const HART: u8, T>(
    router: &mut Router<C, HART, T>,
    token: H::Entry,
) -> Bound<H, C::TaskControl>
where
    H: LevelHost,
    H::Entry: oer_soc_espressif_family_platform_interrupt_table::Entry<Table = T>,
    C: TaskController<HART, TaskPend = <H::Binding as Wakes>::LevelPend>,
    T: oer_soc_espressif_family_platform_interrupt_table::Table,
{
    let (bound, pend, control) = router.bind_task_line(token);
    // SAFETY: the bind consumed the entry's token, so this is the place's
    // one bind; no other operation on it ran before: the entry runs only
    // with its line enabled, which only a start through the `LevelLine` this
    // gives does, and a level waker exists only from an entry.
    let (place, resting) = unsafe { H::place().bind(pend.clone()) };
    (
        LevelLine {
            place,
            control,
            pend,
        },
        resting,
        bound,
    )
}

impl<H: LevelHost, K: TaskLineControl<0>> LevelLine<H, K> {
    /// Start the task with `start`, taking the proof of its rest: the start
    /// into its place, its line enabled and pended, the acceptance point.
    /// Refuses nothing.
    pub fn start(&mut self, resting: Resting<H>, start: H::Start, hart: &OnHart<0>) {
        self.place.start(resting, start);
        self.control.enable(hart);
        self.pend.pend(hart);
    }

    /// The end of the task: once its future returned, its output with the
    /// proof of it.
    ///
    /// It belongs between a start and its retirement: at rest no future runs
    /// and nothing ends it.
    pub async fn ended(&mut self) -> (Ended<H>, H::Output) {
        self.place.ended().await
    }

    /// Pend the task's line from its owner, on its hart.
    pub fn pend(&self, hart: &OnHart<0>) {
        self.pend.pend(hart);
    }

    /// Retire the ended task, taking the proof of its end: its line disabled
    /// and its pending byte cleared, then its place empty; the proof of its
    /// rest.
    pub fn retire(&mut self, ended: Ended<H>, hart: &OnHart<0>) -> Resting<H> {
        self.control.disable(hart);
        self.control.clear(hart);
        // SAFETY: the line is disabled by the store above, made by its
        // holder on its hart, where the owner runs below the entry: no entry
        // runs now or until the next start enables it.
        unsafe { self.place.rest(ended) }
    }
}

impl<H: LevelHost, K: TaskLineControl<0>> oer_soc_espressif_family_platform_port::LevelTaskLine
    for LevelLine<H, K>
{
    type Hart = OnHart<0>;
    type Resting = Resting<H>;
    type Ended = Ended<H>;
    type Start = H::Start;
    type Output = H::Output;

    fn start(&mut self, resting: Resting<H>, start: H::Start, hart: &OnHart<0>) {
        LevelLine::start(self, resting, start, hart);
    }

    fn pend(&self, hart: &OnHart<0>) {
        LevelLine::pend(self, hart);
    }

    fn ended(&mut self) -> impl Future<Output = (Ended<H>, H::Output)> {
        LevelLine::ended(self)
    }

    fn retire(&mut self, ended: Ended<H>, hart: &OnHart<0>) -> Resting<H> {
        LevelLine::retire(self, ended, hart)
    }
}

/// A level task's own level, as its future holds it: the proof of the
/// task's hart its entry handed down when the future was made, and the
/// wait for its own next entry. Made in the future from that proof, it
/// never crosses a task.
pub struct OwnLevel {
    hart: OnHart<0>,
}

impl OwnLevel {
    /// The own level of the level task whose entry proved `hart`: made only
    /// by the entry, for [`LevelHost::make`].
    pub(crate) const fn new(hart: OnHart<0>) -> Self {
        Self { hart }
    }

    /// The task's hart.
    pub const fn hart(&self) -> &OnHart<0> {
        &self.hart
    }
}

impl oer_soc_espressif_family_platform_port::LevelWait for OwnLevel {
    fn next_entry(&self) -> impl Future<Output = ()> {
        next_entry::next_entry()
    }
}

/// One entry of level task `H`'s line: the place's entry operation with
/// the level waker, under the poll boundary. An entry that finds the place
/// empty or ended (a stale wake, a late alarm) does nothing.
pub fn enter<H: LevelHost>(here: Here<'_, H::Entry>) {
    // The entry's own hart, checked at build against its table row.
    level_entry::<H>(PollBoundary, here.on_hart::<0>());
}

/// The boundary between a level's entry and its task: the place's entry
/// operation whole, the future's making, its poll and its drop in place
/// with it. Never inlined, so each entry is one direct call, which its
/// [`PollBoundary`] parameter marks for the image checks: the task's code
/// lies beyond it.
#[inline(never)]
fn level_entry<H: LevelHost>(_: PollBoundary, hart: OnHart<0>) {
    let place = H::place();
    let waker = level_waker::<H::Binding>(place.wake_data());
    let mut context = Context::from_waker(&waker);
    // SAFETY: the line's entry's call: `enter` takes the `Here` that only
    // the vector of `H::Entry`'s line makes, which runs only after the bind
    // (the line is disabled until a start).
    unsafe {
        place.enter(
            |start| H::make(start, OwnLevel::new(hart)),
            |future| future.poll(&mut context),
        );
    }
}

/// The level waker of the task whose pend slot's address is `data`, its
/// vtable the binding's one.
fn level_waker<W: Wakes>(data: *const ()) -> Waker {
    // SAFETY: the binding's one vtable keeps the `RawWaker` contract for
    // this data: clone copies the address, drop does nothing, and wake reads
    // the `'static` slot ([`wake_level`]).
    unsafe { Waker::from_raw(RawWaker::new(data, W::vtable())) }
}

/// The level kind of the one vtable's wake: pend the line whose pend slot
/// `data` is, on its hart. A wake on another hart takes the crossed-wake
/// fault, as an executor's waker does.
///
/// It reads the hart at run time (`Wakes::level_hart`) because a waker
/// carries only its word: a `Waker` is `Send`, so it holds no proof. It
/// lives with the futures inside a level task that await through a waker.
pub(crate) fn wake_level<W: Wakes>(data: *const ()) {
    // SAFETY: `data` is even, so it is no task's word: only `level_waker`
    // makes a waker of this kind, from `LevelPlace::wake_data` of a bound
    // place whose pend is binding `W`'s (the place's entry makes the waker
    // only after its bind, from `LevelHost::Binding = W`).
    let pend = unsafe { place::level_pend_at::<W::LevelPend>(data) };
    match W::level_hart() {
        Ok(hart) => pend.pend(&hart),
        Err(current) => W::refuse_crossed_level_wake(current),
    }
}

/// The notify of a hand-over's end that level task `T` waits on: a pend of
/// its line through its [`Pend`](oer_soc_espressif_family_platform_interrupt_table::Pend),
/// whose type names the raisers; it stores no waker, so a task's
/// registration does nothing. A notify on another hart than 0 takes the
/// crossed-wake fault.
///
/// It reads the hart at run time (`Wakes::level_hart`) because it is a
/// queue end's notify (`QueueNotify::notify(&self)`), made before the level
/// task and carried to it in its start, so it holds no proof. It lives with
/// the owner's hand-over to the radio level's task in the pair
/// (`oer_portable_memory_hand_over::exchange::Exchange`, the probes' `RadioNotify`).
pub struct LevelNotify<B, T, R, X, L> {
    pend: oer_soc_espressif_family_platform_interrupt_table::Pend<T, R, X, L, 0>,
    _binding: PhantomData<fn() -> B>,
}

impl<B, T, R, X, L> LevelNotify<B, T, R, X, L> {
    /// The notify through `pend`.
    pub const fn new(
        pend: oer_soc_espressif_family_platform_interrupt_table::Pend<T, R, X, L, 0>,
    ) -> Self {
        Self {
            pend,
            _binding: PhantomData,
        }
    }
}

impl<B, T, R, X, L> oer_portable_memory_hand_over::QueueNotify for LevelNotify<B, T, R, X, L>
where
    B: Wakes,
    T: oer_soc_espressif_family_platform_interrupt_table::Entry,
    R: oer_soc_espressif_family_platform_interrupt_table::Entry,
    X: oer_soc_espressif_family_platform_interrupt_table::Entry,
    L: oer_soc_espressif_family_platform_interrupt_table::PendLine<0>,
    oer_soc_espressif_family_platform_interrupt_table::Pend<T, R, X, L, 0>: Sync,
{
    fn register(&self, _cx: &mut Context<'_>) {}
    fn notify(&self) {
        match B::level_hart() {
            Ok(hart) => self.pend.from_task(&hart),
            Err(current) => B::refuse_crossed_level_wake(current),
        }
    }
}

/// A level task's raise of the level task below it on its hart: a pend of
/// the lower task's line through its
/// [`Pend`](oer_soc_espressif_family_platform_interrupt_table::Pend), whose raiser
/// above (`R`) is the raising level task, checked at build. A raise on
/// another hart than 0 takes the crossed-wake fault.
pub struct LevelRaise<B, T, R, X, L> {
    own: OwnLevel,
    pend: oer_soc_espressif_family_platform_interrupt_table::Pend<T, R, X, L, 0>,
    _binding: PhantomData<fn() -> B>,
}

impl<B, T, R, X, L> LevelRaise<B, T, R, X, L>
where
    B: Wakes,
    T: oer_soc_espressif_family_platform_interrupt_table::Entry,
    R: oer_soc_espressif_family_platform_interrupt_table::Entry,
    X: oer_soc_espressif_family_platform_interrupt_table::Entry,
    L: oer_soc_espressif_family_platform_interrupt_table::PendLine<0>,
{
    /// The raise through `pend`, built with the raising task's own level.
    pub const fn new(
        own: OwnLevel,
        pend: oer_soc_espressif_family_platform_interrupt_table::Pend<T, R, X, L, 0>,
    ) -> Self {
        Self {
            own,
            pend,
            _binding: PhantomData,
        }
    }

    /// Pend the lower task's line, from the raising level task's task, on
    /// the hart its own level proves.
    pub fn raise(&self) {
        self.pend.from_level(self.own.hart());
    }

    /// The pend the raise was built with: what a start carries across.
    pub fn into_pend(
        self,
    ) -> oer_soc_espressif_family_platform_interrupt_table::Pend<T, R, X, L, 0> {
        self.pend
    }
}

/// A raise given back as the pend it was built with, at the end of the
/// task that held it: what its start carries across again.
impl<B, T, R, X, L> From<LevelRaise<B, T, R, X, L>>
    for oer_soc_espressif_family_platform_interrupt_table::Pend<T, R, X, L, 0>
where
    B: Wakes,
    T: oer_soc_espressif_family_platform_interrupt_table::Entry,
    R: oer_soc_espressif_family_platform_interrupt_table::Entry,
    X: oer_soc_espressif_family_platform_interrupt_table::Entry,
    L: oer_soc_espressif_family_platform_interrupt_table::PendLine<0>,
{
    fn from(raise: LevelRaise<B, T, R, X, L>) -> Self {
        raise.into_pend()
    }
}

/// The raising task's wait for its own next entry: its own level's.
impl<B, T, R, X, L> oer_soc_espressif_family_platform_port::LevelWait
    for LevelRaise<B, T, R, X, L>
{
    fn next_entry(&self) -> impl Future<Output = ()> {
        oer_soc_espressif_family_platform_port::LevelWait::next_entry(&self.own)
    }
}

impl<B, T, R, X, L> oer_soc_espressif_family_platform_port::LevelRun for LevelRaise<B, T, R, X, L>
where
    B: Wakes,
    T: oer_soc_espressif_family_platform_interrupt_table::Entry,
    R: oer_soc_espressif_family_platform_interrupt_table::Entry,
    X: oer_soc_espressif_family_platform_interrupt_table::Entry,
    L: oer_soc_espressif_family_platform_interrupt_table::PendLine<0>,
{
    fn raise(&self) {
        LevelRaise::raise(self);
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

/// Run `body`, pinned where its caller made it, under its timer's driver:
/// after each poll that ends pending, the alarm armed for the earliest
/// deadline asked, or disarmed when none is; a deadline already due wakes the
/// task at once. At the body's end the alarm is disarmed: the timer's
/// take-down is the task's.
pub async fn drive<C: Clock, A: LevelAlarm, F: Future>(
    timer: &LevelTimer<C>,
    alarm: &mut A,
    mut body: Pin<&mut F>,
) -> F::Output {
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
/// oer_soc_espressif_family_platform_executor::level_task! {
///     pub RadioLevel: RadioTask, Esp32s31 {
///         start: RadioStart, future<'a>: RadioRun<'a>, output: RadioEnd,
///     } = radio_run;
/// }
/// ```
#[macro_export]
macro_rules! level_task {
    (
        $vis:vis $host:ident: $entry:ty, $binding:ty {
            start: $start:ty, future<$life:lifetime>: $future:ty, output: $output:ty $(,)?
        } = $make:path;
    ) => {
        /// A level task's host.
        $vis struct $host;

        impl $crate::level::LevelHost for $host {
            type Entry = $entry;
            type Binding = $binding;
            type Start = $start;
            type Future<$life> = $future;
            type Output = $output;
            fn place() -> &'static $crate::level::PlaceOf<Self> {
                static PLACE: $crate::level::LevelPlace<
                    $start,
                    <$host as $crate::level::LevelHost>::Future<'static>,
                    $output,
                    <$binding as $crate::task::Wakes>::LevelPend,
                > = $crate::level::LevelPlace::new();
                &PLACE
            }
            fn make<$life>(
                start: $crate::Given<$life, $start>,
                own: $crate::level::OwnLevel,
            ) -> $future {
                $make(start, own)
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
