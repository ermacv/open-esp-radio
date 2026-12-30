//! The boot's read of the flash through its command port.
//!
//! For each chunk of at most [`INPUT_WORDS`] words, one transaction of the
//! boot's read, run to its end under one wait, and its data words copied
//! out. The boot programs and erases nothing.
//!
//! SOURCE: ESP-IDF 4d80c1b2
//! `components/esp_hal_mspi/spi_flash_hal_common.inc:239-252` (one read:
//! address, input length, start, completion, data).

use oer_ip_espressif_spi1_mem_c_block::{Ended, FlashCommandPort};
use oer_ip_jedec_spi_nor_block::commands;
use oer_portable_bus_contracts_command_port::{INPUT_WORDS, SpiMode, Transaction};
use oer_portable_machine_mmio::Placement;
use oer_portable_time_contracts_clock::Clock;
use oer_portable_time_values::Deadlines;
use oer_portable_values_address_space::{Address, Offset};
use oer_portable_values_bounded::Index;
use oer_soc_espressif_esp32s31_knowledge::devices::FLASH_CHIP_SELECT;
use oer_soc_espressif_family_boot::{
    BootFailure, FlashFailure, WaitFailure,
    mmu::Flash,
    wait::{BootDeadline, BootWait},
};

use crate::{BOOT_READ, BootRead};

/// What the boot knows of its flash.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FlashGeometry {
    /// The flash's bytes.
    pub capacity: Offset,
}

/// The boot's read of `last_bit + 1` bits from `address`.
fn transaction(
    address: Address<Flash>,
    last_bit: Index<{ INPUT_WORDS * 32 }>,
) -> Transaction<SpiMode> {
    // The command's address phase carries it.
    let address = address.get();
    match BOOT_READ {
        BootRead::QuadIo => commands::quad_io_read(address, last_bit),
        BootRead::QuadOutput => commands::quad_output_read(address, last_bit),
        BootRead::DualIo => commands::dual_io_read(address, last_bit),
        BootRead::DualOutput => commands::dual_output_read(address, last_bit),
    }
}

/// Read `destination.len()` words of the flash from `address` through its
/// command `port`, each transaction run under `wait` within `deadline`.
/// The take ran before it: the controller sends no continuous-mode bits
/// from its status word, which the read sends in its address phase.
///
/// # Errors
///
/// The address is not word aligned or the read ends past the flash:
/// nothing is written. Or a transaction did not end within its wait.
pub fn read<Q, C, D>(
    port: &mut FlashCommandPort<Q>,
    flash: FlashGeometry,
    address: Address<Flash>,
    destination: &mut [u32],
    wait: BootWait,
    deadline: &BootDeadline<'_, C, D>,
) -> Result<(), BootFailure>
where
    Q: Placement,
    C: Clock<D> + ?Sized,
    D: Deadlines,
{
    if !address.get().is_multiple_of(Offset::WORD.get()) {
        return Err(FlashFailure::Misaligned.into());
    }
    u32::try_from(destination.len())
        .ok()
        .and_then(|words| Offset::WORD.checked_mul(words))
        .and_then(|bytes| address.checked_add(bytes))
        .filter(|end| end.checked_sub(Address::new(0)) <= Some(flash.capacity))
        .ok_or(FlashFailure::OutsideFlash)?;
    let mut chunk_address = address;
    let mut words = destination.iter_mut();
    // The loop runs while the chunk's last word is a word of a chunk: with
    // no word left the number wraps past every index, and the read ends.
    while let Ok(last) = Index::<INPUT_WORDS>::new(words.len().min(INPUT_WORDS).wrapping_sub(1)) {
        // `last + 1` words of four bytes, at most `4 · INPUT_WORDS`.
        let chunk_bytes = last.to_u32().wrapping_add(1).wrapping_mul(4);
        // `32 · last + 31` bits less one, at most `32 · INPUT_WORDS − 1`,
        // the bound's last index: the clamp never clamps.
        let last_bit = Index::clamped(last.get().wrapping_mul(32).wrapping_add(31));
        let ended = transact(port, &transaction(chunk_address, last_bit), wait, deadline)?;
        for (word, index) in words.by_ref().take(INPUT_WORDS).zip(Index::every()) {
            *word = ended.word(index);
        }
        // At most the read's end, admitted above.
        chunk_address = Address::new(chunk_address.get().wrapping_add(chunk_bytes));
    }
    Ok(())
}

/// One transaction to its end. No phase of a running command changes: the
/// whole command word is idle before the transaction is set up.
fn transact<'a, Q, C, D>(
    port: &'a mut FlashCommandPort<Q>,
    transaction: &Transaction<SpiMode>,
    wait: BootWait,
    deadline: &BootDeadline<'_, C, D>,
) -> Result<Ended<'a, Q>, WaitFailure>
where
    Q: Placement,
    C: Clock<D> + ?Sized,
    D: Deadlines,
{
    let mut idle = deadline.carry(wait, port, |port| port.idle())?;
    // The flash's chip select is where the module wires it (the facts'
    // `attach`).
    idle.configure(transaction, FLASH_CHIP_SELECT);
    let running = deadline.carry(wait, idle, |idle| idle.start())?;
    deadline.carry(wait, running, |running| running.end())
}
