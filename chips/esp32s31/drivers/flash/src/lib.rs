//! The flash driver: it joins the module's flash (`devices/spi-nor-flash`)
//! to the flash's command port (`SPI1`, the block
//! `oer-chips-esp32s31-ip-spi1-mem-c-block`) where the chip's facts wire
//! it, for the boot's read ([`BootReader`], the family's `FlashReader`).
//!
//! - The read is the flash's read in the mode the ROM reads the first
//!   image in (`[rom.boot] first-image-mode`, rendered as
//!   `FLASH_BOOT_MODE`), which the stages after it keep: chosen at
//!   compile time.
//! - The chip select is the module's (`FLASH_CHIP_SELECT`).
//! - Each transaction's polls (the port idle, its start, its end) run
//!   under the boot's one named wait, each from its own start.
#![no_std]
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

#[cfg(test)]
extern crate std;

use core::marker::PhantomData;

use oer_chips_esp32s31_ip_spi1_mem_c_block::{Ended, FlashCommandPort, Placed};
use oer_chips_esp32s31_knowledge::devices::{FLASH_BOOT_MODE, FLASH_CHIP_SELECT};
use oer_chips_family_boot::{
    WaitFailure,
    flash::FlashReader,
    wait::{BootDeadline, BootWait},
};
use oer_devices_spi_nor_flash_device::commands;
use oer_portable_bounded::Index;
use oer_portable_clock::Clock;
use oer_portable_command_port::{CommandPort, INPUT_WORDS, Input, SpiMode, Transaction};
use oer_portable_mmio::Placement;

#[cfg(test)]
mod tests;

/// The flash's reads the ROM reads a first image by: one for each mode
/// an image header names.
#[derive(Clone, Copy)]
enum BootRead {
    QuadIo,
    QuadOutput,
    DualIo,
    DualOutput,
}

/// The boot's read, by the facts' mode. An image header names no single
/// line mode: a build refuses one.
const BOOT_READ: BootRead = match FLASH_BOOT_MODE {
    SpiMode::QuadIo => BootRead::QuadIo,
    SpiMode::QuadOutput => BootRead::QuadOutput,
    SpiMode::DualIo => BootRead::DualIo,
    SpiMode::DualOutput => BootRead::DualOutput,
    SpiMode::Single => panic!("the ROM reads no first image on one line"),
};

/// The boot's reader of the flash through the command port at `Q`.
pub struct BootReader<Q: Placement = Placed>(PhantomData<Q>);

impl<Q: Placement> FlashReader for BootReader<Q> {
    type Block = FlashCommandPort<Q>;
    type Mode = SpiMode;
    type Port<'a, C: Clock + ?Sized + 'a>
        = BootPort<'a, Q, C>
    where
        Self: 'a;

    fn port<'a, C: Clock + ?Sized>(
        block: &'a mut FlashCommandPort<Q>,
        deadline: &'a BootDeadline<'a, C>,
    ) -> BootPort<'a, Q, C> {
        BootPort {
            port: block,
            deadline,
        }
    }

    fn read(address: u32, last_bit: Index<{ INPUT_WORDS * 32 }>) -> Transaction<SpiMode> {
        match BOOT_READ {
            BootRead::QuadIo => commands::quad_io_read(address, last_bit),
            BootRead::QuadOutput => commands::quad_output_read(address, last_bit),
            BootRead::DualIo => commands::dual_io_read(address, last_bit),
            BootRead::DualOutput => commands::dual_output_read(address, last_bit),
        }
    }

    fn status_sends_mode_bits(block: &FlashCommandPort<Q>) -> bool {
        block.status_sends_mode_bits()
    }
}

/// The flash's command port under the boot's deadline.
pub struct BootPort<'a, Q: Placement, C: Clock + ?Sized> {
    port: &'a mut FlashCommandPort<Q>,
    deadline: &'a BootDeadline<'a, C>,
}

/// The port after its transaction ended, as the boot reads its input.
pub struct BootInput<'a, Q: Placement>(Ended<'a, Q>);

impl<Q: Placement> Input for BootInput<'_, Q> {
    fn word(&self, index: Index<INPUT_WORDS>) -> u32 {
        self.0.word(index)
    }
}

impl<Q: Placement, C: Clock + ?Sized> CommandPort for BootPort<'_, Q, C> {
    type Mode = SpiMode;
    type Wait = BootWait;
    type Exhausted = WaitFailure;
    type Ended<'a>
        = BootInput<'a, Q>
    where
        Self: 'a;

    fn transact(
        &mut self,
        transaction: &Transaction<SpiMode>,
        wait: BootWait,
    ) -> Result<BootInput<'_, Q>, WaitFailure> {
        // No phase of a running command changes: the whole command word
        // is idle before the transaction is set up.
        let mut idle = self
            .deadline
            .carry(wait, &mut *self.port, |port| port.idle())?;
        // The flash's chip select is where the module wires it (the
        // facts' `attach`).
        idle.configure(transaction, FLASH_CHIP_SELECT);
        let running = self.deadline.carry(wait, idle, |idle| idle.start())?;
        self.deadline
            .carry(wait, running, |running| running.end())
            .map(BootInput)
    }
}
