#![cfg_attr(
    any(feature = "chip", test),
    expect(
        clippy::fn_params_excessive_bools,
        reason = "the pump, the entry and the images"
    )
)]
#![expect(
    clippy::cast_possible_truncation,
    reason = "the pump, the entry and the images"
)]
#![cfg_attr(
    test,
    expect(
        clippy::let_underscore_must_use,
        reason = "test code: a cast or a dropped result in a test loses no product's value"
    )
)]
#![no_std]
#![cfg_attr(test, feature(type_alias_impl_trait))]
#![deny(unsafe_code, clippy::undocumented_unsafe_blocks)]
#![cfg_attr(
    test,
    allow(
        clippy::disallowed_methods,
        clippy::disallowed_macros,
        clippy::disallowed_types,
        clippy::unreachable,
        clippy::arithmetic_side_effects,
        clippy::else_if_without_else,
        clippy::allow_attributes,
        reason = "test code: what the in-tests options of clippy.toml do not cover"
    )
)]
#![expect(
    clippy::arithmetic_side_effects,
    reason = "the pump, the entry and the images"
)]
#![cfg_attr(
    all(target_arch = "riscv32", feature = "chip"),
    expect(
        clippy::indexing_slicing,
        reason = "the pump, the entry and the images"
    )
)]

//! Scheduler-free static task executor and time driver for Espressif
//! staged-boot applications. The executor names no chip: its code is
//! generic over a chip binding `B` (`Binding`), whose platform port the chip
//! HAL implements, and the chip's composition crate declares the binding's
//! statics once with `bind!`: the storage of the port's owned blocks, the
//! one waker vtable and the Embassy time driver's symbols. The reset root
//! supplies the port's owned blocks; interrupt parts are bound through the
//! image's typed interrupt router. The executor owns task execution,
//! wake-up and timer-queue integration.
//!
//! - Each executor's tasks are declared by [`tasks!`] into static slots and
//!   polled by a direct call per task; [`task`] describes the slots, the
//!   ready mask and the binding's one waker.
//! - `Executor<B, SWI>` runs its tasks in thread mode, woken by its software
//!   interrupt, whose entry names `wake_handler::<B, SWI, _>`.
//! - `InterruptExecutor<B, SWI>` polls its tasks in its software interrupt's
//!   handler, whose table entry names the type `Round<Tasks>`, at that interrupt's level: the
//!   radio executor (P2). Signal declarations and request bindings check
//!   their direction against the entries' levels and harts when the image compiles.
//! - `Doorbell<B, SWI, HandlerEntry, Executor, ExecutorEntry>` is a software interrupt at the radio interrupts' level
//!   (the `radio` level, `FROM_CPU` line 3) that an executor below them rings to have a request
//!   applied there; its handler starts with `DoorbellAcknowledger::acknowledge`. Its line
//!   is a source of the radio handler's part: the ringing half takes the
//!   router's `Bound` proof of that part (`Doorbell::new`).
//! - [`peer`]: a request from a task on one hart to a task on another over
//!   one in-place request slot, both directions notified by raising the
//!   other executor's signal (`FromPeerHart`); wakers never cross harts.
//!   [`peer::liveness`] supervises a peer hart with a periodic such request.
//! - The time driver (`init`, `bind`, and `grant` for an executor on
//!   another hart than the writer's) gives each executor its own timer
//!   queue and SYSTIMER comparator, whose alarm (`alarm_interrupt::<B, N, _>`) only
//!   acknowledges and pends; one executor writes the SYSTIMER registers. No
//!   lock is taken on any of these paths; the module documentation of
//!   `time_driver` has the details.

pub mod observation;

pub mod idle;
pub use idle::{IdleAccount, IdleReading};

/// Each hart's idle account ([`idle`]): its thread-mode executor's wait for
/// an interrupt keeps it, in a build of the `cpu-load` class alone.
#[cfg(all(feature = "chip", oer_cpu_load))]
pub static IDLE: [IdleAccount; oer_soc_espressif_family_platform_port::HARTS] =
    [const { IdleAccount::new() }; oer_soc_espressif_family_platform_port::HARTS];

#[doc(hidden)]
pub use oer_portable_trace as __trace;

#[cfg(feature = "chip")]
mod binding;
#[cfg(feature = "chip")]
mod chip;
#[cfg(any(feature = "chip", test))]
mod context;
mod cooperate;
pub use cooperate::{Admission, CooperativeTimer};
#[cfg(feature = "chip")]
mod cooperative;
#[cfg(any(feature = "chip", test))]
mod deadline_cell;
#[cfg(feature = "chip")]
mod doorbell;
#[cfg(feature = "chip")]
mod executor;
#[cfg(any(feature = "chip", test))]
mod fault;
#[cfg(any(feature = "chip", test))]
mod static_ref;
#[cfg(any(feature = "chip", test))]
pub use fault::{Failure, Fault};
#[cfg(feature = "chip")]
mod hart_binding;
#[cfg(any(feature = "chip", test))]
pub mod peer;
#[cfg(any(feature = "chip", test))]
mod poll_stamp;
#[cfg(feature = "chip")]
pub use cooperative::Cooperative;
#[cfg(any(feature = "chip", test))]
mod software_line;
#[cfg(feature = "chip")]
pub mod systimer;
#[cfg(any(feature = "chip", test))]
pub use software_line::SoftwareInterrupt;
#[cfg(any(feature = "chip", test))]
pub mod task;

#[cfg(test)]
extern crate std;

#[cfg(any(feature = "chip", test))]
pub mod level;
#[cfg(any(feature = "chip", test))]
pub use level::{
    Ended, LevelAlarm, LevelLine, LevelNotify, LevelRaise, LevelTimer, OwnLevel, Resting,
};

#[cfg(any(feature = "chip", test))]
#[doc(hidden)]
pub mod __level {
    pub use oer_soc_espressif_family_platform_interrupt_table::{Here, TaskHost};
}
#[cfg(feature = "chip")]
mod time_driver;
#[cfg(any(feature = "chip", test))]
mod timer_queue;
#[cfg(any(feature = "chip", test))]
mod urgent_sources;

#[cfg(feature = "chip")]
pub use binding::{Binding, Storage, TimeDriver};
#[cfg(feature = "chip")]
pub use doorbell::{Doorbell, DoorbellAcknowledger, DoorbellLine, LineAcknowledger};
#[cfg(feature = "chip")]
pub use executor::{
    Executor, InterruptContext, InterruptExecutor, Round, ThreadContext, ready_peers, wake_handler,
};
#[cfg(any(feature = "chip", test))]
pub use task::{AlreadyStarted, Root, Roots, Spawner, TaskId, Tasks};
#[cfg(feature = "chip")]
pub use time_driver::{AlarmGrant, TimeDriverReady, TimeSetup, alarm_interrupt, bind, grant, init};
#[cfg(feature = "chip")]
pub use urgent_sources::{UrgentSource, UrgentSources};

/// What the expansion of [`bind!`] names in this crate.
#[cfg(feature = "chip")]
#[doc(hidden)]
pub mod __bind {
    pub use embassy_time_driver::Driver;
    pub use oer_soc_espressif_family_platform_layout::section;
    pub use oer_soc_espressif_family_platform_runtime::placed_static;
}
