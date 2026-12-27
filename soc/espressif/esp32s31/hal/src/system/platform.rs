//! The platform's chip bindings, split from the reset root's partitions:
//! the PAC's hart geometry, core control ([`core_control`]), each hart's
//! interrupt grant and controller ([`interrupt_controller`]), which the
//! interrupt table's router drives, and the family platform contracts
//! ([`Port`]).

pub use core_control::{CoreControlRegisters, Uart0ClockRegisters};
pub use interrupt_controller::{
    Hart0Grant, Hart0Lines, Hart0Pending, Hart0Routes, Hart1Controller, Hart1Grant, Hart1Routes,
    HartLines, InterruptBlocks, InterruptController, InterruptGrant, LineEnable, LinePend,
    LineStores, PendLines, RouteBank, TaskControl, TaskPend,
};
pub use port::Port;

pub mod core_control;
mod failed_access;
pub mod interrupt_controller;
pub mod observed;
pub(crate) mod port;

pub use oer_soc_espressif_esp32s31_pac::{BOOT_HART, HARTS, Hart, SecondaryHart};

/// A hart's own register as a word: of one size where this code compiles.
#[cfg(target_arch = "riscv32")]
#[inline(always)]
pub(crate) const fn word(register: usize) -> u32 {
    u32::from_le_bytes(register.to_le_bytes())
}
