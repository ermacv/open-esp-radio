//! The words around the accelerator as they lie, and the clocks one command
//! runs on.

use oer_hil_services_ecc_facts::{Clocks, Level, Reference, Source};
use oer_portable_diagnostics::name;
use oer_soc_espressif_esp32s31_hal::peripherals::aes::{AesInterrupt, AesParts, AesRegisters};
use oer_soc_espressif_esp32s31_hal::peripherals::crypto_clocks::{
    ClockGate, CryptoClocks, CryptoClocksOn, CryptoSource, Reference240, Reset,
};
use oer_soc_espressif_esp32s31_hal::peripherals::ecc::{EccMemories, EccSurroundings};
use oer_soc_espressif_family_platform_interrupt_table::Silent;

/// The words as they lie.
pub(crate) fn read(
    group: &CryptoClocks,
    reference: &Reference240,
    around: &EccSurroundings,
    memories: &EccMemories,
) -> Clocks {
    let word = group.read();
    let divider = around.divider.read_dpa_ctrl0();
    let reference = reference.read();
    let memory = memories.read();
    Clocks {
        open: [
            word.reg_crypto_sys_clk_en(),
            word.reg_crypto_sec_clk_en(),
            matches!(word.reg_crypto_aes_clk_en(), ClockGate::Enabled),
            word.reg_crypto_ds_clk_en(),
            matches!(word.reg_crypto_ecc_clk_en(), ClockGate::Enabled),
            word.reg_crypto_ecdsa_clk_en(),
        ],
        reset: [
            word.reg_crypto_rst_en(),
            word.reg_crypto_sec_rst_en(),
            matches!(word.reg_crypto_aes_rst_en(), Reset::Asserted),
            word.reg_crypto_ds_rst_en(),
            matches!(word.reg_crypto_ecc_rst_en(), Reset::Asserted),
            word.reg_crypto_ecdsa_rst_en(),
        ],
        source: word.reg_crypto_clk_src_sel().bits().get().to_le_bytes()[0],
        level: Level {
            level: divider.reg_sec_dpa_level().get().to_le_bytes()[0],
            selected: divider.reg_sec_dpa_cfg_sel(),
        },
        reference: Reference {
            open: reference.reg_ref_240m_clk_en(),
            divider: reference.reg_ref_240m_clk_div_num(),
        },
        memory_mode: memory.ecc_mem_lp_mode().get().to_le_bytes()[0],
        memory_off_and_forced: [memory.ecc_mem_lp_en(), memory.ecc_mem_lp_force_ctrl()],
    }
}

/// The crypto clocks and AES, whose owners go by value: a command takes them
/// out of here and puts them back. The place is empty only within a call of
/// this module; an empty one it finds is this probe's own fault.
pub(crate) struct Group(Option<Held>);

struct Held {
    clocks: CryptoClocksOn,
    /// The reference while the crystal is the source.
    idle: Option<Reference240>,
    aes: AesParts,
    silent: Silent<AesInterrupt>,
}

impl Group {
    /// The clocks set up from the crystal, as the image finds them.
    pub(crate) fn new(
        clocks: CryptoClocks,
        reference: Reference240,
        aes: AesParts,
        silent: Silent<AesInterrupt>,
    ) -> Self {
        Self(Some(Held {
            clocks: clocks.set_up(CryptoSource::Crystal),
            idle: Some(reference),
            aes,
            silent,
        }))
    }

    /// Take the clocks down and set them up from `source`: clocks that are on
    /// have no other way to another source. No block calculates meanwhile.
    pub(crate) fn select(&mut self, source: Source) {
        let Some(held) = self.0.take() else {
            crate::image::fail(name!("clocks"; 32))
        };
        let (group, was) = held.clocks.take_down();
        let reference = match was {
            CryptoSource::Reference240(reference) => Some(reference),
            CryptoSource::Crystal => held.idle,
        };
        let (source, idle) = match (source, reference) {
            (Source::Crystal, reference) => (CryptoSource::Crystal, reference),
            (Source::Reference240, Some(reference)) => {
                (CryptoSource::Reference240(reference), None)
            }
            (Source::Reference240, None) => crate::image::fail(name!("reference"; 32)),
        };
        self.0 = Some(Held {
            clocks: group.set_up(source),
            idle,
            ..held
        });
    }

    /// Run the ECC accelerator from its reset.
    pub(crate) fn run_ecc_from_reset(&mut self) {
        if let Some(held) = &mut self.0 {
            held.clocks.run_ecc_from_reset();
        }
    }

    /// `body` with AES on the clocks that are on.
    pub(crate) fn with_aes<R>(&mut self, body: impl FnOnce(&mut AesRegisters) -> R) -> R {
        let Some(held) = self.0.take() else {
            crate::image::fail(name!("clocks"; 32))
        };
        let mut aes = held.aes.into_polled(held.clocks.into_aes(), held.silent);
        let answer = body(&mut aes);
        let (aes, clock, silent) = aes.into_parts();
        self.0 = Some(Held {
            clocks: clock.into_clocks(),
            idle: held.idle,
            aes,
            silent,
        });
        answer
    }
}
