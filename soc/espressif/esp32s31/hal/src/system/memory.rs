//! The DMA memory core: typed DMA addresses of placed statics
//! ([`dma_address`]) and the placement of DMA statics ([`dma_static`]);
//! the memory map's windows the HAL maps ([`map`]).

pub mod dma_address;
pub mod dma_static;

/// The flash and PSRAM windows: the chip knowledge's rendered facts, each
/// as the layout's region.
pub mod map {
    use oer_soc_espressif_esp32s31_knowledge::memory;
    use oer_soc_espressif_family_contracts_layout::Region;

    /// `[memory] flash-xip`: the flash MMU's window.
    pub const FLASH_XIP: Region = const {
        match memory::FLASH_XIP.end.checked_sub(memory::FLASH_XIP.start) {
            Some(length) => match Region::new(memory::FLASH_XIP.start, length) {
                Some(region) => region,
                None => panic!("a rendered window ends within 32 bits"),
            },
            None => panic!("a rendered window ends after its start"),
        }
    };
    /// `[memory] psram-window`: the PSRAM MMU's window.
    pub const PSRAM_WINDOW: Region = const {
        match memory::PSRAM_WINDOW
            .end
            .checked_sub(memory::PSRAM_WINDOW.start)
        {
            Some(length) => match Region::new(memory::PSRAM_WINDOW.start, length) {
                Some(region) => region,
                None => panic!("a rendered window ends within 32 bits"),
            },
            None => panic!("a rendered window ends after its start"),
        }
    };
}
