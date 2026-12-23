//! The entry a secondary hart's launch hands the ROM.
//!
//! A secondary hart enters only through the runtime's generated entry for it,
//! whose address the runtime alone mints as a [`SecondaryEntry`].

/// The generated entry of one secondary hart, as its launch writes it to the
/// hart's ROM boot word. Only the staged runtime's entry module mints one.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SecondaryEntry {
    hart: u8,
    address: u32,
}

impl SecondaryEntry {
    /// The entry of hart `H` at `address`. The boot hart has no secondary
    /// entry: naming it fails at monomorphization.
    ///
    /// ```compile_fail,E0080
    /// use oer_soc_espressif_family_contracts_layout::{boot::BOOT_HART, handoff::SecondaryEntry};
    /// const ENTRY: SecondaryEntry = unsafe { SecondaryEntry::new::<{ BOOT_HART as u8 }>(0x2f00_0000) };
    /// ```
    ///
    /// # Safety
    ///
    /// `address` is the staged runtime's generated entry of `hart`, linked in
    /// internal SRAM with boot-word bit 31 clear: it masks the hart's
    /// interrupts first, installs its own trap stub, reports its entry and
    /// waits for the launch's acknowledgement before it touches anything
    /// else, then installs its own memory attributes, global pointer and
    /// stack. The ROM may jump to it with any stack and trap vector.
    #[expect(
        unsafe_code,
        reason = "minting the entry is the runtime's generated-entry promise"
    )]
    pub const unsafe fn new<const H: u8>(address: u32) -> Self {
        const {
            if H as usize == crate::boot::BOOT_HART {
                panic!("a secondary entry names a secondary hart");
            }
        }
        Self { hart: H, address }
    }

    /// The hart the entry belongs to.
    pub const fn hart(self) -> u8 {
        self.hart
    }

    /// The entry's address, the value of the hart's ROM boot word.
    pub const fn address(self) -> u32 {
        self.address
    }
}
