#![no_std]
use oer_soc_espressif_esp32s31_composition::start::{Chip, StartFault};
use oer_soc_espressif_family_interrupt_table::Table;

/// The adoption takes the chip whole: what it gives is all that there is of it.
pub fn start<T: Table>(chip: Chip, table: T) -> Result<(), StartFault> {
    let _last = chip.last();
    let _adopted = chip.adopt(table)?;
    #[cfg(ui_reject)]
    let _last = chip.last(); // ui-error: E0382
    Ok(())
}
