//! An executor's tasks: its roots, each a future pinned in the frame of the function that
//! runs the executor, polled by index.
//!
//! - The executor keeps one bit a task in its [`Ready`] mask. A poll round
//!   takes the mask once and polls each ready task once, by a direct call
//!   through [`Roots`]; a task woken during the round waits for the
//!   next round, which its executor is pended for.
//! - Every waker is one vtable's, the binding's ([`Wakes`]): its data is
//!   the executor and the task's index, never a pointer, and waking it sets
//!   the task's bit and pends its executor.
//!
//! Each root's poll boundary, its instance of the never-inlined [`poll_root`],
//! takes a zero-sized [`PollBoundary`] parameter: the image checks find
//! every boundary by that parameter's type in the image's DWARF, every task
//! poll as a direct call of one, and fail on an inlined boundary or an image
//! whose executor polls without one.
#![expect(unsafe_code, reason = "the executor's one waker vtable")]

use crate::SoftwareInterrupt;
use core::{
    future::Future,
    marker::PhantomData,
    pin::Pin,
    sync::atomic::{AtomicU8, AtomicU32, Ordering},
    task::{Context, RawWaker, RawWakerVTable, Waker},
};
use oer_portable_machine_riscv::OtherHart;
use oer_portable_values_bounded::{Index, Length};

/// The most tasks one executor has. An executor's [`Waits`](crate::Waits)
/// keep one deadline per possible task.
pub const MAX_TASKS: usize = 8;

/// A task's place among its executor's: its root's.
pub type TaskIndex = Index<MAX_TASKS>;

/// The executors: one a hart, on that hart's software interrupt.
pub(crate) const EXECUTORS: usize = 2;

/// How the wakers of a chip binding reach its executors: the binding's one
/// waker vtable, which its declaration makes from [`WakerVtable`], and the
/// pend of an executor for a task its ready mask holds. Every executor
/// binding has it.
pub trait Wakes: Sized + 'static {
    /// The pend of a level task's line on hart 0, as the binding's chip
    /// gives it: what a level waker pends.
    type LevelPend: oer_soc_espressif_family_interrupt_table::TaskLinePend<0>;
    /// The binding's one waker vtable, of a type no other binding has.
    fn vtable() -> &'static WakerVtable<Self>;
    /// The proof that the running hart is hart 0, or the running hart.
    fn level_hart() -> Result<oer_portable_machine_riscv::OnHart<0>, OtherHart>;
    /// A level waker woken on hart `current`, not its task's: the
    /// crossed-wake fault. A line's pending byte is its own hart's alone.
    fn refuse_crossed_level_wake(current: OtherHart);
    /// Pend executor `executor` for a ready task, from any hart.
    fn pend_task(executor: SoftwareInterrupt);
}

/// The mark of a task's poll boundary: the zero-sized first parameter of
/// [`poll_root`], whose every instance is the executor's one poll of one
/// root's future type.
///
/// The image checks read the boundaries from the image's DWARF by this
/// type's path, `oer_soc_espressif_family_platform_executor::task::PollBoundary`, not from a
/// function name or a kept record: every direct call of a boundary is a
/// task poll and the boundary is the task's root; a boundary without a
/// direct call, an inlined copy of one, or an image with the executor's
/// waker and no boundary fails the analysis. It costs no argument register
/// and no instruction.
#[derive(Clone, Copy)]
pub(crate) struct PollBoundary;

/// The bits of a task's index in its waker's word.
const TASK_BITS: u32 = u8::BITS;
/// The tag bit of a task's waker word.
const TASK_TAG: usize = 1;

/// One task of one executor: its software interrupt and its index.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TaskId {
    executor: SoftwareInterrupt,
    index: TaskIndex,
}

impl TaskId {
    pub(crate) const fn executor(self) -> SoftwareInterrupt {
        self.executor
    }

    pub(crate) const fn index(self) -> TaskIndex {
        self.index
    }

    /// The waker data of the task: never a pointer. The word is odd, its
    /// tag bit set: a level waker's word is a slot's address, even by the
    /// slot's alignment (checked where the place is made), so the one vtable
    /// tells the two kinds by the tag. The executor's index and the task's
    /// fit above the tag in every word the target has (checked here).
    const fn data(self) -> *const () {
        const {
            if (SoftwareInterrupt::One as usize) > (usize::MAX >> (TASK_BITS + 1)) {
                panic!("a task's word holds its executor and its index above the tag")
            }
        };
        ((((self.executor as usize) << TASK_BITS) | self.index.get()) << 1 | TASK_TAG) as *const ()
    }

