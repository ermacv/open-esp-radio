//! A level's task as an entry of the table: its part has no source and no
//! state, its vector enters its host (an executor's level, outside this
//! crate), and the router binds its line disabled, giving the line's two
//! bytes to the one that starts and retires the task.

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
/// it comes within a few instructions of `disable`. Nothing else writes the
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

/// A controller of hart `H` that binds a task line and gives its pend and
/// its control.
///
/// # Safety
///
/// `bind_task_line` leaves the line disabled on `H`, and gives a control of
/// that line: no other control or line binding writes its bytes after it.
#[expect(
    unsafe_code,
    reason = "a level's task rests on its line being disabled"
)]
pub unsafe trait TaskController<const H: u8>: Controller {
    /// A task line's pend.
    type TaskPend: TaskLinePend<H>;
    /// A task line's control.
    type TaskControl: TaskLineControl<H>;
    /// Bind `line` as a level task's at `control`'s level: hardware-vectored,
    /// positive-edge, its pending byte cleared, and left disabled; its pend
    /// and its control, once.
    fn bind_task_line(
        &mut self,
        line: Self::Line,
        control: oer_portable_machine_riscv::clic::Control,
    ) -> (Self::TaskPend, Self::TaskControl);
}
