#![no_std]
//! What the chip's code runs on, above the blocks and below the root that hands them out: the
//! PAC's hart geometry, core control ([`core_control`]) with the harts' stop, their start and the
//! chip's reset ([`cores`]), each hart's interrupt grant and controller
//! ([`interrupt_controller`]), which the interrupt table's router drives, the lines an executor
//! is woken by ([`software_interrupt`]), the clock every context reads ([`counter`]) and the one a
//! settle counts ([`cycles`]), and the family's contracts on them ([`Port`]).
//!
//! It takes its parts of the PAC's partitions from the root, which splits them once.

#[cfg(any(test, feature = "test-support"))]
extern crate std;

pub use core_control::{CoreControlRegisters, Uart0ClockRegisters};
pub use interrupt_controller::{
    Hart0Grant, Hart0Lines, Hart0Pending, Hart1Controller, Hart1Grant, HartLines, InterruptBlocks,
    InterruptController, InterruptGrant, LineEnable, LinePend, LineStores, PendLines, TaskControl,
    TaskPend,
};
pub use port::{Port, publish_debug_status};

pub mod core_control;
pub mod cores;
pub mod counter;
pub mod cycles;
mod failed_access;
pub mod interrupt_controller;
pub mod observed;
mod port;
pub mod rights;
pub mod software_interrupt;

pub use oer_soc_espressif_esp32s31_pac::{BOOT_HART, HARTS, Hart, SecondaryHart};

/// A hart's own register as a word: of one size where this code compiles.
#[cfg(target_arch = "riscv32")]
#[inline(always)]
pub(crate) const fn word(register: usize) -> u32 {
    u32::from_le_bytes(register.to_le_bytes())
}