    /// The task a waker's data names, as [`Self::data`] wrote it: a word
    /// whose tag bit is set. A word without it is a level waker's.
    fn from_data(data: *const ()) -> Option<Self> {
        let data = data as usize;
        if data & TASK_TAG == 0 {
            return None;
        }
        let word = data >> 1;
        let [index, ..] = word.to_le_bytes();
        Some(Self {
            executor: SoftwareInterrupt::from_index(u8::try_from(word >> TASK_BITS).ok()?)?,
            index: TaskIndex::try_from_byte(index)?,
        })
    }

    /// The task `waker` wakes, when it is one of binding `W`'s wakers.
    pub(crate) fn of<W: Wakes>(waker: &Waker) -> Option<Self> {
        core::ptr::eq(waker.vtable(), W::vtable().functions())
            .then(|| Self::from_data(waker.data()))
            .flatten()
    }

    /// The task's waker.
    pub(crate) fn waker<W: Wakes>(self) -> Waker {
        // SAFETY: the vtable is binding `W`'s own by its type, and its
        // functions keep the `RawWaker` contract: the data is a plain value,
        // so cloning copies it and dropping does nothing, and waking only
        // sets an atomic bit and pends the executor, from any context.
        unsafe { Waker::new(self.data(), W::vtable().functions()) }
    }
}

/// The waker vtable of binding `W`, which its declaration holds as its one
/// `static`: the image checks find exactly one waker vtable. It has `W`'s
/// functions and no others, whoever makes it, so a waker over it reads its
/// word as `W` wrote it.
#[repr(transparent)]
pub struct WakerVtable<W> {
    functions: RawWakerVTable,
    _binding: PhantomData<fn() -> W>,
}

impl<W: Wakes> Default for WakerVtable<W> {
    fn default() -> Self {
        Self::new()
    }
}

impl<W: Wakes> WakerVtable<W> {
    /// The vtable of `W`'s functions.
    pub const fn new() -> Self {
        Self {
            functions: RawWakerVTable::new(clone::<W>, wake_data::<W>, wake_data::<W>, drop_data),
            _binding: PhantomData,
        }
    }

    /// The functions, as a waker holds them.
    pub(crate) const fn functions(&'static self) -> &'static RawWakerVTable {
        &self.functions
    }
}

fn clone<W: Wakes>(data: *const ()) -> RawWaker {
    RawWaker::new(data, W::vtable().functions())
}

fn wake_data<W: Wakes>(data: *const ()) {
    match TaskId::from_data(data) {
        Some(task) => wake::<W>(task),
        None => crate::level::wake_level::<W>(data),
    }
}

fn drop_data(_: *const ()) {}

/// Mark `task` ready and pend its executor, from whatever hart: the mark is an
/// atomic one, and the pend raises the executor's own software interrupt.
pub(crate) fn wake<W: Wakes>(task: TaskId) {
    ready(task.executor).mark(task.index);
    W::pend_task(task.executor);
}

/// One executor's ready tasks, one bit each.
pub(crate) struct Ready(AtomicU32);

impl Ready {
    pub(crate) const fn new() -> Self {
        Self(AtomicU32::new(0))
    }

    /// Mark the task at `index` ready.
    pub(crate) fn mark(&self, index: TaskIndex) {
        // ORDERING: Release: what the waker wrote before the mark is seen by
        // the round whose `AcqRel` take clears it.
        self.0.fetch_or(bit(index), Ordering::Release);
    }

    /// No task is ready: as before the executor's first run.
    pub(crate) fn clear(&self) {
        // ORDERING: Relaxed: nothing runs by the marks here. A mark of a waker that
        // outlived its task may come after it: it polls a task of the next run once more,
        // or names none of that run's and is not asked for ([`Self::any`]).
        self.0.store(0, Ordering::Relaxed);
    }

    /// Whether one of the first `tasks` is ready, the executor's of this run. A mark past
    /// them is of a waker that outlived a task of an earlier run: no round takes it, and an
    /// executor that asked for it would never sleep.
    pub(crate) fn any(&self, tasks: Length<MAX_TASKS>) -> bool {
        // As many ones as tasks; [`MAX_TASKS`] is below the word's bits.
        let named = 1_u32.wrapping_shl(tasks.to_u32()).wrapping_sub(1);
        // ORDERING: Acquire: pairs with a mark's `Release`, so a wait that
        // finds a task ready does not sleep, and the round that follows takes
        // the mark with its own `AcqRel`.
        self.0.load(Ordering::Acquire) & named != 0
    }

