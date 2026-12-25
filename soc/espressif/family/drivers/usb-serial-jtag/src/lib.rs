#![no_std]
#![forbid(unsafe_code)]

//! The USB Serial/JTAG console of Espressif chips, over the block's unit
//! (`ip/espressif/usb-serial-jtag`) and the clocks and the reset that a chip
//! gives it ([`device::ClocksAndReset`]).
//!
//! The block has one holder at a time, which the chip HAL's [`ownership`]
//! state names and every writer takes with one compare-and-swap, never
//! waiting for it. From reset the early writer may hold it for one record at
//! a time: it builds the HAL's owner for each record, writes while the FIFO
//! has room, waits for room within a budget before an executor exists, and
//! drops and counts the rest, as it does with a record that finds the block
//! held. The console's driver takes only a free block; then every early
//! record goes to the driver. The driver is one duplex [`Endpoint`]
//! (`embedded-io-async` `Read` and `Write`) of one task and its
//! [`Interrupt`]: the handler, which holds the interrupt's registers as its
//! table entry's part, reads the pending events, acknowledges exactly those
//! and raises the endpoint's static
//! [`IrqSignal`](oer_soc_espressif_family_interrupt_table::signal::IrqSignal); it calls no
//! waker, and the interrupt enables belong to the task, which sets them
//! when it is made and masks them at its end,
//! so the two share no register and no lock. A fatal path takes only a free
//! block, for good, and never one the driver or an early record holds.

#[cfg(test)]
extern crate std;

pub mod device;
mod endpoint;
mod interrupt;
pub mod ownership;

pub use endpoint::Endpoint;
pub use interrupt::Interrupt;

#[cfg(test)]
mod bench;
