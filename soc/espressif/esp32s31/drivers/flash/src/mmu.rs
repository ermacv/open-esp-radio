//! The flash MMU: its table lent to the family's mapping, and the image
//! mapped through it.

use oer_ip_espressif_spi_mem_c_block::{ENTRIES, EntryIndex, FlashController, PAGE_BITS, Page};
use oer_portable_machine_mmio::Placement;
use oer_portable_values_address_space::{Address, Image, Offset};
use oer_soc_espressif_esp32s31_knowledge::memory::{self, MMU_PAGE_BYTES};
use oer_soc_espressif_family_boot::{
    BootFailure,
    mmu::{Entry, Flash as FlashMemory, FlashImage, MappedImage, MmuRegisters, MmuWindow},
};

use crate::Flash;

/// The flash MMU's window: the chip facts' rendered base (`[memory]
/// flash-xip`) and page, the PAC's entries and page field.
///
/// SOURCE: ESP-IDF 4d80c1b2
/// `components/soc/esp32s31/include/soc/ext_mem_defs.h:19,75,85,93`
/// (`SOC_MMU_PAGE_SIZE`, `SOC_MMU_FLASH_VALID_VAL_MASK` 0x7ff,
/// `SOC_MMU_ENTRY_NUM`, `SOC_MMU_FLASH_VADDR_BASE`).
pub const WINDOW: MmuWindow<ENTRIES, PAGE_BITS> = const {
    match MmuWindow::new(
        Address::new(memory::FLASH_XIP.start),
        Offset::new(MMU_PAGE_BYTES),
    ) {
        Some(window) => window,
        None => panic!("the flash MMU's pages fill its window"),
    }
};

/// The flash MMU's table, lent to the family's mapping. A flash entry's
/// content has no other kind: it is free or maps a page of the flash.
struct Mmu<'a, P: Placement>(&'a mut FlashController<P>);

impl<P: Placement> MmuRegisters<ENTRIES, PAGE_BITS> for Mmu<'_, P> {
    type Memory = FlashMemory;
    const WINDOW: MmuWindow<ENTRIES, PAGE_BITS> = WINDOW;

    fn read_entry(&mut self, index: EntryIndex) -> Entry<PAGE_BITS> {
        self.0.read_entry(index).map_or(Entry::Free, Entry::Page)
    }

    fn write_entry(&mut self, index: EntryIndex, page: Page) {
        self.0.write_entry(index, page);
    }
}

impl<P: Placement, Q: Placement, K: Placement> Flash<P, Q, K> {
    /// Map the pages that hold `start..end` of the window to `image`'s
    /// flash, each entry free or already mapping its page, and read each
    /// back.
    ///
    /// # Errors
    ///
    /// The span is empty, outside the window or past the pages an entry
    /// names, or an entry maps another page: nothing is written. An entry
    /// that does not read back ends the mapping at it.
    pub fn map_image(
        &mut self,
        image: FlashImage,
        start: Address<Image>,
        end: Address<Image>,
    ) -> Result<MappedImage, BootFailure> {
        image.map(&mut Mmu(&mut self.controller), start, end)
    }
}
