#![no_std]
#![forbid(unsafe_code)]

//! The USB Serial/JTAG console of Espressif chips, over the block's unit
//! (`ip/espressif/usb-serial-jtag`) and the clocks and the reset that a chip
//! gives it ([`device::ClocksAndReset`]).
//!
//! The block has one owner at a time, and passes by value. The early writer ([`early::Early`])
//! has it first, in the bootstrap and in a program's start, and gives it up whole to the
//! driver. The driver is one duplex [`Endpoint`] (`embedded-io-async` `Read` and `Write`) of
//! one task and its [`Interrupt`]: the handler, which holds the interrupt's words as its table
//! entry's part, reads the pending events, acknowledges exactly those and raises the
//! endpoint's static [`IrqSignal`](oer_soc_espressif_family_interrupt_table::signal::IrqSignal);
//! it calls no waker, and the interrupt enables belong to the task, which sets them when it is
//! made and masks them at its end, so the two share no register and no lock. A fatal path has
//! no console: it writes its record, and the next start says it.

#[cfg(test)]
extern crate std;

pub mod device;
pub mod early;
mod endpoint;
mod fifo;
mod interrupt;

pub use endpoint::Endpoint;
pub use interrupt::Interrupt;

#[cfg(test)]
mod bench;
