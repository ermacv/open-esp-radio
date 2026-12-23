#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]
#![cfg_attr(
    test,
    allow(
        clippy::disallowed_methods,
        clippy::disallowed_macros,
        clippy::unreachable,
        clippy::arithmetic_side_effects,
        reason = "test code: what the in-tests options of clippy.toml do not cover"
    )
)]
//! The Espressif family's application entry.
//!
//! An application selects its chip by feature (`esp32s31`), takes the
//! peripherals it needs once and builds drivers and services from them with
//! defaults. The library places their interrupts, executors and service
//! tasks and applies the record-and-reset policy on the image's behalf.
//!
//! - `AesEngine` (`esp32s31`): the AES accelerator as one synchronous
//!   AES-128 engine, owned by the image;
//! - [`channel`]: a typed channel between the application's future and the
//!   group's;
//! - `cpu` (`esp32s31`): each hart's cycle, instruction and cache counters
//!   and idle account, in every build.

pub use oer_soc_espressif_family_entry::channel;
#[cfg(feature = "network")]
pub mod network;
pub mod print;

#[cfg(all(target_arch = "riscv32", not(feature = "esp32s31")))]
compile_error!("select the application's chip: the `esp32s31` feature");

#[cfg(all(feature = "esp32s31", target_arch = "riscv32"))]
pub use oer_soc_espressif_esp32s31_entry::*;
// The chip's placement of a task group, which `entry!` expands.
#[cfg(all(feature = "esp32s31", feature = "group", target_arch = "riscv32"))]
#[doc(hidden)]
pub use oer_soc_espressif_esp32s31_entry::{__group_entry, __group_mailbox};

#[cfg(not(feature = "group"))]
#[macro_export]
macro_rules! entry {
    ($main:path) => {
        $crate::__private::entry!(
            __oer_main,
            $crate::__private::Port,
            exception = $crate::__private::exception
        );

        fn __oer_main(handoff: $crate::__private::Handoff<$crate::__private::Port>) -> ! {
            $crate::__private::start(handoff, $main, $crate::__private::no_group, ())
        }
    };
    // Without the `group` feature a task group runs on the application's
    // executor, beside the application's future: its networks with it.
    ($main:path, group = $group:path) => {
        $crate::__private::entry!(
            __oer_main,
            $crate::__private::Port,
            exception = $crate::__private::exception
        );

        fn __oer_main(handoff: $crate::__private::Handoff<$crate::__private::Port>) -> ! {
            $crate::__private::start(handoff, $main, $group, ())
        }
    };
}

/// The application's entry with a task group on its own hart: what
/// [`entry!`] is with the `group` feature.
#[cfg(feature = "group")]
#[macro_export]
macro_rules! entry {
    ($main:path) => {
        compile_error!("the `group` feature needs a task group: `entry!(main, group = setup)`");
    };
    ($main:path, group = $group:path) => {
        $crate::__private::entry!(
            __oer_main,
            $crate::__private::Port,
            exception = $crate::__private::exception
        );
        $crate::__group_entry!($group);

        fn __oer_main(handoff: $crate::__private::Handoff<$crate::__private::Port>) -> ! {
            $crate::__private::start(handoff, $main, $group, $crate::__group_mailbox!())
        }
    };
}