    /// Take the mark of the task at `index`: whether it was ready.
    fn take(&self, index: TaskIndex) -> bool {
        let bit = bit(index);
        // ORDERING: AcqRel: the `Acquire` half pairs with the mark's `Release`,
        // so what the waker wrote is seen by the poll; the `Release` half
        // orders nothing a reader needs.
        self.0.fetch_and(!bit, Ordering::AcqRel) & bit != 0
    }
}

/// The bit of the task at `index`; [`MAX_TASKS`] is below the word's bits.
const fn bit(index: TaskIndex) -> u32 {
    1_u32.wrapping_shl(index.to_u32())
}

/// The task one executor polls now, or none.
pub(crate) struct Current(AtomicU8);

/// The octet of [`Current`] while no task is polled: no task's index.
const NO_TASK: u8 = u8::MAX;

impl Current {
    pub(crate) const fn new() -> Self {
        Self(AtomicU8::new(NO_TASK))
    }

    /// The task polled now, when `waker` is its waker.
    pub(crate) fn matching<W: Wakes>(
        &self,
        executor: SoftwareInterrupt,
        waker: &Waker,
    ) -> Option<TaskId> {
        // ORDERING: Relaxed: only this executor's context writes and reads the
        // word.
        let current = self.0.load(Ordering::Relaxed);
        TaskId::of::<W>(waker)
            .filter(|task| task.executor == executor && task.index.to_u8() == current)
    }
}

/// The signal side of an executor (`oer_soc_espressif_family_interrupt_table::signal`): the task
/// its `current` names, when `cx`'s waker is the waker of the task
/// executor `executor` polls now.
pub(crate) fn signal_current<W: Wakes>(
    current: &Current,
    executor: SoftwareInterrupt,
    cx: &Context<'_>,
) -> Result<TaskId, oer_soc_espressif_family_interrupt_table::signal::ForeignTask> {
    current
        .matching::<W>(executor, cx.waker())
        .ok_or(oer_soc_espressif_family_interrupt_table::signal::ForeignTask)
}

/// The signal side's `wake`, in the executor's context before its poll
/// round: mark the task ready, which the round takes; no pend is needed.
pub(crate) fn signal_wake(task: TaskId) {
    ready(task.executor).mark(task.index);
}

/// One poll round of executor `executor`: each task ready when the round
/// starts is polled once, in index order. Returns whether a task is ready again.
pub(crate) fn poll_round<W: Wakes, R: Roots>(
    executor: SoftwareInterrupt,
    ready: &Ready,
    current: &Current,
    roots: &mut R,
) -> bool {
    // ORDERING: Acquire, stronger than it needs: the round's set only selects
    // which marks to take, and each take carries its own `AcqRel`.
    let round = ready.0.load(Ordering::Acquire);
    for index in tasks::<R>() {
        if round & bit(index) == 0 || !ready.take(index) {
            continue;
        }
        // ORDERING: Relaxed: only this executor's context writes and reads the
        // word.
        current.0.store(index.to_u8(), Ordering::Relaxed);
        let waker = TaskId { executor, index }.waker::<W>();
        roots.poll(index, &mut Context::from_waker(&waker));
        // ORDERING: Relaxed: as the store above.
        current.0.store(NO_TASK, Ordering::Relaxed);
    }
    ready.any(count::<R>())
}

/// How many roots `R` has, checked at monomorphization against the most an
/// executor has.
pub(crate) const fn count<R: Roots>() -> Length<MAX_TASKS> {
    const {
        match Length::new(R::COUNT) {
            Ok(count) => count,
            Err(_) => panic!("an executor runs at most MAX_TASKS roots"),
        }
    }
}

/// The places of `R`'s roots, in their order.
pub(crate) fn tasks<R: Roots>() -> impl Iterator<Item = TaskIndex> {
    TaskIndex::every().take(count::<R>().get())
}

/// Futures an executor polls where they are: pinned in the frame
/// of the function that runs it. They are the image's
/// own futures, whose types only the image knows (its application and the
/// services sized for it).
///
/// Each root is a task of the executor, at its index:
/// its waker names it ([`TaskId`]), its signals and timers are its own, and
/// it is polled through its own boundary
/// ([`poll_root`]). A root that finished is not polled again. Roots compose
/// as pairs: `(Root<A>, Root<B>)`.
pub trait Roots {
    /// How many roots.
    const COUNT: usize;
    /// Poll root `index` once, unless it finished.
    #[doc(hidden)]
    fn poll(&mut self, index: TaskIndex, cx: &mut Context<'_>);
    /// How they stand.
    #[doc(hidden)]
    fn standing(&self) -> Standing;
}

/// How an executor's roots stand.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Standing {
    /// At least one has not finished.
    Running,
    /// Each has finished.
    Ended,
}

/// No roots.
impl Roots for () {
    const COUNT: usize = 0;
    fn poll(&mut self, _: TaskIndex, _: &mut Context<'_>) {}
    fn standing(&self) -> Standing {
        Standing::Ended
    }
}

/// One root: a pinned future, polled until it finishes.
pub struct Root<'a, F: Future<Output = ()>> {
    /// `None` once it finished.
    future: Option<Pin<&'a mut F>>,
}

impl<'a, F: Future<Output = ()>> Root<'a, F> {
    pub fn new(future: Pin<&'a mut F>) -> Self {
        Self {
            future: Some(future),
        }
    }
}

impl<F: Future<Output = ()>> Roots for Root<'_, F> {
    const COUNT: usize = 1;
    fn poll(&mut self, index: TaskIndex, cx: &mut Context<'_>) {
        if index.get() != 0 {
            return;
        }
        if let Some(future) = self.future.as_mut()
            && poll_root(PollBoundary, future.as_mut(), cx)
        {
            self.future = None;
        }
    }
    fn standing(&self) -> Standing {
        match self.future {
            Some(_) => Standing::Running,
            None => Standing::Ended,
        }
    }
}

