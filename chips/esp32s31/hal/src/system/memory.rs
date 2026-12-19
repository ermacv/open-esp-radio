//! The DMA memory core: typed DMA addresses of placed statics
//! ([`dma_address`]) and the placement of DMA statics ([`dma_static`]);
//! the memory map's windows the HAL maps ([`map`]).

pub mod dma_address;
pub mod dma_static;

/// The flash and PSRAM windows and the MMU's page, rendered from the chip
/// facts by the build recipe.
pub mod map {
    include!(concat!(env!("OUT_DIR"), "/memory.rs"));
}
