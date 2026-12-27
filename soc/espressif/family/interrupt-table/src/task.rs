//! A level's task as an entry of the table: its part has no source and no
//! state, its vector enters its host (an executor's level, outside this
//! crate), and the router gives the line's two bytes, the line closed, to the one
//! that starts and retires the task.

use core::marker::PhantomData;

use oer_portable_machine_riscv::OnHart;

use crate::{Controller, Entry, Here, InterruptSources, SourceNumber};

/// The part of a level task's entry: no source and no state. The task's
/// state lies in its host's place.
#[derive(Clone, Copy, Debug, Default)]
pub struct TaskPart;

impl InterruptSources for TaskPart {
    const SOURCES: &'static [SourceNumber] = &[];
}

/// What a level task entry's vector enters: the task's host, which holds its
/// place and polls it.
pub trait TaskHost<E>: 'static {
    /// One entry of the line: the host's poll, with the witness of the call.
    fn enter(here: Here<'_, E>);
}

/// A level task's entry, declared `TaskPart => Host, …, Task`: its vector
/// enters `Host` ([`TaskHost`]), which the declaration names.
pub trait TaskEntry: Entry<Part = TaskPart> {}

/// The proof that the router bound `E`'s line as a task's: its attributes
/// and level written, its pending byte cleared, the line left disabled.
/// Neither `Copy` nor `Clone`; only [`Router::bind_task_line`](crate::Router::bind_task_line)
/// makes one.
#[must_use = "the task line's bytes are written only by the holder this proof is given to"]
pub struct TaskBound<E> {
    _entry: PhantomData<fn() -> E>,
}

impl<E> core::fmt::Debug for TaskBound<E> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("TaskBound")
    }
}

impl<E> TaskBound<E> {
    pub(crate) const fn new() -> Self {
        Self {
            _entry: PhantomData,
        }
    }
}

/// The pend of a task line on hart `H`, its line fixed at the bind: the
/// store of its pending byte's pended image. Shared: the line's raisers and
/// a level waker's slot hold it.
pub trait TaskLinePend<const H: u8>: Clone + Sync + 'static {
    /// Store the pending byte pended.
    fn pend(&self, hart: &OnHart<H>);
}

/// The pend of a line of hart 0 by hart 1, through its window into hart 0's interrupt controller:
/// what wakes the task of hart 0's level from the other hart. The proof is of the hart that stores,
/// and that hart 1 has code to run says that hart 0 runs: a store to a hart that is held in its reset
/// faults. So there is no such pend the other way, and none for a chip of one hart.
///
/// ```compile_fail,E0308
/// # use oer_portable_machine_riscv::OnHart;
/// # use oer_soc_espressif_family_interrupt_table::PendFromHart1;
/// fn on_hart_0(pend: &impl PendFromHart1, hart: &OnHart<0>) {
///     pend.pend_from_hart_1(hart);
/// }
/// ```
pub trait PendFromHart1 {
    /// Store the pending byte pended, behind every write to memory before it.
    fn pend_from_hart_1(&self, hart: &OnHart<1>);
}

/// The control of a task line on hart `H`, its line fixed at the bind: the
/// stores of its enable and pending bytes the line's one holder makes. The
/// router gives it once, as the bind's result; it is neither `Clone` nor
/// shared, and its stores take it by `&mut`.
///
/// # Safety
///
/// Each operation stores its line's own byte on `H`, in order. From
/// `disable` until this control's next `enable` the line's vector enters `H`
/// no more, but for an entry the controller took before the store reached it:
/// it comes at the first instruction behind the store at the latest
/// (HW_S31_CLIC_ENTRY_BEHIND_A_CLOSING_STORE_20261225). Nothing else writes the
/// line's enable byte. A level's task is moved and dropped on that promise.
///
/// ```compile_fail,E0200
/// # use oer_portable_machine_riscv::OnHart;
/// struct Deaf;
/// impl oer_soc_espressif_family_interrupt_table::TaskLineControl<0> for Deaf {
///     fn enable(&mut self, _: &OnHart<0>) {}
///     fn disable(&mut self, _: &OnHart<0>) {} // the line stays enabled
///     fn clear(&mut self, _: &OnHart<0>) {}
/// }
/// ```
#[expect(
    unsafe_code,
    reason = "a level's task rests on its line being disabled"
)]
pub unsafe trait TaskLineControl<const H: u8> {
    /// Store the enable byte enabled.
    fn enable(&mut self, hart: &OnHart<H>);
    /// Store the enable byte disabled.
    fn disable(&mut self, hart: &OnHart<H>);
    /// Store the pending byte cleared.
    fn clear(&mut self, hart: &OnHart<H>);
}

/// A controller of hart `H` that gives a task line's pend and its control.
///
/// # Safety
///
/// `task_line` gives a control of the line that [`Controller::wire_task`] wrote and left
/// closed on `H`: no other control and no [`Controller::byte`] of that line is made, for
/// the router asks once an entry, and a line has one.
#[expect(
    unsafe_code,
    reason = "a level's task rests on its line being disabled"
)]
pub unsafe trait TaskController<const H: u8>: Controller {
    /// A task line's pend.
    type TaskPend: TaskLinePend<H>;
    /// A task line's control.
    type TaskControl: TaskLineControl<H>;
    /// The pend and the control of `line`, once.
    fn task_line(&self, line: Self::Line) -> (Self::TaskPend, Self::TaskControl);
}
