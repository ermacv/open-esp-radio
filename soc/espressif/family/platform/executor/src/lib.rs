#![no_std]

//! Scheduler-free executor for Espressif
//! staged-boot applications. The executor names no chip: its code is
//! generic over a chip binding `B` (`Binding`), whose platform port the chip
//! platform implements, and the chip's composition crate declares the binding's
//! statics once with `bind!`: the storage of what every context reads and the
//! one waker vtable. The reset root
//! supplies the port's owned blocks; interrupt parts are bound through the
//! image's typed interrupt router. The executor owns task execution,
//! wake-up and its tasks' deadlines.
//!
//! - An executor's tasks are its roots, futures pinned in the frame of the function that
//!   runs it, polled by a direct call a task; [`task`] describes the
//!   ready mask and the binding's one waker.
//! - `Executor<B, SWI>` runs its tasks in thread mode, woken by its software
//!   interrupt, whose row of the table is of `Wake<B, SWI, _>`. Executor `n` is hart `n`'s.
//! - A wake of a task works from any hart: it marks the task and raises its
//!   executor's software interrupt, the one way from hart to hart. So a task asks
//!   one on another hart as one on its own, through a hand-over of
//!   `oer-portable-memory-hand-over`.
//! - An executor has its own comparator of the system timer (`HartAlarm`), which nobody
//!   else writes: its tasks' deadlines lie in its program's frame (`Waits`), and at the end
//!   of each round it loads the earliest (`Own`). No lock is taken on any of these paths.

pub mod observation;

#[cfg(any(feature = "chip", test))]
pub mod account;

pub mod idle;
pub use idle::{IdleAccount, IdleReading};

/// Each hart's idle account ([`idle`]): its executor's wait for
/// an interrupt keeps it, in a build of the `cpu-load` class alone.
#[cfg(all(feature = "chip", oer_cpu_load))]
pub static IDLE: [IdleAccount; oer_soc_espressif_family_contracts_platform::HARTS] =
    [const { IdleAccount::new() }; oer_soc_espressif_family_contracts_platform::HARTS];

/// The idle account of the hart `H`, on which the caller runs; `None` in a build without the `cpu-load` class.
#[cfg(feature = "chip")]
pub fn idle_of<const H: u8>(_: &oer_portable_machine_riscv::OnHart<H>) -> Option<IdleReading> {
    #[cfg(oer_cpu_load)]
    return IDLE.get(usize::from(H)).map(IdleAccount::read);
    #[cfg(not(oer_cpu_load))]
    None
}

#[doc(hidden)]
pub use oer_portable_records_contracts_observer as __observer;

#[cfg(feature = "chip")]
mod binding;
#[cfg(feature = "chip")]
mod chip;
#[cfg(any(feature = "chip", test))]
mod context;
#[cfg(feature = "chip")]
mod executor;
#[cfg(any(feature = "chip", test))]
mod fault;
#[cfg(any(feature = "chip", test))]
mod turn;
#[cfg(any(feature = "chip", test))]
pub use fault::Fault;
#[cfg(any(feature = "chip", test))]
mod handler_notify;
#[cfg(feature = "chip")]
mod hart_binding;
#[cfg(any(feature = "chip", test))]
pub use handler_notify::HandlerNotify;
#[cfg(any(feature = "chip", test))]
mod software_line;
#[cfg(any(feature = "chip", test))]
pub use software_line::SoftwareInterrupt;
#[cfg(any(feature = "chip", test))]
pub mod task;

#[cfg(test)]
extern crate std;

#[cfg(any(feature = "chip", test))]
pub mod level;
#[cfg(any(feature = "chip", test))]
pub use level::{LevelAlarm, LevelLine, LevelNotify, LevelTimer, OwnLevel, Running};

#[cfg(any(feature = "chip", test))]
#[doc(hidden)]
pub mod __level {
    pub use oer_soc_espressif_family_interrupt_table::{Here, TaskHost};
}
#[cfg(feature = "chip")]
mod own;
#[cfg(any(feature = "chip", test))]
mod rest;
#[cfg(feature = "chip")]
mod resting;
#[cfg(any(feature = "chip", test))]
mod timer;
#[cfg(any(feature = "chip", test))]
mod waits;
mod words;

#[cfg(feature = "chip")]
pub use binding::{Binding, Storage};
#[cfg(feature = "chip")]
pub use chip::publish_counter;
#[cfg(feature = "chip")]
pub use executor::{Executor, Looked, OwnLine, Raise, Wake};
#[cfg(feature = "chip")]
pub use own::{Alarm, HartAlarm, NoWaits, Own, RowAlarm, WaitsBy};
#[cfg(feature = "chip")]
pub use resting::Resting;
#[cfg(any(feature = "chip", test))]
pub use task::{Root, Roots, TaskId};
#[cfg(any(feature = "chip", test))]
pub use timer::{Counts, SystemClock, Timer};
#[cfg(any(feature = "chip", test))]
pub use waits::Waits;

/// What the expansion of [`bind!`] names in this crate.
#[cfg(feature = "chip")]
#[doc(hidden)]
pub mod __bind {
    pub use oer_soc_espressif_family_platform_runtime::placed_static;
}