impl<A: Roots, B: Roots> Roots for (A, B) {
    const COUNT: usize = A::COUNT + B::COUNT;
    fn poll(&mut self, index: TaskIndex, cx: &mut Context<'_>) {
        match index.get().checked_sub(A::COUNT).map(TaskIndex::new) {
            Some(Ok(index)) => self.1.poll(index, cx),
            // Below the first's count: its own.
            Some(Err(_)) | None => self.0.poll(index, cx),
        }
    }
    fn standing(&self) -> Standing {
        match (self.0.standing(), self.1.standing()) {
            (Standing::Ended, Standing::Ended) => Standing::Ended,
            _ => Standing::Running,
        }
    }
}

/// The boundary between an executor and one of its roots: one poll of the
/// root's future. Everything it reaches is the root's code. It is never
/// inlined, so each poll of a root is one direct call of its instance,
/// which its [`PollBoundary`] parameter marks for the image checks.
#[inline(never)]
fn poll_root<F: Future<Output = ()>>(
    _: PollBoundary,
    future: Pin<&mut F>,
    cx: &mut Context<'_>,
) -> bool {
    future.poll(cx).is_ready()
}

/// Executor `executor`'s ready mask, when it is one.
#[cfg(feature = "chip")]
fn ready(executor: SoftwareInterrupt) -> &'static Ready {
    crate::executor::ready(executor)
}

#[cfg(feature = "chip")]
impl<B: crate::Binding> Wakes for B {
    type LevelPend = B::LevelPend;
    #[inline(always)]
    fn vtable() -> &'static WakerVtable<Self> {
        B::waker_vtable()
    }
    fn level_hart() -> Result<oer_portable_machine_riscv::OnHart<0>, OtherHart> {
        #[cfg(target_arch = "riscv32")]
        {
            oer_portable_machine_riscv::OnHart::<0>::check()
        }
        // No chip binding runs on the host: the arm only lets host builds
        // type-check the binding, as the HAL's cycle counter does.
        #[cfg(not(target_arch = "riscv32"))]
        {
            Err(OtherHart { raw: usize::MAX })
        }
    }
    fn refuse_crossed_level_wake(current: OtherHart) {
        crate::executor::refuse_crossed_level_wake::<B>(current);
    }
    fn pend_task(executor: SoftwareInterrupt) {
        crate::executor::pend_task::<B>(executor);
    }
}

#[cfg(all(test, not(feature = "chip")))]
use tests::ready;

#[cfg(test)]
pub(crate) mod tests;
