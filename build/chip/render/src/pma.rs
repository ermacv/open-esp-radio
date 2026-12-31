//! A hart's PMA chain ([`Pma`]) rendered as the straight-line assembly
//! its entry runs: the bootstrap's on the boot hart, the generated entry on
//! each secondary hart.

use alloc::{format, string::String, vec::Vec};

use oer_build_chip_facts::{FlashWindow, Pma, PmaValue, PmaWrite, Result};

/// The assembly macro `PMA_PROGRAM`: `writes`, in their order. None is read back: no entry has a
/// lock, and [`Pma::of`] refuses a bound that an address CSR does not keep. It touches `t0` alone,
/// no memory and no stack.
///
/// # Errors
///
/// The family's link rows do not load.
pub fn assembly(pma: &Pma, writes: &[PmaWrite]) -> Result<String> {
    Ok(format!(
        "    // Generated from the chip's `[pma-chain] ranges` and the family's `[pma]`.\n    .macro PMA_PROGRAM\n{}    .endm\n",
        stores(pma, writes)?
    ))
}

/// The boot hart's one write at the program's entry ([`Pma::handed_over`]), as `assembly`'s are.
///
/// # Errors
///
/// The family's link rows do not load.
pub fn handed_over(pma: &Pma, window: FlashWindow) -> Result<String> {
    stores(pma, &[pma.handed_over(window)])
}

fn stores(pma: &Pma, writes: &[PmaWrite]) -> Result<String> {
    let flash_end = oer_build_chip_facts::sections::family()?
        .link
        .symbols
        .flash_end;
    let mut text = String::new();
    for write in writes {
        match write.value {
            PmaValue::Word(word) => add_line!(text, "    li t0, {word:#010x}"),
            // The link gives the byte address, on the granule; the CSR holds it shifted.
            PmaValue::FlashEnd => add_line!(
                text,
                "    la t0, {flash_end}\n    srli t0, t0, {}",
                pma.csrs.address_shift
            ),
        }
        add_line!(text, "    csrw {:#x}, t0", write.csr);
    }
    Ok(text)
}

/// `PMA_PROGRAM` of a build that names no chip: assembling it fails, so no
/// entry is built without its chip's chain.
pub const WITHOUT_CHIP: &str =
    "    .macro PMA_PROGRAM\n    .error \"the PMA chain needs the chip's facts\"\n    .endm\n";

/// The bootstrap's `PMA_PROGRAM` for the chip a build names, `chip` (the platform port's
/// chip id), with the facts' files it was read from, for the recipe to
/// track; a build that names no chip gets [`WITHOUT_CHIP`] and no file.
///
/// # Errors
///
/// The chip's facts do not load or state no PMA chain.
pub fn tracked(chip: Option<&str>) -> Result<(String, Vec<String>)> {
    let Some(id) = chip else {
        return Ok((WITHOUT_CHIP.into(), Vec::new()));
    };
    let (facts, files) = oer_build_chip_facts::tracked::facts(id)?;
    let pma = Pma::of(&facts)?;
    Ok((assembly(&pma, &pma.bootstrap())?, files))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_program_is_the_chain_s_writes_in_their_order_and_nothing_else() {
        let (facts, _) = oer_build_chip_facts::tracked::facts("esp32s31").expect("S31 facts");
        let pma = Pma::of(&facts).expect("S31 PMA chain");
        let writes = pma.bootstrap();
        let assembly = assembly(&pma, &writes).expect("the family's rows");
        let program = assembly
            .split_once(".macro PMA_PROGRAM\n")
            .and_then(|(_, rest)| rest.split_once("    .endm"))
            .expect("the macro")
            .0;
        let expected = writes
            .iter()
            .map(|write| match write.value {
                PmaValue::Word(word) => {
                    format!("    li t0, {word:#010x}\n    csrw {:#x}, t0\n", write.csr)
                }
                PmaValue::FlashEnd => format!(
                    "    la t0, __bootstrap_flash_end\n    srli t0, t0, 2\n    csrw {:#x}, t0\n",
                    write.csr
                ),
            })
            .collect::<String>();
        assert_eq!(program, expected);
        assert_eq!(program.matches("la t0").count(), 1);
    }

    /// The program's entry makes one write, by a word that its build knows.
    #[test]
    fn the_hand_over_is_one_store_of_a_word() {
        let (facts, _) = oer_build_chip_facts::tracked::facts("esp32s31").expect("S31 facts");
        let pma = Pma::of(&facts).expect("S31 PMA chain");
        for window in [FlashWindow::Closed, FlashWindow::Open] {
            let text = handed_over(&pma, window).expect("the family's rows");
            let write = pma.handed_over(window);
            let PmaValue::Word(word) = write.value else {
                panic!("a word");
            };
            assert_eq!(
                text,
                format!("    li t0, {word:#010x}\n    csrw {:#x}, t0\n", write.csr)
            );
        }
    }

    #[test]
    fn a_build_without_a_chip_has_a_program_that_does_not_assemble() {
        assert!(WITHOUT_CHIP.contains(".macro PMA_PROGRAM\n"));
        assert!(WITHOUT_CHIP.contains(".error"));
        assert!(!WITHOUT_CHIP.contains("csrw"));
    }

    #[test]
    fn a_build_without_a_chip_gets_the_program_that_does_not_assemble_and_tracks_nothing() {
        let (program, files) = tracked(None).expect("no chip, no facts to load");
        assert_eq!(program, WITHOUT_CHIP);
        assert!(files.is_empty());
    }

    #[test]
    fn a_build_with_its_chip_gets_the_chip_s_program_and_the_facts_it_read() {
        let (program, files) = tracked(Some("esp32s31")).expect("S31 facts");
        let (facts, read) = oer_build_chip_facts::tracked::facts("esp32s31").expect("S31 facts");
        let pma = Pma::of(&facts).expect("the S31 chain");
        assert_eq!(program, assembly(&pma, &pma.bootstrap()).unwrap());
        assert_eq!(files, read);
        assert!(tracked(Some("no-such-chip")).is_err());
    }
}
