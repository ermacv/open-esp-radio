//! A level's task as an entry of the table: its part has no source and no
//! state, its vector enters its host (an executor's level, outside this
//! crate), and the router binds its line disabled, giving the line's two
//! bytes to the one that starts and retires the task.

use core::marker::PhantomData;

use oer_portable_riscv::OnHart;

use crate::{Controller, Entry, Here, InterruptSources};

/// The part of a level task's entry: no source and no state. The task's
/// state lies in its host's place.
#[derive(Clone, Copy, Debug, Default)]
pub struct TaskPart;

impl InterruptSources for TaskPart {
    const SOURCES: &'static [u16] = &[];
}

/// What a level task entry's vector enters: the task's host, which holds its
/// place and polls it.
pub trait TaskHost<E>: 'static {
    /// One entry of the line: the host's poll, with the witness of the call.
    fn enter(here: Here<'_, E>);
}

/// A level task's entry, declared `TaskPart => Host, …, Task`: its token
/// names its host.
pub trait TaskEntry: Entry<Part = TaskPart> {
    /// The host its vector enters.
    type Host: TaskHost<Self>;
}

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

/// A task line's enable and pending bytes on hart `H`, its line fixed at
/// the bind, as the one holder of the line stores them: each store is the
/// byte's whole stored image, made with the proof of the hart.
pub trait TaskLineBytes<const H: u8> {
    /// Store the enable byte enabled.
    fn enable(&self, hart: &OnHart<H>);
    /// Store the enable byte disabled.
    fn disable(&self, hart: &OnHart<H>);
    /// Store the pending byte cleared.
    fn clear(&self, hart: &OnHart<H>);
    /// Store the pending byte pended.
    fn pend(&self, hart: &OnHart<H>);
}

/// A controller of hart `H` that gives a task line's two bytes to its
/// holder.
pub trait TaskController<const H: u8>: Controller {
    /// The bytes of one task line: `Sync`, so that a level waker's slot
    /// can hold them.
    type TaskBytes: TaskLineBytes<H> + Sync + 'static;
    /// Bind `line` as a level task's at `control`'s level: hardware-vectored,
    /// positive-edge, its pending byte cleared, and left disabled. Its enable
    /// is its holder's from then on.
    fn bind_task_line(&mut self, line: Self::Line, control: oer_portable_riscv::clic::Control);
    /// The bytes of `line`, for its holder.
    fn task_bytes(&self, line: Self::Line) -> Self::TaskBytes;
}
