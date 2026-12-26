//! The name of an image's table of texts, which each of the two images carries as a word.

#[expect(unsafe_code, reason = "a linker script's symbol")]
// The block is sound: the scripts of both images place the 4-byte-aligned word before the
// read-only data (`.rodata`), in what is loaded, and the image pipeline writes it behind the
// link. Every bit pattern is a valid `u32`.
unsafe extern "C" {
    safe static __texts_name: u32;
}

/// The name of the table of texts of the image that asks: the host shows a line by the table of
/// this name alone.
pub fn name() -> u32 {
    // The pipeline writes the word after the link: never the linked zero.
    oer_portable_machine_mmio::read_volatile(&__texts_name)
}
